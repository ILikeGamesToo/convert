// SPDX-License-Identifier: GPL-2.0-or-later

//! AVIF image sequences: decoding an `avis` track and writing one.
//!
//! `gamut-avif` decodes still AVIF items; an image sequence stores its frames
//! as an ISO BMFF video track (`moov`/`trak`/`stbl`) whose samples are AV1
//! temporal units. This module reads that track, feeds each sample to the same
//! `rav1d` decoder the still path uses, converts the planes with `gamut-color`
//! and reads the loop count from the edit list. Writing an animation encodes
//! every frame as a still AV1 intra frame with `gamut-avif` and muxes the
//! samples into an `avis` file, so no external tool is needed.

use crate::error::ConvertError;
use crate::image_metadata::ImageMetadata;
use crate::images::anim::{Animation, AnimationFrame};
use crate::images::avif::{self, Rav1dDecoder};
use crate::options::ConversionOptions;
use gamut_avif::{Av1Config, AvifContainer, ChromaFormat, ColorConfig, DecodedFrame};
use gamut_color::{BitDepth, ColorRange, MatrixCoefficients, YcbcrMatrix};

/// The media and movie timescale used for written sequences: 10 kHz gives
/// 0.1 ms resolution, enough for every delay the animated formats carry.
const MEDIA_TIMESCALE: u32 = 10_000;

const IDENTITY_MATRIX: [u8; 36] = [
    0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x40, 0x00, 0x00, 0x00,
];

fn error(message: &str) -> ConvertError {
    ConvertError::Avif(message.to_owned())
}

fn gamut_error(error: impl ToString) -> ConvertError {
    ConvertError::Avif(error.to_string())
}

struct BoxRef<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}

fn parse_boxes(data: &[u8]) -> Result<Vec<BoxRef<'_>>, ConvertError> {
    let mut boxes = Vec::new();
    let mut position = 0usize;
    while position + 8 <= data.len() {
        let size32 =
            u32::from_be_bytes(data[position..position + 4].try_into().expect("four bytes"));
        let kind: [u8; 4] = data[position + 4..position + 8]
            .try_into()
            .expect("four bytes");
        let (header, size) = if size32 == 1 {
            if position + 16 > data.len() {
                return Err(error("truncated ISO BMFF box"));
            }
            let size = u64::from_be_bytes(
                data[position + 8..position + 16]
                    .try_into()
                    .expect("eight bytes"),
            );
            (16usize, size)
        } else if size32 == 0 {
            (8usize, (data.len() - position) as u64)
        } else {
            (8usize, u64::from(size32))
        };
        if size < header as u64 {
            return Err(error("invalid ISO BMFF box size"));
        }
        let size = usize::try_from(size).map_err(|_| error("ISO BMFF box is too large"))?;
        let end = position
            .checked_add(size)
            .filter(|&end| end <= data.len())
            .ok_or_else(|| error("truncated ISO BMFF box"))?;
        boxes.push(BoxRef {
            kind,
            body: &data[position + header..end],
        });
        position = end;
    }
    Ok(boxes)
}

fn find_child<'a>(mut data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    while data.len() >= 8 {
        let size32 = u32::from_be_bytes(data[0..4].try_into().ok()?);
        let box_kind: [u8; 4] = data[4..8].try_into().ok()?;
        let (header, size) = if size32 == 1 {
            if data.len() < 16 {
                return None;
            }
            (16usize, u64::from_be_bytes(data[8..16].try_into().ok()?))
        } else if size32 == 0 {
            (8usize, data.len() as u64)
        } else {
            (8usize, u64::from(size32))
        };
        let size = usize::try_from(size).ok()?;
        if size < header || size > data.len() {
            return None;
        }
        if &box_kind == kind {
            return Some(&data[header..size]);
        }
        data = &data[size..];
    }
    None
}

fn full_box(body: &[u8]) -> Option<(u8, u32, &[u8])> {
    let version = *body.first()?;
    let flags = u32::from_be_bytes([0, *body.get(1)?, *body.get(2)?, *body.get(3)?]);
    Some((version, flags, &body[4..]))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|bytes| u32::from_be_bytes(bytes.try_into().expect("four bytes")))
}

fn read_u64(data: &[u8], offset: usize) -> Option<u64> {
    data.get(offset..offset + 8)
        .map(|bytes| u64::from_be_bytes(bytes.try_into().expect("eight bytes")))
}

struct Movie {
    movie_duration: u64,
    tracks: Vec<Track>,
}

struct Track {
    id: u32,
    handler: [u8; 4],
    timescale: u32,
    track_duration: u64,
    av1c: Vec<u8>,
    samples: Vec<Sample>,
    edit: Option<EditList>,
    auxiliary_to: Option<u32>,
}

struct Sample {
    offset: usize,
    size: usize,
    duration: u64,
}

struct EditList {
    segment_duration: u64,
    flags: u32,
}

fn parse_movie(input: &[u8]) -> Result<Option<Movie>, ConvertError> {
    let top = parse_boxes(input)?;
    let Some(moov) = top.iter().find(|item| &item.kind == b"moov") else {
        return Ok(None);
    };
    let mvhd =
        find_child(moov.body, b"mvhd").ok_or_else(|| error("AVIF sequence has no mvhd box"))?;
    let (version, _, rest) = full_box(mvhd).ok_or_else(|| error("truncated mvhd box"))?;
    let movie_duration = if version == 1 {
        read_u64(rest, 20).ok_or_else(|| error("truncated mvhd box"))?
    } else {
        u64::from(read_u32(rest, 12).ok_or_else(|| error("truncated mvhd box"))?)
    };
    let mut tracks = Vec::new();
    for trak in parse_boxes(moov.body)?
        .into_iter()
        .filter(|item| &item.kind == b"trak")
    {
        if let Some(track) = parse_track(trak.body)? {
            tracks.push(track);
        }
    }
    Ok(Some(Movie {
        movie_duration,
        tracks,
    }))
}

fn parse_track(trak: &[u8]) -> Result<Option<Track>, ConvertError> {
    let tkhd = find_child(trak, b"tkhd").ok_or_else(|| error("AVIF track has no tkhd box"))?;
    let (version, _, rest) = full_box(tkhd).ok_or_else(|| error("truncated tkhd box"))?;
    let (id, track_duration) = if version == 1 {
        (
            read_u32(rest, 16).ok_or_else(|| error("truncated tkhd box"))?,
            read_u64(rest, 24).ok_or_else(|| error("truncated tkhd box"))?,
        )
    } else {
        (
            read_u32(rest, 8).ok_or_else(|| error("truncated tkhd box"))?,
            u64::from(read_u32(rest, 16).ok_or_else(|| error("truncated tkhd box"))?),
        )
    };
    let edit = parse_edit(trak)?;
    let auxiliary_to = parse_auxiliary(trak)?;
    let mdia = find_child(trak, b"mdia").ok_or_else(|| error("AVIF track has no mdia box"))?;
    let mdhd = find_child(mdia, b"mdhd").ok_or_else(|| error("AVIF track has no mdhd box"))?;
    let (mdhd_version, _, mdhd_rest) = full_box(mdhd).ok_or_else(|| error("truncated mdhd box"))?;
    let timescale = if mdhd_version == 1 {
        read_u32(mdhd_rest, 16).ok_or_else(|| error("truncated mdhd box"))?
    } else {
        read_u32(mdhd_rest, 8).ok_or_else(|| error("truncated mdhd box"))?
    };
    if timescale == 0 {
        return Err(error("the AVIF track has a zero timescale"));
    }
    let hdlr = find_child(mdia, b"hdlr").ok_or_else(|| error("AVIF track has no hdlr box"))?;
    let (_, _, hdlr_rest) = full_box(hdlr).ok_or_else(|| error("truncated hdlr box"))?;
    let handler: [u8; 4] = hdlr_rest
        .get(4..8)
        .ok_or_else(|| error("truncated hdlr box"))?
        .try_into()
        .expect("four bytes");
    let minf = find_child(mdia, b"minf").ok_or_else(|| error("AVIF track has no minf box"))?;
    let stbl = find_child(minf, b"stbl").ok_or_else(|| error("AVIF track has no stbl box"))?;
    let av1c = parse_sample_description(stbl)?;
    let samples = parse_sample_table(stbl)?;
    Ok(Some(Track {
        id,
        handler,
        timescale,
        track_duration,
        av1c,
        samples,
        edit,
        auxiliary_to,
    }))
}

fn parse_edit(trak: &[u8]) -> Result<Option<EditList>, ConvertError> {
    let Some(edts) = find_child(trak, b"edts") else {
        return Ok(None);
    };
    let Some(elst) = find_child(edts, b"elst") else {
        return Ok(None);
    };
    let (version, flags, rest) = full_box(elst).ok_or_else(|| error("truncated elst box"))?;
    let count = read_u32(rest, 0).ok_or_else(|| error("truncated elst box"))?;
    if count == 0 {
        return Ok(None);
    }
    let segment_duration = if version == 1 {
        read_u64(rest, 4).ok_or_else(|| error("truncated elst box"))?
    } else {
        u64::from(read_u32(rest, 4).ok_or_else(|| error("truncated elst box"))?)
    };
    Ok(Some(EditList {
        segment_duration,
        flags,
    }))
}

fn parse_auxiliary(trak: &[u8]) -> Result<Option<u32>, ConvertError> {
    let Some(tref) = find_child(trak, b"tref") else {
        return Ok(None);
    };
    let Some(auxl) = find_child(tref, b"auxl") else {
        return Ok(None);
    };
    let first = read_u32(auxl, 0).ok_or_else(|| error("truncated tref/auxl box"))?;
    Ok(Some(first))
}

fn parse_sample_description(stbl: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let stsd = find_child(stbl, b"stsd").ok_or_else(|| error("AVIF track has no stsd box"))?;
    let (_, _, rest) = full_box(stsd).ok_or_else(|| error("truncated stsd box"))?;
    let count = read_u32(rest, 0).ok_or_else(|| error("truncated stsd box"))?;
    if count == 0 {
        return Err(error("AVIF track has no sample description"));
    }
    let entries = parse_boxes(&rest[4..])?;
    let entry = entries
        .first()
        .ok_or_else(|| error("AVIF track has no sample description"))?;
    if &entry.kind != b"av01" {
        return Err(error("the AVIF track is not AV1"));
    }
    let body = entry.body;
    if body.len() < 78 {
        return Err(error("truncated av01 sample entry"));
    }
    let children = parse_boxes(&body[78..])?;
    let av1c = children
        .iter()
        .find(|item| &item.kind == b"av1C")
        .ok_or_else(|| error("the av01 sample entry has no av1C box"))?;
    Ok(av1c.body.to_vec())
}

fn parse_sample_table(stbl: &[u8]) -> Result<Vec<Sample>, ConvertError> {
    let stts = find_child(stbl, b"stts").ok_or_else(|| error("AVIF track has no stts box"))?;
    let (_, _, stts_rest) = full_box(stts).ok_or_else(|| error("truncated stts box"))?;
    let stts_count = read_u32(stts_rest, 0).ok_or_else(|| error("truncated stts box"))? as usize;
    let mut durations = Vec::new();
    for index in 0..stts_count {
        let entry = 4 + index * 8;
        let sample_count =
            read_u32(stts_rest, entry).ok_or_else(|| error("truncated stts box"))? as usize;
        let sample_delta =
            read_u32(stts_rest, entry + 4).ok_or_else(|| error("truncated stts box"))?;
        for _ in 0..sample_count {
            durations.push(u64::from(sample_delta));
        }
    }
    let stsz = find_child(stbl, b"stsz").ok_or_else(|| error("AVIF track has no stsz box"))?;
    let (_, _, stsz_rest) = full_box(stsz).ok_or_else(|| error("truncated stsz box"))?;
    let uniform_size = read_u32(stsz_rest, 0).ok_or_else(|| error("truncated stsz box"))?;
    let sample_count = read_u32(stsz_rest, 4).ok_or_else(|| error("truncated stsz box"))? as usize;
    let sizes: Vec<usize> = if uniform_size != 0 {
        vec![uniform_size as usize; sample_count]
    } else {
        (0..sample_count)
            .map(|index| {
                read_u32(stsz_rest, 8 + index * 4)
                    .map(|size| size as usize)
                    .ok_or_else(|| error("truncated stsz box"))
            })
            .collect::<Result<_, _>>()?
    };
    if durations.len() != sample_count {
        return Err(error("the AVIF sample timing and size tables disagree"));
    }
    let stsc = find_child(stbl, b"stsc").ok_or_else(|| error("AVIF track has no stsc box"))?;
    let (_, _, stsc_rest) = full_box(stsc).ok_or_else(|| error("truncated stsc box"))?;
    let stsc_count = read_u32(stsc_rest, 0).ok_or_else(|| error("truncated stsc box"))? as usize;
    let mut chunk_runs = Vec::with_capacity(stsc_count);
    for index in 0..stsc_count {
        let entry = 4 + index * 12;
        let first_chunk = read_u32(stsc_rest, entry).ok_or_else(|| error("truncated stsc box"))?;
        let samples_per_chunk =
            read_u32(stsc_rest, entry + 4).ok_or_else(|| error("truncated stsc box"))? as usize;
        chunk_runs.push((first_chunk, samples_per_chunk));
    }
    let chunk_offsets: Vec<u64> = if let Some(stco) = find_child(stbl, b"stco") {
        let (_, _, rest) = full_box(stco).ok_or_else(|| error("truncated stco box"))?;
        let count = read_u32(rest, 0).ok_or_else(|| error("truncated stco box"))? as usize;
        (0..count)
            .map(|index| {
                read_u32(rest, 4 + index * 4)
                    .map(u64::from)
                    .ok_or_else(|| error("truncated stco box"))
            })
            .collect::<Result<_, _>>()?
    } else if let Some(co64) = find_child(stbl, b"co64") {
        let (_, _, rest) = full_box(co64).ok_or_else(|| error("truncated co64 box"))?;
        let count = read_u32(rest, 0).ok_or_else(|| error("truncated co64 box"))? as usize;
        (0..count)
            .map(|index| read_u64(rest, 4 + index * 8).ok_or_else(|| error("truncated co64 box")))
            .collect::<Result<_, _>>()?
    } else {
        return Err(error("AVIF track has no chunk offset table"));
    };
    let mut samples = Vec::with_capacity(sample_count);
    let mut sample_index = 0usize;
    for (chunk_index, &chunk_offset) in chunk_offsets.iter().enumerate() {
        let chunk_number = (chunk_index + 1) as u32;
        let samples_per_chunk = chunk_runs
            .iter()
            .rev()
            .find(|(first_chunk, _)| *first_chunk <= chunk_number)
            .map(|(_, count)| *count)
            .ok_or_else(|| error("the AVIF chunk table is inconsistent"))?;
        let mut offset = chunk_offset;
        for _ in 0..samples_per_chunk {
            if sample_index >= sample_count {
                break;
            }
            let size = sizes[sample_index];
            samples.push(Sample {
                offset: usize::try_from(offset)
                    .map_err(|_| error("AVIF sample offset is too large"))?,
                size,
                duration: durations[sample_index],
            });
            offset = offset
                .checked_add(size as u64)
                .ok_or_else(|| error("AVIF sample offset overflow"))?;
            sample_index += 1;
        }
    }
    if sample_index != sample_count {
        return Err(error("the AVIF chunk table does not cover every sample"));
    }
    Ok(samples)
}

struct DecodedTrack {
    frames: Vec<(DecodedFrame, usize)>,
    color: ColorConfig,
}

fn decode_track(track: &Track, input: &[u8]) -> Result<DecodedTrack, ConvertError> {
    let config = Av1Config::parse(&track.av1c).map_err(gamut_error)?;
    let sequence = config.sequence_header(&[]).or_else(|_| {
        let first = track
            .samples
            .first()
            .and_then(|sample| input.get(sample.offset..sample.offset + sample.size))
            .unwrap_or(&[]);
        config.sequence_header(first)
    });
    let sequence = sequence.map_err(gamut_error)?;
    let color = sequence.color;
    let mut decoder = Rav1dDecoder::new_sequence()?;
    let mut frames = Vec::new();
    for (index, sample) in track.samples.iter().enumerate() {
        let bytes = input
            .get(sample.offset..sample.offset + sample.size)
            .ok_or_else(|| error("an AVIF sample lies outside the file"))?;
        let mut stream = Vec::new();
        config
            .full_stream(bytes, &mut stream)
            .map_err(gamut_error)?;
        let decoded = decoder.decode_temporal_unit(
            &stream,
            index as i64,
            i64::try_from(sample.duration).unwrap_or(i64::MAX),
        )?;
        for (frame, timestamp) in decoded {
            let sample_index = usize::try_from(timestamp)
                .ok()
                .filter(|&index| index < track.samples.len())
                .unwrap_or(index);
            frames.push((frame, sample_index));
        }
    }
    for (frame, timestamp) in decoder.flush()? {
        let sample_index = usize::try_from(timestamp)
            .ok()
            .filter(|&index| index < track.samples.len())
            .unwrap_or_else(|| track.samples.len().saturating_sub(1));
        frames.push((frame, sample_index));
    }
    Ok(DecodedTrack { frames, color })
}

fn decode_alpha_track(track: &Track, input: &[u8]) -> Result<Vec<Vec<u8>>, ConvertError> {
    let DecodedTrack { frames, color } = decode_track(track, input)?;
    let mut planes = Vec::with_capacity(frames.len());
    for (frame, _) in frames {
        let width = frame.width() as usize;
        let height = frame.height() as usize;
        let bit_depth = frame.bit_depth();
        let depth = BitDepth::from_bits(u32::from(bit_depth))
            .ok_or_else(|| error("unsupported AV1 bit depth"))?;
        let range = if color.full_range {
            ColorRange::Full
        } else {
            ColorRange::Limited
        };
        let matrix = YcbcrMatrix::monochrome(range, depth);
        let mut alpha = Vec::with_capacity(width * height);
        for &sample in frame.y().iter().take(width * height) {
            alpha.push(scale_to_8(matrix.expand_gray(sample), bit_depth));
        }
        planes.push(alpha);
    }
    Ok(planes)
}

fn scale_to_8(sample: u16, bit_depth: u8) -> u8 {
    if bit_depth <= 8 {
        sample as u8
    } else {
        (sample >> (bit_depth - 8)) as u8
    }
}

fn frame_to_rgba8(
    frame: &DecodedFrame,
    color: &ColorConfig,
) -> Result<image::RgbaImage, ConvertError> {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    if width == 0 || height == 0 {
        return Err(error("the AVIF frame has no pixels"));
    }
    let bit_depth = frame.bit_depth();
    let depth = BitDepth::from_bits(u32::from(bit_depth))
        .ok_or_else(|| error("unsupported AV1 bit depth"))?;
    let range = if color.full_range {
        ColorRange::Full
    } else {
        ColorRange::Limited
    };
    let y = frame.y();
    let cb = frame.cb();
    let cr = frame.cr();
    let chroma = frame.chroma();
    let (chroma_width, _) = frame.chroma_dimensions();
    let chroma_width = chroma_width as usize;
    let mut out = vec![0u8; width * height * 4];
    if chroma == ChromaFormat::Monochrome {
        let matrix = YcbcrMatrix::monochrome(range, depth);
        for (index, &sample) in y.iter().take(width * height).enumerate() {
            let gray = scale_to_8(matrix.expand_gray(sample), bit_depth);
            out[index * 4..index * 4 + 4].copy_from_slice(&[gray, gray, gray, 255]);
        }
    } else if color.matrix_coefficients == 0 {
        if chroma != ChromaFormat::Yuv444 {
            return Err(error("the AVIF identity matrix requires 4:4:4"));
        }
        for index in 0..width * height {
            let g = scale_to_8(y[index], bit_depth);
            let b = scale_to_8(cb[index], bit_depth);
            let r = scale_to_8(cr[index], bit_depth);
            out[index * 4..index * 4 + 4].copy_from_slice(&[r, g, b, 255]);
        }
    } else {
        let matrix = match color.matrix_coefficients {
            2 | 5 | 6 => MatrixCoefficients::Bt601,
            1 => MatrixCoefficients::Bt709,
            9 => MatrixCoefficients::Bt2020Ncl,
            other => MatrixCoefficients::from_code_point(u16::from(other))
                .ok_or_else(|| error("unsupported AVIF matrix coefficients"))?,
        };
        let matrix = YcbcrMatrix::new(matrix, range, depth).map_err(gamut_error)?;
        for row in 0..height {
            for col in 0..width {
                let index = row * width + col;
                let chroma_index = match chroma {
                    ChromaFormat::Yuv420 => (row / 2) * chroma_width + (col / 2),
                    ChromaFormat::Yuv422 => row * chroma_width + (col / 2),
                    ChromaFormat::Yuv444 => row * chroma_width + col,
                    ChromaFormat::Monochrome => unreachable!("handled above"),
                };
                let (r, g, b) = matrix.to_rgb(y[index], cb[chroma_index], cr[chroma_index]);
                out[index * 4..index * 4 + 4].copy_from_slice(&[
                    scale_to_8(r, bit_depth),
                    scale_to_8(g, bit_depth),
                    scale_to_8(b, bit_depth),
                    255,
                ]);
            }
        }
    }
    image::RgbaImage::from_raw(width as u32, height as u32, out)
        .ok_or_else(|| error("the decoded AVIF frame does not match its dimensions"))
}

fn ticks_to_delay(ticks: u64, timescale: u32) -> image::Delay {
    if ticks == 0 || timescale == 0 {
        return image::Delay::from_numer_denom_ms(0, 1);
    }
    let numerator = ticks.saturating_mul(1000);
    let denominator = u64::from(timescale);
    let divisor = gcd(numerator, denominator);
    let (mut num, mut den) = (numerator / divisor, denominator / divisor);
    while num > u64::from(u32::MAX) || den > u64::from(u32::MAX) {
        num = num.div_ceil(2);
        den = den.div_ceil(2);
    }
    image::Delay::from_numer_denom_ms(num as u32, den as u32)
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let remainder = a % b;
        a = b;
        b = remainder;
    }
    a.max(1)
}

fn loop_count(movie: &Movie, track: &Track) -> u16 {
    let Some(edit) = &track.edit else {
        return 0;
    };
    if edit.flags & 1 == 0 {
        return 1;
    }
    let track_duration = if track.track_duration != 0 {
        track.track_duration
    } else {
        movie.movie_duration
    };
    if track_duration == 0
        || track_duration == u64::from(u32::MAX)
        || track_duration == u64::MAX
        || edit.segment_duration == 0
    {
        return 0;
    }
    let plays = track_duration.div_ceil(edit.segment_duration);
    u16::try_from(plays).unwrap_or(u16::MAX).max(1)
}

/// Decodes an AVIF image sequence into its frames, delays and loop count.
/// Returns `None` when the file has no `moov` box, leaving a still AVIF to the
/// still-image path.
pub(crate) fn decode(input: &[u8]) -> Result<Option<Animation>, ConvertError> {
    let Some(movie) = parse_movie(input)? else {
        return Ok(None);
    };
    let primary = movie
        .tracks
        .iter()
        .find(|track| &track.handler == b"pict" && track.auxiliary_to.is_none())
        .or_else(|| movie.tracks.iter().find(|track| &track.handler == b"pict"))
        .ok_or_else(|| error("the AVIF sequence has no picture track"))?;
    let alpha = movie
        .tracks
        .iter()
        .find(|track| track.auxiliary_to == Some(primary.id));
    let DecodedTrack {
        frames: decoded_frames,
        color,
    } = decode_track(primary, input)?;
    if decoded_frames.is_empty() {
        return Err(error("the AVIF sequence has no frames"));
    }
    let alpha_frames = match alpha {
        Some(track) => Some(decode_alpha_track(track, input)?),
        None => None,
    };
    let loop_count = loop_count(&movie, primary);
    let mut frames = Vec::with_capacity(decoded_frames.len());
    for (index, (frame, sample_index)) in decoded_frames.iter().enumerate() {
        let mut rgba = frame_to_rgba8(frame, &color)?;
        if let Some(alpha_frames) = &alpha_frames {
            if let Some(alpha) = alpha_frames.get(index) {
                for (pixel, &a) in rgba.pixels_mut().zip(alpha.iter()) {
                    pixel[3] = a;
                }
            }
        }
        let delay = primary
            .samples
            .get(*sample_index)
            .map(|sample| ticks_to_delay(sample.duration, primary.timescale))
            .unwrap_or_else(|| image::Delay::from_numer_denom_ms(0, 1));
        frames.push(AnimationFrame { image: rgba, delay });
    }
    let width = frames[0].image.width();
    let height = frames[0].image.height();
    Ok(Some(Animation {
        width,
        height,
        frames,
        loop_count,
    }))
}

fn encode_error(message: &str) -> ConvertError {
    ConvertError::AvifEncode(message.to_owned())
}

struct TrackInfo<'a> {
    track_id: u32,
    av1c: &'a [u8],
    sample_sizes: &'a [u32],
    auxiliary_to: Option<u32>,
    chunk_offset: u32,
}

/// Encodes an animation as an AVIF image sequence.
pub(crate) fn encode(
    animation: &Animation,
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    if animation.frames.is_empty() {
        return Err(encode_error("the animation has no frames"));
    }
    let width = animation.width;
    let height = animation.height;
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(encode_error(
            "the AVIF sequence dimensions are out of range",
        ));
    }
    let has_alpha = animation
        .frames
        .iter()
        .any(|frame| frame.image.pixels().any(|pixel| pixel[3] != 255));
    let default_metadata = ImageMetadata::default();
    let mut color_samples = Vec::with_capacity(animation.frames.len());
    let mut alpha_samples = Vec::with_capacity(animation.frames.len());
    let mut color_av1c = None;
    let mut alpha_av1c = None;
    let mut base = None;
    for (index, frame) in animation.frames.iter().enumerate() {
        let image = image::DynamicImage::ImageRgba8(frame.image.clone());
        let frame_metadata = if index == 0 {
            metadata
        } else {
            &default_metadata
        };
        let still = avif::encode_still_with_alpha(&image, frame_metadata, options, has_alpha)?;
        let (color_config, color_sample, alpha) = {
            let container = AvifContainer::parse(&still).map_err(gamut_error)?;
            let primary = container.image().primary_item();
            let (color_config, color_sample) = extract_sample(&primary)?;
            let alpha = if has_alpha {
                let alpha_item = container
                    .image()
                    .alpha_auxiliary_of(primary.id())
                    .ok_or_else(|| encode_error("an encoded AVIF frame has no alpha auxiliary"))?;
                Some(extract_sample(&alpha_item)?)
            } else {
                None
            };
            (color_config, color_sample, alpha)
        };
        if index == 0 {
            color_av1c = Some(color_config);
            base = Some(still);
        } else if color_av1c.as_deref() != Some(color_config.as_slice()) {
            return Err(encode_error(
                "the AVIF frames have different AV1 configurations",
            ));
        }
        color_samples.push(color_sample);
        if let Some((alpha_config, alpha_sample)) = alpha {
            if index == 0 {
                alpha_av1c = Some(alpha_config);
            } else if alpha_av1c.as_deref() != Some(alpha_config.as_slice()) {
                return Err(encode_error(
                    "the AVIF alpha frames have different AV1 configurations",
                ));
            }
            alpha_samples.push(alpha_sample);
        }
    }
    let color_av1c = color_av1c.expect("at least one frame");
    let base = base.expect("at least one frame");
    let mut file = rewrite_ftyp_as_sequence(base)?;
    let mut deltas = Vec::with_capacity(animation.frames.len());
    for frame in &animation.frames {
        let (numer, denom) = frame.delay.numer_denom_ms();
        let ticks = if denom == 0 || numer == 0 {
            0
        } else {
            let value = u64::from(numer) * u64::from(MEDIA_TIMESCALE);
            let denominator = u64::from(denom) * 1000;
            let rounded = (value + denominator / 2) / denominator;
            rounded.max(1)
        };
        deltas.push(ticks);
    }
    let total_duration: u64 = deltas.iter().sum::<u64>().max(1);
    let (repeat_flags, track_duration) = if animation.loop_count == 0 {
        (1u32, u64::from(u32::MAX))
    } else if animation.loop_count == 1 {
        (0u32, total_duration)
    } else {
        (
            1u32,
            total_duration.saturating_mul(u64::from(animation.loop_count)),
        )
    };
    let color_sizes = sample_sizes(&color_samples)?;
    let alpha_sizes = sample_sizes(&alpha_samples)?;
    let color_payload: u64 = color_samples.iter().map(|sample| sample.len() as u64).sum();
    let alpha_av1c = alpha_av1c.as_deref();
    let mut tracks = vec![TrackInfo {
        track_id: 1,
        av1c: &color_av1c,
        sample_sizes: &color_sizes,
        auxiliary_to: None,
        chunk_offset: 0,
    }];
    if has_alpha {
        tracks.push(TrackInfo {
            track_id: 2,
            av1c: alpha_av1c.expect("alpha frames"),
            sample_sizes: &alpha_sizes,
            auxiliary_to: Some(1),
            chunk_offset: 0,
        });
    }
    let mut moov = build_moov(&MoovInfo {
        width,
        height,
        deltas: &deltas,
        tracks: &tracks,
        media_duration: total_duration,
        track_duration,
        repeat_flags,
    })?;
    let mdat_offset = file
        .len()
        .checked_add(moov.len())
        .and_then(|offset| offset.checked_add(8))
        .ok_or_else(|| encode_error("the AVIF sequence is too large"))?;
    let mdat_offset = u32::try_from(mdat_offset)
        .map_err(|_| encode_error("the AVIF sequence is too large for a 32-bit chunk offset"))?;
    let alpha_offset = u32::try_from(u64::from(mdat_offset) + color_payload)
        .map_err(|_| encode_error("the AVIF sequence is too large for a 32-bit chunk offset"))?;
    let mut tracks = vec![TrackInfo {
        track_id: 1,
        av1c: &color_av1c,
        sample_sizes: &color_sizes,
        auxiliary_to: None,
        chunk_offset: mdat_offset,
    }];
    if has_alpha {
        tracks.push(TrackInfo {
            track_id: 2,
            av1c: alpha_av1c.expect("alpha frames"),
            sample_sizes: &alpha_sizes,
            auxiliary_to: Some(1),
            chunk_offset: alpha_offset,
        });
    }
    moov = build_moov(&MoovInfo {
        width,
        height,
        deltas: &deltas,
        tracks: &tracks,
        media_duration: total_duration,
        track_duration,
        repeat_flags,
    })?;
    file.extend_from_slice(&moov);
    let payload_len: u64 = color_payload
        + alpha_samples
            .iter()
            .map(|sample| sample.len() as u64)
            .sum::<u64>();
    let mdat_size = u32::try_from(
        8u64.checked_add(payload_len)
            .ok_or_else(|| encode_error("the AVIF sequence is too large"))?,
    )
    .map_err(|_| encode_error("the AVIF sequence is too large"))?;
    file.extend_from_slice(&mdat_size.to_be_bytes());
    file.extend_from_slice(b"mdat");
    for sample in &color_samples {
        file.extend_from_slice(sample);
    }
    for sample in &alpha_samples {
        file.extend_from_slice(sample);
    }
    Ok(file)
}

fn extract_sample(item: &gamut_avif::AvifItem<'_>) -> Result<(Vec<u8>, Vec<u8>), ConvertError> {
    let (kind, config_bytes) = item
        .codec_configuration()
        .ok_or_else(|| encode_error("the encoded AVIF frame has no av1C record"))?;
    if kind != b"av1C" {
        return Err(encode_error("the encoded AVIF frame is not AV1"));
    }
    let config = Av1Config::parse(config_bytes).map_err(gamut_error)?;
    let payload = &item.as_isobmff_item().payload;
    let mut sample = Vec::new();
    config
        .full_stream(payload, &mut sample)
        .map_err(gamut_error)?;
    Ok((config_bytes.to_vec(), sample))
}

fn sample_sizes(samples: &[Vec<u8>]) -> Result<Vec<u32>, ConvertError> {
    samples
        .iter()
        .map(|sample| {
            u32::try_from(sample.len()).map_err(|_| encode_error("an AVIF sample is too large"))
        })
        .collect()
}

fn rewrite_ftyp_as_sequence(mut file: Vec<u8>) -> Result<Vec<u8>, ConvertError> {
    if file.len() < 16 || &file[4..8] != b"ftyp" {
        return Err(encode_error("the encoded AVIF frame has no ftyp box"));
    }
    let size = u32::from_be_bytes(file[0..4].try_into().expect("four bytes")) as usize;
    if size < 16 || size > file.len() || !(size - 16).is_multiple_of(4) {
        return Err(encode_error(
            "the encoded AVIF frame has an unusable ftyp box",
        ));
    }
    file[8..12].copy_from_slice(b"avis");
    let brands: [&[u8; 4]; 6] = [b"avis", b"avif", b"mif1", b"miaf", b"msf1", b"iso8"];
    let count = (size - 16) / 4;
    for index in 0..count {
        let brand = brands[index % brands.len()];
        file[16 + index * 4..20 + index * 4].copy_from_slice(brand);
    }
    Ok(file)
}

struct MoovInfo<'a> {
    width: u32,
    height: u32,
    deltas: &'a [u64],
    tracks: &'a [TrackInfo<'a>],
    media_duration: u64,
    track_duration: u64,
    repeat_flags: u32,
}

fn build_moov(info: &MoovInfo<'_>) -> Result<Vec<u8>, ConvertError> {
    let MoovInfo {
        width,
        height,
        deltas,
        tracks,
        media_duration,
        track_duration,
        repeat_flags,
    } = *info;
    let sample_count = deltas.len();
    let media_duration = u32::try_from(media_duration)
        .map_err(|_| encode_error("the AVIF animation is too long"))?;
    let track_duration = u32::try_from(track_duration)
        .map_err(|_| encode_error("the AVIF animation is too long"))?;
    let mut body = Vec::new();
    let mut mvhd = Vec::new();
    mvhd.extend_from_slice(&0u32.to_be_bytes());
    mvhd.extend_from_slice(&0u32.to_be_bytes());
    mvhd.extend_from_slice(&MEDIA_TIMESCALE.to_be_bytes());
    mvhd.extend_from_slice(&track_duration.to_be_bytes());
    mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    mvhd.extend_from_slice(&0x0100u16.to_be_bytes());
    mvhd.extend_from_slice(&0u16.to_be_bytes());
    mvhd.extend_from_slice(&[0u8; 8]);
    mvhd.extend_from_slice(&IDENTITY_MATRIX);
    mvhd.extend_from_slice(&[0u8; 24]);
    mvhd.extend_from_slice(&((tracks.len() as u32) + 1).to_be_bytes());
    push_full_box(&mut body, b"mvhd", 0, 0, &mvhd);
    for track in tracks {
        if track.sample_sizes.len() != sample_count {
            return Err(encode_error("an AVIF track does not cover every frame"));
        }
        let mut trak = Vec::new();
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&track.track_id.to_be_bytes());
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&track_duration.to_be_bytes());
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&0i16.to_be_bytes());
        tkhd.extend_from_slice(&0i16.to_be_bytes());
        tkhd.extend_from_slice(&0i16.to_be_bytes());
        tkhd.extend_from_slice(&0u16.to_be_bytes());
        tkhd.extend_from_slice(&IDENTITY_MATRIX);
        tkhd.extend_from_slice(&(width << 16).to_be_bytes());
        tkhd.extend_from_slice(&(height << 16).to_be_bytes());
        push_full_box(&mut trak, b"tkhd", 0, 0x0000_0003, &tkhd);
        if let Some(target) = track.auxiliary_to {
            let mut auxl = Vec::new();
            auxl.extend_from_slice(&target.to_be_bytes());
            let mut tref = Vec::new();
            push_box(&mut tref, b"auxl", &auxl);
            push_box(&mut trak, b"tref", &tref);
        }
        let mut elst = Vec::new();
        elst.extend_from_slice(&1u32.to_be_bytes());
        elst.extend_from_slice(&media_duration.to_be_bytes());
        elst.extend_from_slice(&0i32.to_be_bytes());
        elst.extend_from_slice(&1i16.to_be_bytes());
        elst.extend_from_slice(&0i16.to_be_bytes());
        let mut edts = Vec::new();
        push_full_box(&mut edts, b"elst", 0, repeat_flags, &elst);
        push_box(&mut trak, b"edts", &edts);
        let mut mdia = Vec::new();
        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&MEDIA_TIMESCALE.to_be_bytes());
        mdhd.extend_from_slice(&media_duration.to_be_bytes());
        mdhd.extend_from_slice(&0x55c4u16.to_be_bytes());
        mdhd.extend_from_slice(&0u16.to_be_bytes());
        push_full_box(&mut mdia, b"mdhd", 0, 0, &mdhd);
        let mut hdlr = Vec::new();
        hdlr.extend_from_slice(&0u32.to_be_bytes());
        hdlr.extend_from_slice(if track.auxiliary_to.is_some() {
            b"auxv"
        } else {
            b"pict"
        });
        hdlr.extend_from_slice(&[0u8; 12]);
        hdlr.extend_from_slice(b"PictureHandler\0");
        push_full_box(&mut mdia, b"hdlr", 0, 0, &hdlr);
        let mut minf = Vec::new();
        let mut vmhd = Vec::new();
        vmhd.extend_from_slice(&0u16.to_be_bytes());
        vmhd.extend_from_slice(&[0u8; 6]);
        push_full_box(&mut minf, b"vmhd", 0, 1, &vmhd);
        let mut dinf = Vec::new();
        let mut dref = Vec::new();
        dref.extend_from_slice(&1u32.to_be_bytes());
        push_full_box(&mut dref, b"url ", 0, 1, &[]);
        push_full_box(&mut dinf, b"dref", 0, 0, &dref);
        push_box(&mut minf, b"dinf", &dinf);
        let mut stbl = Vec::new();
        let mut stsd = Vec::new();
        stsd.extend_from_slice(&1u32.to_be_bytes());
        let mut av01 = Vec::new();
        av01.extend_from_slice(&[0u8; 6]);
        av01.extend_from_slice(&1u16.to_be_bytes());
        av01.extend_from_slice(&0u16.to_be_bytes());
        av01.extend_from_slice(&0u16.to_be_bytes());
        av01.extend_from_slice(&[0u8; 12]);
        av01.extend_from_slice(&(width as u16).to_be_bytes());
        av01.extend_from_slice(&(height as u16).to_be_bytes());
        av01.extend_from_slice(&0x0048_0000u32.to_be_bytes());
        av01.extend_from_slice(&0x0048_0000u32.to_be_bytes());
        av01.extend_from_slice(&0u32.to_be_bytes());
        av01.extend_from_slice(&1u16.to_be_bytes());
        av01.extend_from_slice(&[0u8; 32]);
        av01.extend_from_slice(&0x0018u16.to_be_bytes());
        av01.extend_from_slice(&0xffffu16.to_be_bytes());
        push_box(&mut av01, b"av1C", track.av1c);
        if track.auxiliary_to.is_some() {
            let mut auxi = Vec::new();
            auxi.extend_from_slice(b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0");
            push_full_box(&mut av01, b"auxi", 0, 0, &auxi);
        }
        push_box(&mut stsd, b"av01", &av01);
        push_full_box(&mut stbl, b"stsd", 0, 0, &stsd);
        let mut stts = Vec::new();
        stts.extend_from_slice(&(sample_count as u32).to_be_bytes());
        for &delta in deltas {
            stts.extend_from_slice(&1u32.to_be_bytes());
            stts.extend_from_slice(
                &u32::try_from(delta)
                    .map_err(|_| encode_error("an AVIF frame delay is too long"))?
                    .to_be_bytes(),
            );
        }
        push_full_box(&mut stbl, b"stts", 0, 0, &stts);
        let mut stsc = Vec::new();
        stsc.extend_from_slice(&1u32.to_be_bytes());
        stsc.extend_from_slice(&1u32.to_be_bytes());
        stsc.extend_from_slice(&(sample_count as u32).to_be_bytes());
        stsc.extend_from_slice(&1u32.to_be_bytes());
        push_full_box(&mut stbl, b"stsc", 0, 0, &stsc);
        let mut stsz = Vec::new();
        stsz.extend_from_slice(&0u32.to_be_bytes());
        stsz.extend_from_slice(&(sample_count as u32).to_be_bytes());
        for &size in track.sample_sizes {
            stsz.extend_from_slice(&size.to_be_bytes());
        }
        push_full_box(&mut stbl, b"stsz", 0, 0, &stsz);
        let mut stco = Vec::new();
        stco.extend_from_slice(&1u32.to_be_bytes());
        stco.extend_from_slice(&track.chunk_offset.to_be_bytes());
        push_full_box(&mut stbl, b"stco", 0, 0, &stco);
        let mut stss = Vec::new();
        stss.extend_from_slice(&(sample_count as u32).to_be_bytes());
        for index in 1..=sample_count {
            stss.extend_from_slice(&(index as u32).to_be_bytes());
        }
        push_full_box(&mut stbl, b"stss", 0, 0, &stss);
        push_box(&mut minf, b"stbl", &stbl);
        push_box(&mut mdia, b"minf", &minf);
        push_box(&mut trak, b"mdia", &mdia);
        push_box(&mut body, b"trak", &trak);
    }
    let mut moov = Vec::new();
    push_box(&mut moov, b"moov", &body);
    Ok(moov)
}

fn push_box(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    let size = 8 + body.len() as u32;
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
}

fn push_full_box(out: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) {
    let size = 12 + body.len() as u32;
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.push(version);
    out.extend_from_slice(&flags.to_be_bytes()[1..]);
    out.extend_from_slice(body);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{convert_bytes, convert_bytes_with_options};
    use crate::format::OutputFormat;
    use crate::test_support::fixture_path;
    use image::AnimationDecoder;
    use std::io::Cursor;
    use std::path::PathBuf;

    #[test]
    fn ticks_become_millisecond_delays() {
        assert_eq!(
            ticks_to_delay(1024, 10240),
            image::Delay::from_numer_denom_ms(100, 1)
        );
        assert_eq!(
            ticks_to_delay(1, 30),
            image::Delay::from_numer_denom_ms(100, 3)
        );
        assert_eq!(
            ticks_to_delay(0, 1000),
            image::Delay::from_numer_denom_ms(0, 1)
        );
    }

    fn track(edit: Option<EditList>, track_duration: u64) -> Track {
        Track {
            id: 1,
            handler: *b"pict",
            timescale: 1000,
            track_duration,
            av1c: Vec::new(),
            samples: Vec::new(),
            edit,
            auxiliary_to: None,
        }
    }

    #[test]
    fn loop_count_follows_the_edit_list() {
        let movie = Movie {
            movie_duration: 0,
            tracks: Vec::new(),
        };
        assert_eq!(loop_count(&movie, &track(None, 1000)), 0);
        assert_eq!(
            loop_count(
                &movie,
                &track(
                    Some(EditList {
                        segment_duration: 1000,
                        flags: 0,
                    }),
                    1000
                )
            ),
            1
        );
        assert_eq!(
            loop_count(
                &movie,
                &track(
                    Some(EditList {
                        segment_duration: 1000,
                        flags: 1,
                    }),
                    3000
                )
            ),
            3
        );
        assert_eq!(
            loop_count(
                &movie,
                &track(
                    Some(EditList {
                        segment_duration: 1000,
                        flags: 1,
                    }),
                    u64::MAX
                )
            ),
            0
        );
        assert_eq!(
            loop_count(
                &movie,
                &track(
                    Some(EditList {
                        segment_duration: 1000,
                        flags: 1,
                    }),
                    0
                )
            ),
            0
        );
    }

    #[test]
    fn decodes_the_avif_sequence_fixture() {
        let input = std::fs::read(fixture_path("sample-avif-sequence.avif")).unwrap();
        let animation = decode(&input).unwrap().unwrap();
        assert_eq!((animation.width, animation.height), (150, 150));
        assert_eq!(animation.frames.len(), 5);
        assert_eq!(animation.loop_count, 1);
        for frame in &animation.frames {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(100, 3));
        }
    }

    #[test]
    fn decodes_the_animated_avif_fixture() {
        let input = std::fs::read(fixture_path("sample-animated.avif")).unwrap();
        let animation = decode(&input).unwrap().unwrap();
        assert_eq!(animation.loop_count, 3);
        assert_eq!(animation.frames.len(), 3);
        for (frame, (delay, color)) in animation.frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.image.get_pixel(0, 0).0, color);
        }
    }

    #[test]
    fn animated_avif_converts_to_gif_webp_and_apng() {
        let input = std::fs::read(fixture_path("sample-animated.avif")).unwrap();

        let gif = convert_bytes("animated.avif", &input, OutputFormat::Gif).unwrap();
        assert_eq!(gif[0].name, PathBuf::from("animated.gif"));
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(&gif[0].bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 3),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }

        let webp = convert_bytes_with_options(
            "animated.avif",
            &input,
            OutputFormat::Webp,
            crate::options::ConversionOptions {
                webp_lossless: true,
                ..Default::default()
            },
        )
        .unwrap();
        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(&webp[0].bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 3),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }

        let apng = convert_bytes("animated.avif", &input, OutputFormat::Apng).unwrap();
        let animation = crate::images::apng::decode(&apng[0].bytes)
            .unwrap()
            .unwrap();
        assert_eq!(animation.loop_count, 3);
        assert_eq!(animation.frames.len(), 3);
        for (frame, (delay, color)) in animation.frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.image.get_pixel(0, 0).0, color);
        }
    }

    #[test]
    fn animated_jxl_converts_to_avif_and_back() {
        let input = std::fs::read(fixture_path("sample-animated.jxl")).unwrap();
        let avif = convert_bytes("animated.jxl", &input, OutputFormat::Avif).unwrap();
        assert_eq!(avif[0].name, PathBuf::from("animated.avif"));
        assert!(crate::shared::is_avif_input(&avif[0].bytes));
        let animation = decode(&avif[0].bytes).unwrap().unwrap();
        assert_eq!(animation.loop_count, 3);
        assert_eq!(animation.frames.len(), 3);
        for (frame, (delay, color)) in animation.frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.image.get_pixel(0, 0).0, color);
        }
        let apng = convert_bytes("animated.avif", &avif[0].bytes, OutputFormat::Apng).unwrap();
        let animation = crate::images::apng::decode(&apng[0].bytes)
            .unwrap()
            .unwrap();
        assert_eq!(animation.loop_count, 3);
        assert_eq!(animation.frames.len(), 3);
        for (frame, (delay, color)) in animation.frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.image.get_pixel(0, 0).0, color);
        }
    }

    #[test]
    fn animated_avif_with_alpha_keeps_transparency() {
        use image::codecs::gif::GifEncoder;
        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        let mut first = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        first.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut second = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        second.put_pixel(1, 1, image::Rgba([0, 0, 255, 255]));
        encoder
            .encode_frames([
                image::Frame::from_parts(first, 0, 0, image::Delay::from_numer_denom_ms(100, 1)),
                image::Frame::from_parts(second, 0, 0, image::Delay::from_numer_denom_ms(200, 1)),
            ])
            .unwrap();
        drop(encoder);
        let avif = convert_bytes("animated.gif", &gif, OutputFormat::Avif).unwrap();
        let animation = decode(&avif[0].bytes).unwrap().unwrap();
        assert_eq!(animation.frames.len(), 2);
        assert_eq!(
            animation.frames[0].image.get_pixel(0, 0).0,
            [255, 0, 0, 255]
        );
        assert_eq!(animation.frames[0].image.get_pixel(1, 1).0[3], 0);
        assert_eq!(
            animation.frames[1].image.get_pixel(1, 1).0,
            [0, 0, 255, 255]
        );
        assert_eq!(animation.frames[1].image.get_pixel(0, 0).0[3], 0);
    }
}

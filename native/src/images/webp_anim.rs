// SPDX-License-Identifier: GPL-2.0-or-later

//! Animated WebP output for animated GIF and WebP input.
//!
//! `image`'s WebP encoder writes one still frame, so an animated GIF or WebP
//! converted through the still-image path kept only its first frame. This
//! module decodes every frame, encodes each one as a lossy VP8 or lossless
//! VP8L image and wraps them in the RIFF `VP8X`/`ANIM`/`ANMF` container,
//! preserving the per-frame delays, the loop count and any EXIF/ICC blocks.

use crate::error::ConvertError;
use crate::image_metadata::ImageMetadata;
use crate::images::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use crate::options::ConversionOptions;
use image::{AnimationDecoder, ImageDecoder, ImageEncoder};
use std::io::Cursor;

/// Encodes an animated GIF as an animated WebP. Returns `None` when the GIF
/// holds a single frame, leaving it to the still-image path.
pub(crate) fn encode_gif(
    input: &[u8],
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(input))?;
    decoder.set_limits(image_limits())?;
    let (width, height) = decoder.dimensions();
    let loop_count = loop_count_u16(decoder.loop_count());
    encode_frames(
        width,
        height,
        loop_count,
        decoder.into_frames(),
        &ImageMetadata::default(),
        options,
    )
}

/// Encodes an animated WebP as an animated WebP, keeping its frames, timing,
/// loop count and metadata. Returns `None` when the input holds a single
/// frame, leaving it to the still-image path.
pub(crate) fn encode_webp(
    input: &[u8],
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(input))?;
    decoder.set_limits(image_limits())?;
    let (width, height) = decoder.dimensions();
    let loop_count = loop_count_u16(decoder.loop_count());
    encode_frames(
        width,
        height,
        loop_count,
        decoder.into_frames(),
        metadata,
        options,
    )
}

fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    limits
}

fn loop_count_u16(loop_count: image::metadata::LoopCount) -> u16 {
    match loop_count {
        image::metadata::LoopCount::Infinite => 0,
        image::metadata::LoopCount::Finite(count) => u16::try_from(count.get()).unwrap_or(u16::MAX),
    }
}

fn encode_frames<I>(
    width: u32,
    height: u32,
    loop_count: u16,
    mut frames: I,
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError>
where
    I: Iterator<Item = image::ImageResult<image::Frame>>,
{
    if width == 0 || height == 0 {
        return Ok(None);
    }
    let Some(first) = frames.next() else {
        return Ok(None);
    };
    let first = first?;
    let Some(second) = frames.next() else {
        return Ok(None);
    };
    let second = second?;

    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    let mut vp8x = Vec::with_capacity(10);
    vp8x.push(0);
    vp8x.extend_from_slice(&[0, 0, 0]);
    push_u24_le(&mut vp8x, width - 1);
    push_u24_le(&mut vp8x, height - 1);
    push_chunk(&mut body, b"VP8X", &vp8x);

    if let Some(icc) = &metadata.icc {
        push_chunk(&mut body, b"ICCP", icc);
    }

    let mut anim = Vec::with_capacity(6);
    anim.extend_from_slice(&[0, 0, 0, 0]);
    anim.extend_from_slice(&loop_count.to_le_bytes());
    push_chunk(&mut body, b"ANIM", &anim);

    let mut has_alpha = false;
    for frame in [Ok(first), Ok(second)].into_iter().chain(frames) {
        let frame = frame?;
        has_alpha |= frame.buffer().pixels().any(|pixel| pixel[3] != 255);
        let image_chunks = encode_frame(frame.buffer(), options)?;
        let mut anmf = Vec::with_capacity(16 + image_chunks.len());
        anmf.extend_from_slice(&[0, 0, 0]);
        anmf.extend_from_slice(&[0, 0, 0]);
        push_u24_le(&mut anmf, width - 1);
        push_u24_le(&mut anmf, height - 1);
        push_u24_le(&mut anmf, delay_ms(frame.delay()));
        anmf.push(0x02);
        anmf.extend_from_slice(&image_chunks);
        push_chunk(&mut body, b"ANMF", &anmf);
    }

    if let Some(exif) = &metadata.exif {
        push_chunk(&mut body, b"EXIF", exif);
    }

    // VP8X flags: animation (0x02), alpha (0x10), EXIF (0x08), ICC (0x20).
    let mut flags = 0x02;
    if has_alpha {
        flags |= 0x10;
    }
    if metadata.exif.is_some() {
        flags |= 0x08;
    }
    if metadata.icc.is_some() {
        flags |= 0x20;
    }
    body[12] = flags;

    let mut output = Vec::with_capacity(8 + body.len());
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&0u32.to_le_bytes());
    output.extend_from_slice(&body);
    let riff_size = u32::try_from(output.len() - 8).map_err(|_| {
        ConvertError::Image(image::ImageError::Encoding(
            image::error::EncodingError::new(
                image::ImageFormat::WebP.into(),
                "the animated WebP is larger than 4 GiB",
            ),
        ))
    })?;
    output[4..8].copy_from_slice(&riff_size.to_le_bytes());
    Ok(Some(output))
}

fn encode_frame(
    frame: &image::RgbaImage,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    let encoded = if options.webp_lossless {
        let mut output = Cursor::new(Vec::new());
        let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut output);
        encoder.write_image(
            frame.as_raw(),
            frame.width(),
            frame.height(),
            image::ExtendedColorType::Rgba8,
        )?;
        output.into_inner()
    } else {
        webp_lossy::Encoder::new(super::webp_lossy_config(options))
            .encode_rgba(frame.width(), frame.height(), frame.as_raw())
            .map_err(super::webp_lossy_error)?
    };
    let mut chunks = Vec::new();
    for chunk in webp_image_chunks(&encoded)? {
        chunks.extend_from_slice(chunk);
    }
    Ok(chunks)
}

/// Returns the complete image chunks (`ALPH`, `VP8 ` or `VP8L`, with headers
/// and padding) from a still WebP file, ready to be placed inside an `ANMF`
/// chunk.
fn webp_image_chunks(webp: &[u8]) -> Result<Vec<&[u8]>, ConvertError> {
    let invalid = || {
        ConvertError::Image(image::ImageError::Encoding(
            image::error::EncodingError::new(
                image::ImageFormat::WebP.into(),
                "the WebP encoder produced no image chunk",
            ),
        ))
    };
    if webp.len() < 12 || &webp[0..4] != b"RIFF" || &webp[8..12] != b"WEBP" {
        return Err(invalid());
    }
    let mut chunks = Vec::new();
    let mut position = 12;
    while position + 8 <= webp.len() {
        let kind = &webp[position..position + 4];
        let size = u32::from_le_bytes(
            webp[position + 4..position + 8]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        let end = position
            .checked_add(8)
            .and_then(|start| start.checked_add(size))
            .ok_or_else(invalid)?;
        if end > webp.len() {
            return Err(invalid());
        }
        let padded_end = end + (size & 1);
        if kind == b"ALPH" || kind == b"VP8 " || kind == b"VP8L" {
            chunks.push(webp.get(position..padded_end).ok_or_else(invalid)?);
        }
        position = padded_end;
    }
    if chunks.is_empty() {
        return Err(invalid());
    }
    Ok(chunks)
}

fn delay_ms(delay: image::Delay) -> u32 {
    let (numerator, denominator) = delay.numer_denom_ms();
    if denominator == 0 {
        return 0;
    }
    let milliseconds = (u64::from(numerator) + u64::from(denominator) / 2) / u64::from(denominator);
    milliseconds.min(0xFF_FFFF) as u32
}

fn push_u24_le(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes()[..3]);
}

fn push_chunk(output: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    output.extend_from_slice(kind);
    output.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    output.extend_from_slice(payload);
    if payload.len() & 1 == 1 {
        output.push(0);
    }
}

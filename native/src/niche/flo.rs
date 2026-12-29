// SPDX-License-Identifier: GPL-2.0-or-later

//! Flo audio (`.flo`) decoding and encoding.
//!
//! The website uses the `@flo-audio/reflo` WebAssembly build of the same
//! codec. The native app links `libflo-audio`, the pure-Rust crate behind it,
//! and feeds decoded samples through the normal audio pipeline.

use crate::audio::DecodedAudio;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;

fn flo_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "flo",
        message: message.into(),
    }
}

pub(crate) fn is_flo(input: &[u8], extension: &str) -> bool {
    extension == "flo" || input.starts_with(b"FLO!")
}

pub(crate) fn probe(input: &[u8]) -> Result<(u32, usize), ConvertError> {
    let file = libflo_audio::Reader::new()
        .read(input)
        .map_err(|error| flo_error(format!("could not read the flo file: {error}")))?;
    Ok((file.header.sample_rate, file.header.channels as usize))
}

pub(crate) fn decode(input: &[u8]) -> Result<DecodedAudio, ConvertError> {
    let reader = libflo_audio::Reader::new();
    let file = reader
        .read(input)
        .map_err(|error| flo_error(format!("could not read the flo file: {error}")))?;
    let sample_rate = file.header.sample_rate;
    let channels = file.header.channels as usize;
    let is_lossy = file.header.flags & 0x01 != 0;
    let samples = if is_lossy {
        let mut decoder = libflo_audio::LossyDecoder::new(sample_rate, file.header.channels);
        let mut all_samples = Vec::new();
        let mut frame_count = 0;
        for frame in &file.frames {
            if frame.channels.is_empty() {
                continue;
            }
            let frame_data = &frame.channels[0].residuals;
            let transform_frame = libflo_audio::deserialize_frame(frame_data)
                .ok_or_else(|| flo_error("Failed to deserialize lossy frame"))?;
            let frame_samples = decoder.decode_frame(&transform_frame);
            if frame_count > 0 {
                all_samples.extend(frame_samples);
            }
            frame_count += 1;
        }
        all_samples
    } else {
        libflo_audio::Decoder::new()
            .decode_file(&file)
            .map_err(|error| flo_error(format!("lossless decoding failed: {error}")))?
    };
    Ok(DecodedAudio {
        samples,
        channels,
        sample_rate,
        source_bits: Some(u16::from(file.header.bit_depth)),
    })
}

pub(crate) fn encode(audio: &DecodedAudio) -> Result<Vec<u8>, ConvertError> {
    if audio.channels == 0 || audio.channels > u8::MAX as usize {
        return Err(flo_error("the audio has an unsupported channel count"));
    }
    let mut metadata = libflo_audio::FloMetadata::new();
    let frames = audio.samples.len() / audio.channels;
    metadata.length_ms = Some(if audio.sample_rate == 0 {
        0
    } else {
        (frames as f64 / f64::from(audio.sample_rate) * 1000.0) as u64
    });
    metadata.flo_encoder_version = Some("convert2it".to_owned());
    let metadata_bytes = metadata.to_msgpack().unwrap_or_default();
    let encoder =
        libflo_audio::Encoder::new(audio.sample_rate, audio.channels as u8, 16).with_compression(5);
    encoder
        .encode(&audio.samples, &metadata_bytes)
        .map_err(|error| flo_error(format!("encoding failed: {error}")))
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if target == OutputFormat::Flo
        && (is_flo(input, extension) || crate::shared::is_audio_extension(extension))
    {
        let audio = if is_flo(input, extension) {
            decode(input)?
        } else {
            crate::audio::apply_audio_options(
                crate::audio::decode_audio(input, extension, options.audio_track)?,
                options,
            )?
        };
        let bytes = encode(&audio)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flo_round_trips_samples() {
        let audio = DecodedAudio {
            samples: (0..2000)
                .map(|index| (index as f32 * 0.05).sin() * 0.5)
                .collect(),
            channels: 1,
            sample_rate: 8000,
            source_bits: Some(16),
        };
        let encoded = encode(&audio).unwrap();
        assert!(encoded.starts_with(b"FLO!"));
        let decoded = decode(&encoded).unwrap();
        assert_eq!(decoded.channels, 1);
        assert_eq!(decoded.sample_rate, 8000);
        assert_eq!(decoded.samples.len(), audio.samples.len());
        let max_error = decoded
            .samples
            .iter()
            .zip(&audio.samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_error < 0.01, "max error {max_error}");
    }
}

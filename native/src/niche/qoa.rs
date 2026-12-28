// SPDX-License-Identifier: GPL-2.0-or-later

//! Quite OK Audio (`.qoa`) decoding and encoding.
//!
//! A direct Rust port of Dominic Szablewski's MIT-licensed QOA reference
//! implementation (https://github.com/phoboslab/qoa), which the website uses
//! through `qoa-fu`. The codec is a 16-bit LMS predictor with 20-sample,
//! 3-bit-residual slices.

use crate::audio::{decode_audio, encode_wav, AudioBitDepth, DecodedAudio};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;

const QOA_MAGIC: u32 = 0x716f_6166;
const QOA_SLICE_LEN: usize = 20;
const QOA_SLICES_PER_FRAME: usize = 256;
const QOA_FRAME_LEN: usize = QOA_SLICE_LEN * QOA_SLICES_PER_FRAME;
const QOA_LMS_LEN: usize = 4;
const QOA_MAX_CHANNELS: usize = 8;

const QUANT_TAB: [i32; 17] = [7, 7, 7, 5, 5, 3, 3, 1, 0, 0, 2, 2, 4, 4, 6, 6, 6];

const RECIPROCAL_TAB: [i32; 16] = [
    65536, 9363, 3121, 1457, 781, 475, 311, 216, 156, 117, 90, 71, 57, 47, 39, 32,
];

const DEQUANT_TAB: [[i32; 8]; 16] = [
    [1, -1, 3, -3, 5, -5, 7, -7],
    [5, -5, 18, -18, 32, -32, 49, -49],
    [16, -16, 53, -53, 95, -95, 147, -147],
    [34, -34, 113, -113, 203, -203, 315, -315],
    [63, -63, 210, -210, 378, -378, 588, -588],
    [104, -104, 345, -345, 621, -621, 966, -966],
    [158, -158, 528, -528, 950, -950, 1477, -1477],
    [228, -228, 760, -760, 1368, -1368, 2128, -2128],
    [316, -316, 1053, -1053, 1895, -1895, 2947, -2947],
    [422, -422, 1405, -1405, 2529, -2529, 3934, -3934],
    [548, -548, 1828, -1828, 3290, -3290, 5117, -5117],
    [696, -696, 2320, -2320, 4176, -4176, 6496, -6496],
    [868, -868, 2893, -2893, 5207, -5207, 8099, -8099],
    [1064, -1064, 3548, -3548, 6386, -6386, 9933, -9933],
    [1286, -1286, 4288, -4288, 7718, -7718, 12005, -12005],
    [1536, -1536, 5120, -5120, 9216, -9216, 14336, -14336],
];

#[derive(Clone, Copy, Default)]
struct Lms {
    history: [i32; QOA_LMS_LEN],
    weights: [i32; QOA_LMS_LEN],
}

impl Lms {
    fn predict(&self) -> i32 {
        let mut prediction = 0i64;
        for index in 0..QOA_LMS_LEN {
            prediction += i64::from(self.weights[index]) * i64::from(self.history[index]);
        }
        (prediction >> 13) as i32
    }

    fn update(&mut self, sample: i32, residual: i32) {
        let delta = residual >> 4;
        for index in 0..QOA_LMS_LEN {
            self.weights[index] += if self.history[index] < 0 {
                -delta
            } else {
                delta
            };
        }
        for index in 0..QOA_LMS_LEN - 1 {
            self.history[index] = self.history[index + 1];
        }
        self.history[QOA_LMS_LEN - 1] = sample;
    }
}

fn qoa_div(value: i32, scalefactor: usize) -> i32 {
    let reciprocal = i64::from(RECIPROCAL_TAB[scalefactor]);
    let value64 = i64::from(value);
    let mut n = ((value64 * reciprocal + (1 << 15)) >> 16) as i32;
    n += i32::from(value > 0) - i32::from(value < 0);
    n -= i32::from(n > 0) - i32::from(n < 0);
    n
}

fn clamp_s16(value: i32) -> i32 {
    value.clamp(-32768, 32767)
}

fn read_u64_be(bytes: &[u8], position: &mut usize) -> Option<u64> {
    let slice = bytes.get(*position..*position + 8)?;
    *position += 8;
    Some(u64::from_be_bytes(slice.try_into().ok()?))
}

fn write_u64_be(value: u64, output: &mut Vec<u8>) {
    output.extend_from_slice(&value.to_be_bytes());
}

fn qoa_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Qoa(message.into())
}

pub(crate) fn decode(input: &[u8]) -> Result<(Vec<i16>, usize, u32), ConvertError> {
    if input.len() < 16 {
        return Err(qoa_error("the QOA file is too short"));
    }
    let file_header = u64::from_be_bytes(input[0..8].try_into().expect("eight bytes"));
    if (file_header >> 32) as u32 != QOA_MAGIC {
        return Err(qoa_error("invalid QOA magic"));
    }
    let total_samples = (file_header & 0xffff_ffff) as usize;
    if total_samples == 0 {
        return Err(qoa_error("the QOA file declares no samples"));
    }
    let frame_header = u64::from_be_bytes(input[8..16].try_into().expect("eight bytes"));
    let channels = ((frame_header >> 56) & 0xff) as usize;
    let samplerate = ((frame_header >> 32) & 0xff_ffff) as u32;
    if channels == 0 || channels > QOA_MAX_CHANNELS || samplerate == 0 {
        return Err(qoa_error("invalid QOA channel count or sample rate"));
    }
    let mut samples = Vec::with_capacity(total_samples * channels);
    let mut lms = vec![Lms::default(); channels];
    let mut position = 8usize;
    let mut decoded_frames = 0usize;
    while decoded_frames < total_samples {
        let Some(header) = read_u64_be(input, &mut position) else {
            return Err(qoa_error("the QOA frame header is truncated"));
        };
        let frame_start_offset = position - 8;
        let frame_channels = ((header >> 56) & 0xff) as usize;
        let frame_rate = ((header >> 32) & 0xff_ffff) as u32;
        let frame_samples = ((header >> 16) & 0xffff) as usize;
        let frame_size = (header & 0xffff) as usize;
        let header_size = 8 + QOA_LMS_LEN * 4 * frame_channels;
        if frame_channels != channels
            || frame_rate != samplerate
            || frame_size < header_size
            || frame_start_offset + frame_size > input.len()
            || frame_samples == 0
            || frame_samples > QOA_FRAME_LEN
        {
            return Err(qoa_error("invalid QOA frame header"));
        }
        for state in lms.iter_mut().take(channels) {
            let history = read_u64_be(input, &mut position)
                .ok_or_else(|| qoa_error("the QOA LMS state is truncated"))?;
            let weights = read_u64_be(input, &mut position)
                .ok_or_else(|| qoa_error("the QOA LMS state is truncated"))?;
            for index in 0..QOA_LMS_LEN {
                state.history[index] =
                    ((history >> (48 - index * 16)) & 0xffff) as u16 as i16 as i32;
                state.weights[index] =
                    ((weights >> (48 - index * 16)) & 0xffff) as u16 as i16 as i32;
            }
        }
        let frame_start = samples.len();
        samples.resize(frame_start + frame_samples * channels, 0);
        let mut sample_index = 0usize;
        while sample_index < frame_samples {
            for channel in 0..channels {
                let mut slice = read_u64_be(input, &mut position)
                    .ok_or_else(|| qoa_error("the QOA slice is truncated"))?;
                let scalefactor = ((slice >> 60) & 0xf) as usize;
                slice <<= 4;
                let slice_end = (sample_index + QOA_SLICE_LEN).min(frame_samples);
                for index in sample_index..slice_end {
                    let predicted = lms[channel].predict();
                    let quantized = ((slice >> 61) & 0x7) as usize;
                    let dequantized = DEQUANT_TAB[scalefactor][quantized];
                    let reconstructed = clamp_s16(predicted + dequantized);
                    samples[frame_start + index * channels + channel] = reconstructed as i16;
                    slice <<= 3;
                    lms[channel].update(reconstructed, dequantized);
                }
            }
            sample_index += QOA_SLICE_LEN;
        }
        decoded_frames += frame_samples;
        position = frame_start_offset + frame_size;
    }
    samples.truncate(total_samples * channels);
    Ok((samples, channels, samplerate))
}

pub(crate) fn encode(
    samples: &[i16],
    channels: usize,
    samplerate: u32,
) -> Result<Vec<u8>, ConvertError> {
    if channels == 0 || channels > QOA_MAX_CHANNELS || samplerate == 0 || samplerate > 0xff_ffff {
        return Err(qoa_error("invalid QOA channel count or sample rate"));
    }
    let total_samples = samples.len() / channels;
    if total_samples == 0 {
        return Err(qoa_error("the QOA input has no samples"));
    }
    let mut output = Vec::new();
    write_u64_be(
        (u64::from(QOA_MAGIC) << 32) | total_samples as u64,
        &mut output,
    );
    let mut lms = vec![Lms::default(); channels];
    for state in lms.iter_mut().take(channels) {
        state.weights = [0, 0, -(1 << 13), 1 << 14];
        state.history = [0; QOA_LMS_LEN];
    }
    let mut prev_scalefactor = vec![0usize; channels];
    let mut sample_index = 0usize;
    while sample_index < total_samples {
        let frame_len = (total_samples - sample_index).min(QOA_FRAME_LEN);
        let slices = frame_len.div_ceil(QOA_SLICE_LEN);
        let frame_size = 8 + QOA_LMS_LEN * 4 * channels + 8 * slices * channels;
        write_u64_be(
            ((channels as u64) << 56)
                | (u64::from(samplerate) << 32)
                | ((frame_len as u64) << 16)
                | frame_size as u64,
            &mut output,
        );
        for state in lms.iter().take(channels) {
            let mut history = 0u64;
            let mut weights = 0u64;
            for index in 0..QOA_LMS_LEN {
                history = (history << 16) | (state.history[index] as u16 as u64);
                weights = (weights << 16) | (state.weights[index] as u16 as u64);
            }
            write_u64_be(history, &mut output);
            write_u64_be(weights, &mut output);
        }
        let mut slice_start = 0usize;
        while slice_start < frame_len {
            let slice_len = (frame_len - slice_start).min(QOA_SLICE_LEN);
            for channel in 0..channels {
                let mut best_rank = u64::MAX;
                let mut best_slice = 0u64;
                let mut best_lms = lms[channel];
                let mut best_scalefactor = 0usize;
                for sfi in 0..16 {
                    let scalefactor = (sfi + prev_scalefactor[channel]) & 15;
                    let mut candidate = lms[channel];
                    let mut slice = scalefactor as u64;
                    let mut current_rank = 0u64;
                    for offset in 0..slice_len {
                        let sample = i32::from(
                            samples[(sample_index + slice_start + offset) * channels + channel],
                        );
                        let predicted = candidate.predict();
                        let residual = sample - predicted;
                        let scaled = qoa_div(residual, scalefactor);
                        let clamped = scaled.clamp(-8, 8);
                        let quantized = QUANT_TAB[(clamped + 8) as usize];
                        let dequantized = DEQUANT_TAB[scalefactor][quantized as usize];
                        let reconstructed = clamp_s16(predicted + dequantized);
                        let weight_square_sum: i64 = candidate
                            .weights
                            .iter()
                            .map(|weight| i64::from(*weight) * i64::from(*weight))
                            .sum();
                        let weights_penalty = ((weight_square_sum >> 18) - 0x8ff).max(0);
                        let error = i64::from(sample - reconstructed);
                        let error_sq = (error * error) as u64;
                        current_rank = current_rank.saturating_add(error_sq).saturating_add(
                            (weights_penalty as i64 * weights_penalty as i64) as u64,
                        );
                        if current_rank > best_rank {
                            break;
                        }
                        candidate.update(reconstructed, dequantized);
                        slice = (slice << 3) | quantized as u64;
                    }
                    if current_rank < best_rank {
                        best_rank = current_rank;
                        best_slice = slice;
                        best_lms = candidate;
                        best_scalefactor = scalefactor;
                    }
                }
                prev_scalefactor[channel] = best_scalefactor;
                lms[channel] = best_lms;
                best_slice <<= (QOA_SLICE_LEN - slice_len) * 3;
                write_u64_be(best_slice, &mut output);
            }
            slice_start += QOA_SLICE_LEN;
        }
        sample_index += frame_len;
    }
    Ok(output)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "qoa" && target == OutputFormat::Wav {
        let (samples, channels, sample_rate) = decode(input)?;
        let audio = DecodedAudio {
            samples: samples
                .into_iter()
                .map(|sample| f32::from(sample) / 32768.0)
                .collect(),
            channels,
            sample_rate,
            source_bits: Some(16),
        };
        let bytes = encode_wav(&audio, AudioBitDepth::Bit16)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "wav" && target == OutputFormat::Qoa {
        let audio = decode_audio(input, "wav", None)?;
        let mut samples = Vec::with_capacity(audio.samples.len());
        for sample in &audio.samples {
            let clamped = sample.clamp(-1.0, 1.0);
            let value = if clamped < 0.0 {
                clamped * 32768.0
            } else {
                clamped * 32767.0
            };
            samples.push(value.round() as i16);
        }
        let bytes = encode(&samples, audio.channels, audio.sample_rate)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "qoa" && target == OutputFormat::Qoa {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: input.to_vec(),
        }]));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qoa_round_trips_a_sine_wave() {
        let mut samples = Vec::new();
        for index in 0..1000 {
            let value = (index as f32 * 0.1).sin() * 12000.0;
            samples.push(value as i16);
        }
        let encoded = encode(&samples, 1, 44100).unwrap();
        assert!(encoded.starts_with(b"qoaf"));
        let (decoded, channels, rate) = decode(&encoded).unwrap();
        assert_eq!(channels, 1);
        assert_eq!(rate, 44100);
        assert_eq!(decoded.len(), samples.len());
        let max_error = samples
            .iter()
            .zip(&decoded)
            .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
            .max()
            .unwrap();
        assert!(max_error < 2000, "max error {max_error}");
    }

    #[test]
    fn converts_wav_to_qoa_and_back() {
        let audio = DecodedAudio {
            samples: (0..500)
                .map(|index| (index as f32 * 0.05).sin() * 0.5)
                .collect(),
            channels: 1,
            sample_rate: 8000,
            source_bits: Some(16),
        };
        let wav = encode_wav(&audio, AudioBitDepth::Bit16).unwrap();
        let qoa = try_convert(
            "tone.wav",
            &wav,
            "wav",
            OutputFormat::Qoa,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert!(qoa[0].bytes.starts_with(b"qoaf"));
        let back = try_convert(
            "tone.qoa",
            &qoa[0].bytes,
            "qoa",
            OutputFormat::Wav,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert!(back[0].bytes.starts_with(b"RIFF"));
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! JPEG XL decoding (still and animated) and still encoding.
//!
//! Decoding uses `jxl-oxide`, a pure-Rust decoder (MIT OR Apache-2.0) that
//! renders every animation keyframe with its duration and loop count. Encoding
//! uses `jxlite`, a zero-dependency pure-Rust lossless modular encoder (MIT OR
//! Apache-2.0). Animated JXL output is not supported: no permissively licensed
//! pure-Rust encoder writes JXL animations, and ffmpeg's libjxl encoder is
//! still-only.

use crate::error::ConvertError;
use crate::image_metadata::ImageMetadata;
use crate::images::anim::{Animation, AnimationFrame};
use crate::options::ConversionOptions;
use jxl_oxide::JxlImage;
use std::io::Cursor;

/// Decodes every keyframe of a JPEG XL image, still or animated. Returns
/// `None` only when the image has no frames at all.
pub(crate) fn decode_animation(input: &[u8]) -> Result<Option<Animation>, ConvertError> {
    let image = JxlImage::builder()
        .read(Cursor::new(input))
        .map_err(jxl_error)?;
    let width = image.width();
    let height = image.height();
    let (tps_numerator, tps_denominator, num_loops) = match &image.image_header().metadata.animation
    {
        Some(animation) => (
            animation.tps_numerator.max(1),
            animation.tps_denominator.max(1),
            animation.num_loops,
        ),
        None => (1, 1, 1),
    };
    let loop_count = if num_loops == 0 {
        0
    } else {
        u16::try_from(num_loops).unwrap_or(u16::MAX)
    };
    let keyframes = image.num_loaded_keyframes();
    if keyframes == 0 {
        return Ok(None);
    }
    let mut frames = Vec::with_capacity(keyframes);
    for index in 0..keyframes {
        let render = image.render_frame(index).map_err(jxl_error)?;
        let mut stream = render.stream();
        let channels = stream.channels() as usize;
        let pixels = width as usize * height as usize;
        let mut buffer = vec![0u8; pixels * channels];
        stream.write_to_buffer(&mut buffer);
        let rgba = match channels {
            1 => buffer.iter().flat_map(|&g| [g, g, g, 255]).collect(),
            2 => buffer
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|&[g, a]| [g, g, g, a])
                .collect(),
            3 => buffer
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|&[r, g, b]| [r, g, b, 255])
                .collect(),
            4 => buffer,
            _ => {
                return Err(ConvertError::Jxl(format!(
                    "unsupported channel count {channels}"
                )));
            }
        };
        let frame = image::RgbaImage::from_raw(width, height, rgba).ok_or_else(|| {
            ConvertError::Jxl("the decoded frame does not match its dimensions".to_owned())
        })?;
        frames.push(AnimationFrame {
            image: frame,
            delay: jxl_delay(render.duration(), tps_numerator, tps_denominator),
        });
    }
    Ok(Some(Animation {
        width,
        height,
        frames,
        loop_count,
    }))
}

/// Decodes the first frame of a JPEG XL image as a still image.
pub(crate) fn decode_still(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let animation = decode_animation(input)?
        .ok_or_else(|| ConvertError::Jxl("the image has no frames".to_owned()))?;
    let frame = animation
        .frames
        .into_iter()
        .next()
        .ok_or_else(|| ConvertError::Jxl("the image has no frames".to_owned()))?;
    Ok(image::DynamicImage::ImageRgba8(frame.image))
}

/// Encodes a still image as a lossless JPEG XL codestream. Animated JXL output
/// is not supported by the encoder, so an animated source writes its first
/// frame.
pub(crate) fn encode_still(
    image: &image::DynamicImage,
    _metadata: &ImageMetadata,
    _options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let opaque = rgba.pixels().all(|pixel| pixel[3] == 255);
    let encoded = if opaque {
        let rgb: Vec<u8> = rgba
            .pixels()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        jxlite::encode_rgb8(&rgb, width, height, jxlite::Quality::Lossless)
    } else {
        jxlite::encode_rgba8(rgba.as_raw(), width, height, jxlite::Quality::Lossless)
    };
    encoded.map_err(|error| ConvertError::JxlEncode(error.to_string()))
}

fn jxl_error(error: Box<dyn std::error::Error + Send + Sync + 'static>) -> ConvertError {
    ConvertError::Jxl(error.to_string())
}

/// Converts a JXL frame duration in ticks to an `image::Delay`.
fn jxl_delay(ticks: u32, tps_numerator: u32, tps_denominator: u32) -> image::Delay {
    let numerator = u64::from(ticks) * u64::from(tps_denominator) * 1000;
    let denominator = u64::from(tps_numerator);
    if numerator == 0 || denominator == 0 {
        return image::Delay::from_numer_denom_ms(0, 1);
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{convert_bytes, convert_bytes_with_options};
    use crate::format::OutputFormat;
    use crate::test_support::{fixture_path, png_fixture};
    use image::AnimationDecoder;
    use std::path::PathBuf;

    #[test]
    fn durations_become_millisecond_delays() {
        // 10 ticks at 100 ticks per second is 100 ms.
        assert_eq!(
            jxl_delay(10, 100, 1),
            image::Delay::from_numer_denom_ms(100, 1)
        );
        // 3 ticks at 1000 ticks per second is 3 ms.
        assert_eq!(
            jxl_delay(3, 1000, 1),
            image::Delay::from_numer_denom_ms(3, 1)
        );
        // 3 ticks at 1000/1001 ticks per second is 3.003 s.
        assert_eq!(
            jxl_delay(3, 1000, 1001),
            image::Delay::from_numer_denom_ms(3003, 1)
        );
        assert_eq!(
            jxl_delay(0, 100, 1),
            image::Delay::from_numer_denom_ms(0, 1)
        );
    }

    #[test]
    fn decodes_a_still_jxl_fixture() {
        let input = std::fs::read(fixture_path("sample-jxl.jxl")).unwrap();
        let converted = convert_bytes("sample-jxl.jxl", &input, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes)
            .unwrap()
            .to_rgba8();
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
        for (x, y, expected) in [
            (16, 16, [255, 0, 0, 255]),
            (48, 16, [0, 128, 0, 255]),
            (16, 48, [0, 0, 255, 255]),
            (48, 48, [255, 255, 255, 255]),
        ] {
            let pixel = decoded.get_pixel(x, y).0;
            for channel in 0..3 {
                assert!(
                    pixel[channel].abs_diff(expected[channel]) <= 2,
                    "pixel ({x},{y}) is {pixel:?}, expected {expected:?}"
                );
            }
        }
    }

    #[test]
    fn decodes_an_animated_jxl_fixture() {
        let input = std::fs::read(fixture_path("sample-animated.jxl")).unwrap();
        let animation = decode_animation(&input).unwrap().unwrap();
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
    fn animated_jxl_converts_to_gif_webp_and_apng() {
        let input = std::fs::read(fixture_path("sample-animated.jxl")).unwrap();

        let gif = convert_bytes("animated.jxl", &input, OutputFormat::Gif).unwrap();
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
            "animated.jxl",
            &input,
            OutputFormat::Webp,
            ConversionOptions {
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

        let apng = convert_bytes("animated.jxl", &input, OutputFormat::Apng).unwrap();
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
    fn still_png_converts_to_jxl_and_back_losslessly() {
        let input = png_fixture();
        let jxl = convert_bytes("sample.png", &input, OutputFormat::Jxl).unwrap();
        assert_eq!(jxl[0].name, PathBuf::from("sample.jxl"));
        assert!(crate::shared::is_jxl_input(&jxl[0].bytes));
        let png = convert_bytes("sample.jxl", &jxl[0].bytes, OutputFormat::Png).unwrap();
        let original = image::load_from_memory(&input).unwrap().to_rgba8();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), original.dimensions());
        assert_eq!(decoded.as_raw(), original.as_raw());
    }

    #[test]
    fn animated_jxl_to_jxl_keeps_the_source_bytes() {
        let input = std::fs::read(fixture_path("sample-animated.jxl")).unwrap();
        let converted = convert_bytes("animated.jxl", &input, OutputFormat::Jxl).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animated.jxl"));
        assert_eq!(converted[0].bytes, input);
    }

    #[test]
    fn animated_gif_to_jxl_writes_a_still_first_frame() {
        use image::codecs::gif::GifEncoder;

        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        encoder
            .encode_frames([
                image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba([255, 0, 0, 255]),
                )),
                image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba([0, 0, 255, 255]),
                )),
            ])
            .unwrap();
        drop(encoder);

        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Jxl).unwrap();
        let animation = decode_animation(&converted[0].bytes).unwrap().unwrap();
        assert_eq!(animation.frames.len(), 1);
        assert_eq!(
            animation.frames[0].image.get_pixel(0, 0).0,
            [255, 0, 0, 255]
        );
    }
}

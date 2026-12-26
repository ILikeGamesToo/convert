// SPDX-License-Identifier: GPL-2.0-or-later

//! Animated PNG (APNG) decoding and encoding.
//!
//! `image`'s PNG decoder already composites APNG frames, and the `png` crate
//! (already in the tree through `image`) writes the `acTL`/`fcTL`/`fdAT`
//! chunks. Both are pure Rust, so APNG needs no external tool.

use crate::error::ConvertError;
use crate::images::anim::{Animation, AnimationFrame};
use image::{AnimationDecoder, ImageDecoder};
use std::io::Cursor;

/// Decodes every frame of an APNG. Returns `None` when the PNG has no `acTL`
/// chunk, leaving a still PNG to the still-image path.
pub(crate) fn decode(input: &[u8]) -> Result<Option<Animation>, ConvertError> {
    let mut decoder = image::codecs::png::PngDecoder::new(Cursor::new(input))?;
    decoder.set_limits(crate::images::animation_limits())?;
    if !decoder.is_apng()? {
        return Ok(None);
    }
    let (width, height) = decoder.dimensions();
    let apng = decoder.apng()?;
    let loop_count = crate::images::loop_count_u16(apng.loop_count());
    let mut frames = Vec::new();
    for frame in apng.into_frames() {
        let frame = frame?;
        let delay = frame.delay();
        frames.push(AnimationFrame {
            image: frame.into_buffer(),
            delay,
        });
    }
    if frames.is_empty() {
        return Ok(None);
    }
    Ok(Some(Animation {
        width,
        height,
        frames,
        loop_count,
    }))
}

/// Encodes an animation as an APNG. A single-frame animation is written as a
/// still PNG with no `acTL` chunk, so a still input stays still.
pub(crate) fn encode(animation: &Animation) -> Result<Vec<u8>, ConvertError> {
    let width = animation.width;
    let height = animation.height;
    if width == 0 || height == 0 || animation.frames.is_empty() {
        return Err(ConvertError::Image(image::ImageError::Encoding(
            image::error::EncodingError::new(
                image::ImageFormat::Png.into(),
                "the animation has no frames",
            ),
        )));
    }
    let animated = animation.frames.len() > 1;
    let mut output = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut output, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        if animated {
            encoder
                .set_animated(
                    animation.frames.len() as u32,
                    u32::from(animation.loop_count),
                )
                .map_err(png_error)?;
            encoder.set_sep_def_img(false).map_err(png_error)?;
        }
        let mut writer = encoder.write_header().map_err(png_error)?;
        for frame in &animation.frames {
            if animated {
                let (numerator, denominator) = apng_delay(frame.delay);
                writer
                    .set_frame_delay(numerator, denominator)
                    .map_err(png_error)?;
                writer
                    .set_dispose_op(png::DisposeOp::None)
                    .map_err(png_error)?;
                writer
                    .set_blend_op(png::BlendOp::Source)
                    .map_err(png_error)?;
            }
            writer
                .write_image_data(frame.image.as_raw())
                .map_err(png_error)?;
        }
        writer.finish().map_err(png_error)?;
    }
    Ok(output)
}

fn png_error(error: png::EncodingError) -> ConvertError {
    ConvertError::Image(image::ImageError::Encoding(
        image::error::EncodingError::new(image::ImageFormat::Png.into(), error.to_string()),
    ))
}

/// Converts a frame delay to APNG's rational seconds, reduced to fit the
/// 16-bit `delay_num`/`delay_den` fields.
fn apng_delay(delay: image::Delay) -> (u16, u16) {
    let (numerator, denominator) = delay.numer_denom_ms();
    if numerator == 0 || denominator == 0 {
        return (0, 1000);
    }
    let denominator = denominator.saturating_mul(1000);
    let divisor = gcd(numerator, denominator);
    let (mut num, mut den) = (numerator / divisor, denominator / divisor);
    while num > u32::from(u16::MAX) || den > u32::from(u16::MAX) {
        num = num.div_ceil(2);
        den = den.div_ceil(2);
    }
    (num as u16, den as u16)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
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

    #[test]
    fn delays_become_reduced_rational_seconds() {
        for (milliseconds, expected) in [
            (0, (0, 1000)),
            (30, (3, 100)),
            (100, (1, 10)),
            (1000, (1, 1)),
            (25, (1, 40)),
        ] {
            assert_eq!(
                apng_delay(image::Delay::from_numer_denom_ms(milliseconds, 1)),
                expected,
                "{milliseconds} ms"
            );
        }
    }
}

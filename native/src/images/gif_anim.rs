// SPDX-License-Identifier: GPL-2.0-or-later

//! Animated GIF output for animated GIF, WebP, APNG, JPEG XL and AVIF input.
//!
//! The still-image path writes one frame, so an animated source converted to
//! GIF kept only its first frame. This module re-encodes every frame of a
//! decoded animation with `image`'s GIF encoder, preserving the per-frame
//! delays and the loop count.
//!
//! GIF is palette-based: 256 colours per frame, 1-bit transparency and delays
//! in centiseconds. There is no lossy/lossless or quality setting for GIF
//! output on the website either (ImageMagick's GIF writer exposes none), so
//! the WebP quality and lossless controls do not apply here; the encoder uses
//! its best-quality quantizer.

use crate::error::ConvertError;
use crate::images::anim::Animation;

/// Encodes a decoded animation as an animated GIF. A single frame keeps its
/// delay and gets no loop extension.
pub(crate) fn encode_animation(animation: &Animation) -> Result<Vec<u8>, ConvertError> {
    if animation.width == 0 || animation.height == 0 || animation.frames.is_empty() {
        return Err(ConvertError::Image(image::ImageError::Encoding(
            image::error::EncodingError::new(
                image::ImageFormat::Gif.into(),
                "the animation has no frames",
            ),
        )));
    }
    let mut output = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut output);
        if animation.frames.len() > 1 {
            encoder.set_repeat(if animation.loop_count == 0 {
                image::codecs::gif::Repeat::Infinite
            } else {
                image::codecs::gif::Repeat::Finite(animation.loop_count)
            })?;
        }
        for frame in &animation.frames {
            let delay = gif_delay(frame.delay);
            encoder.encode_frame(image::Frame::from_parts(frame.image.clone(), 0, 0, delay))?;
        }
    }
    Ok(output)
}

/// GIF stores delays in centiseconds, so round the source delay to the nearest
/// 10 ms before handing it to the encoder.
fn gif_delay(delay: image::Delay) -> image::Delay {
    let (numerator, denominator) = delay.numer_denom_ms();
    if denominator == 0 {
        return image::Delay::from_numer_denom_ms(0, 1);
    }
    let milliseconds = (u64::from(numerator) + u64::from(denominator) / 2) / u64::from(denominator);
    let centiseconds = ((milliseconds + 5) / 10).min(u64::from(u16::MAX));
    image::Delay::from_numer_denom_ms((centiseconds * 10) as u32, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_delays_round_to_centiseconds() {
        for (input, expected) in [(0, 0), (10, 10), (24, 20), (25, 30), (30, 30), (35, 40)] {
            assert_eq!(
                gif_delay(image::Delay::from_numer_denom_ms(input, 1)),
                image::Delay::from_numer_denom_ms(expected, 1),
                "{input} ms"
            );
        }
    }
}

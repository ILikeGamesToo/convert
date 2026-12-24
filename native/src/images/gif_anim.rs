// SPDX-License-Identifier: GPL-2.0-or-later

//! Animated GIF output for animated GIF and WebP input.
//!
//! The still-image path writes one frame, so an animated GIF or WebP converted
//! to GIF kept only its first frame. This module decodes every frame and
//! re-encodes the animation with `image`'s GIF encoder, preserving the
//! per-frame delays and the loop count.
//!
//! GIF is palette-based: 256 colours per frame, 1-bit transparency and delays
//! in centiseconds. There is no lossy/lossless or quality setting for GIF
//! output on the website either (ImageMagick's GIF writer exposes none), so
//! the WebP quality and lossless controls do not apply here; the encoder uses
//! its best-quality quantizer.

use crate::error::ConvertError;
use crate::images::{animation_limits, loop_count_u16};
use image::{AnimationDecoder, ImageDecoder};
use std::io::Cursor;

/// Encodes an animated GIF as an animated GIF. Returns `None` when the input
/// holds a single frame, leaving it to the still-image path.
pub(crate) fn encode_from_gif(input: &[u8]) -> Result<Option<Vec<u8>>, ConvertError> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(input))?;
    decoder.set_limits(animation_limits())?;
    let (width, height) = decoder.dimensions();
    let loop_count = loop_count_u16(decoder.loop_count());
    encode_frames(width, height, loop_count, decoder.into_frames())
}

/// Encodes an animated WebP as an animated GIF. Returns `None` when the input
/// holds a single frame, leaving it to the still-image path.
pub(crate) fn encode_from_webp(input: &[u8]) -> Result<Option<Vec<u8>>, ConvertError> {
    let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(input))?;
    decoder.set_limits(animation_limits())?;
    let (width, height) = decoder.dimensions();
    let loop_count = loop_count_u16(decoder.loop_count());
    encode_frames(width, height, loop_count, decoder.into_frames())
}

fn encode_frames<I>(
    width: u32,
    height: u32,
    loop_count: u16,
    mut frames: I,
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
    let second = frames.next();

    let mut output = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut output);
        if second.is_some() {
            encoder.set_repeat(if loop_count == 0 {
                image::codecs::gif::Repeat::Infinite
            } else {
                image::codecs::gif::Repeat::Finite(loop_count)
            })?;
        }
        for frame in [Ok(first)].into_iter().chain(second).chain(frames) {
            let frame = frame?;
            let delay = gif_delay(frame.delay());
            encoder.encode_frame(image::Frame::from_parts(frame.into_buffer(), 0, 0, delay))?;
        }
    }
    Ok(Some(output))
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

// SPDX-License-Identifier: GPL-2.0-or-later

//! Shared animation model for the animated image formats.
//!
//! GIF, WebP, APNG, JPEG XL and AVIF all carry a sequence of composited frames
//! with per-frame delays and a loop count. Decoding them into one `Animation`
//! lets every animated target keep the frames, timing and loop count instead of
//! collapsing to the first frame.

use crate::error::ConvertError;
use image::{AnimationDecoder, ImageDecoder};
use std::io::Cursor;

/// A decoded animation: every composited frame, its delay and the loop count.
pub(crate) struct Animation {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) frames: Vec<AnimationFrame>,
    /// `0` means loop forever, matching GIF, WebP and APNG.
    pub(crate) loop_count: u16,
}

pub(crate) struct AnimationFrame {
    pub(crate) image: image::RgbaImage,
    pub(crate) delay: image::Delay,
}

impl Animation {
    pub(crate) fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }
}

fn collect_frames<I>(
    width: u32,
    height: u32,
    loop_count: u16,
    frames: I,
) -> Result<Animation, ConvertError>
where
    I: Iterator<Item = image::ImageResult<image::Frame>>,
{
    let mut collected = Vec::new();
    for frame in frames {
        let frame = frame?;
        let delay = frame.delay();
        collected.push(AnimationFrame {
            image: frame.into_buffer(),
            delay,
        });
    }
    Ok(Animation {
        width,
        height,
        frames: collected,
        loop_count,
    })
}

pub(crate) fn decode_gif(input: &[u8]) -> Result<Animation, ConvertError> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(input))?;
    decoder.set_limits(crate::images::animation_limits())?;
    let (width, height) = decoder.dimensions();
    let loop_count = crate::images::loop_count_u16(decoder.loop_count());
    collect_frames(width, height, loop_count, decoder.into_frames())
}

pub(crate) fn decode_webp(input: &[u8]) -> Result<Animation, ConvertError> {
    let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(input))?;
    decoder.set_limits(crate::images::animation_limits())?;
    let (width, height) = decoder.dimensions();
    let loop_count = crate::images::loop_count_u16(decoder.loop_count());
    collect_frames(width, height, loop_count, decoder.into_frames())
}

/// Decodes an animation from any format the app can read frame by frame.
/// Returns `None` for a still image or a format without an animation decoder,
/// leaving it to the still-image path.
pub(crate) fn decode(input: &[u8]) -> Result<Option<Animation>, ConvertError> {
    if crate::images::is_gif_bytes(input) {
        return Ok(Some(decode_gif(input)?));
    }
    if crate::images::is_webp_bytes(input) {
        return Ok(Some(decode_webp(input)?));
    }
    if crate::shared::is_apng_input(input) {
        return crate::images::apng::decode(input);
    }
    if crate::shared::is_jxl_input(input) {
        return crate::images::jxl::decode_animation(input);
    }
    if crate::shared::is_avif_input(input) {
        return crate::images::avif::decode_animation(input);
    }
    Ok(None)
}

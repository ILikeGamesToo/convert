// SPDX-License-Identifier: GPL-2.0-or-later

//! ImageMagick MPC output: a text header plus a companion `.cache` pixel file.
//!
//! The header and cache follow ImageMagick 6's Q16 DirectClass layout: an
//! 8-byte little-endian pixel in blue, green, red, opacity order, where opacity
//! is the inverse of alpha. The header's `magick-signature` is the Q16
//! signature ImageMagick 6 expects.

use super::{check_dimensions, encode_error};
use crate::error::ConvertError;
use image::DynamicImage;
use std::fmt::Write as _;

pub(super) fn encode(image: &DynamicImage) -> Result<(Vec<u8>, Vec<u8>), ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    check_dimensions("mpc", width, height)?;
    let matte = if image.color().has_alpha() {
        "True"
    } else {
        "False"
    };
    let mut header = String::new();
    let _ = writeln!(header, "id=MagickPixelCache");
    let _ = writeln!(header, "magick-signature=1951341353");
    let _ = writeln!(header, "class=DirectClass  colors=0  matte={matte}");
    let _ = writeln!(header, "columns={width}  rows={height} depth=16");
    let _ = writeln!(header, "colorspace=sRGB");
    let _ = writeln!(header, "compression=None  quality=0");
    let _ = writeln!(header, "page={width}x{height}+0+0");
    let _ = writeln!(header, "rendering-intent=Perceptual");
    let _ = writeln!(header, "gamma=0.45455");
    let _ = writeln!(
        header,
        "red-primary=0.64,0.33  green-primary=0.3,0.6  blue-primary=0.15,0.06"
    );
    let _ = writeln!(header, "white-point=0.3127,0.329");
    header.push_str("\x0c\n:\x1a");

    let mut cache = Vec::with_capacity(width as usize * height as usize * 8);
    for pixel in rgba.pixels() {
        let [red, green, blue, alpha] = pixel.0;
        let scale = |value: u8| u16::from(value) * 257;
        let opacity = 65535_u16 - scale(alpha);
        cache.extend_from_slice(&scale(blue).to_le_bytes());
        cache.extend_from_slice(&scale(green).to_le_bytes());
        cache.extend_from_slice(&scale(red).to_le_bytes());
        cache.extend_from_slice(&opacity.to_le_bytes());
    }
    if cache.len() != width as usize * height as usize * 8 {
        return Err(encode_error("mpc", "the pixel cache has the wrong size"));
    }
    Ok((header.into_bytes(), cache))
}

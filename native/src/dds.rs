// SPDX-License-Identifier: GPL-2.0-or-later

//! DDS decoding for the uncompressed layouts this app writes.
//!
//! The `image` crate's DDS decoder handles DXT1/3/5 only. The DDS writer here
//! writes uncompressed BGRA8, so this module reads that back and delegates
//! compressed DDS to `image`.

use crate::error::ConvertError;

fn corrupt(message: impl Into<String>) -> ConvertError {
    ConvertError::Image(image::ImageError::Decoding(
        image::error::DecodingError::new(
            image::error::ImageFormatHint::Exact(image::ImageFormat::Dds),
            message.into(),
        ),
    ))
}

fn read_u32(input: &[u8], offset: usize) -> Option<u32> {
    input
        .get(offset..offset + 4)
        .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 255;
    }
    let shift = mask.trailing_zeros();
    let bits = (mask >> shift).count_ones();
    let raw = (value & mask) >> shift;
    if bits >= 8 {
        (raw >> (bits - 8)) as u8
    } else {
        ((raw * 255) / ((1_u32 << bits) - 1)) as u8
    }
}

pub(crate) fn decode(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    if input.len() < 128 || &input[0..4] != b"DDS " {
        return Err(corrupt("not a DDS file"));
    }
    let height = read_u32(input, 12).ok_or_else(|| corrupt("missing DDS height"))? as usize;
    let width = read_u32(input, 16).ok_or_else(|| corrupt("missing DDS width"))? as usize;
    let pixel_flags = read_u32(input, 80).ok_or_else(|| corrupt("missing DDS pixel flags"))?;
    let fourcc = &input[84..88];
    if pixel_flags & 0x4 != 0 || fourcc != b"\0\0\0\0" {
        return image::load_from_memory_with_format(input, image::ImageFormat::Dds)
            .map_err(ConvertError::Image);
    }
    let bit_count = read_u32(input, 88).ok_or_else(|| corrupt("missing DDS bit count"))?;
    let red_mask = read_u32(input, 92).ok_or_else(|| corrupt("missing DDS red mask"))?;
    let green_mask = read_u32(input, 96).ok_or_else(|| corrupt("missing DDS green mask"))?;
    let blue_mask = read_u32(input, 100).ok_or_else(|| corrupt("missing DDS blue mask"))?;
    let alpha_mask = read_u32(input, 104).ok_or_else(|| corrupt("missing DDS alpha mask"))?;
    if width == 0 || height == 0 {
        return Err(corrupt("the DDS has zero width or height"));
    }
    let bytes_per_pixel = (bit_count / 8) as usize;
    if !matches!(bytes_per_pixel, 3 | 4) {
        return Err(corrupt(format!(
            "uncompressed DDS with {bit_count} bits per pixel is not supported"
        )));
    }
    let expected = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(bytes_per_pixel))
        .ok_or_else(|| corrupt("the DDS dimensions overflow"))?;
    let data = input
        .get(128..128 + expected)
        .ok_or_else(|| corrupt("the DDS pixel data is truncated"))?;
    let mut rgba = Vec::with_capacity(width * height * 4);
    for pixel in data.chunks_exact(bytes_per_pixel) {
        let value = match bytes_per_pixel {
            4 => u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]),
            3 => u32::from_le_bytes([pixel[0], pixel[1], pixel[2], 0]),
            _ => unreachable!("checked above"),
        };
        rgba.push(channel(value, red_mask));
        rgba.push(channel(value, green_mask));
        rgba.push(channel(value, blue_mask));
        rgba.push(if alpha_mask == 0 {
            255
        } else {
            channel(value, alpha_mask)
        });
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or_else(|| corrupt("the decoded DDS pixel buffer has the wrong size"))?;
    Ok(image::DynamicImage::ImageRgba8(image))
}

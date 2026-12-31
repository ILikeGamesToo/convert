// SPDX-License-Identifier: GPL-2.0-or-later

//! BRUH images: an 8-byte little-endian width/height header followed by one
//! six-digit hex RGB string per pixel, one row per line.

use super::{check_dimensions, decode_error, rgba_image};
use crate::error::ConvertError;
use image::DynamicImage;

pub(super) fn decode(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 8 {
        return Err(decode_error(
            "bruh",
            "Invalid BRUH file: missing 8-byte dimension header.",
        ));
    }
    let width = u32::from_le_bytes(input[0..4].try_into().expect("four bytes"));
    let height = u32::from_le_bytes(input[4..8].try_into().expect("four bytes"));
    check_dimensions("bruh", width, height)?;
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| decode_error("bruh", "Invalid BRUH dimensions."))?;
    let text = String::from_utf8_lossy(&input[8..]);
    let hex_body: String = text
        .chars()
        .filter(|character| !matches!(character, '\r' | '\n'))
        .collect();
    let needed = pixel_count
        .checked_mul(6)
        .ok_or_else(|| decode_error("bruh", "Invalid BRUH dimensions."))?;
    if hex_body.len() < needed {
        return Err(decode_error(
            "bruh",
            format!(
                "Invalid BRUH file: expected {needed} hex characters, got {}.",
                hex_body.len()
            ),
        ));
    }
    let mut rgba = Vec::with_capacity(pixel_count * 4);
    for index in 0..pixel_count {
        let chunk = &hex_body[index * 6..index * 6 + 6];
        if !chunk.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(decode_error(
                "bruh",
                format!("Invalid BRUH pixel hex at index {index}: \"{chunk}\"."),
            ));
        }
        let red = u8::from_str_radix(&chunk[0..2], 16).unwrap_or(0);
        let green = u8::from_str_radix(&chunk[2..4], 16).unwrap_or(0);
        let blue = u8::from_str_radix(&chunk[4..6], 16).unwrap_or(0);
        rgba.extend_from_slice(&[red, green, blue, 255]);
    }
    rgba_image("bruh", width, height, rgba)
}

pub(super) fn encode(image: &DynamicImage) -> Vec<u8> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = String::with_capacity(width as usize * 6);
        for x in 0..width {
            let pixel = rgba.get_pixel(x, y);
            row.push_str(&format!("{:02x}{:02x}{:02x}", pixel[0], pixel[1], pixel[2]));
        }
        rows.push(row);
    }
    let body = rows.join("\n");
    let mut output = Vec::with_capacity(8 + body.len());
    output.extend_from_slice(&width.to_le_bytes());
    output.extend_from_slice(&height.to_le_bytes());
    output.extend_from_slice(body.as_bytes());
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_encodes_bruh_pixels() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(b"ff000000ff00");
        let image = decode(&bytes).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [0, 255, 0, 255]);
        let encoded = encode(&DynamicImage::ImageRgba8(image));
        assert_eq!(encoded, bytes);
    }

    #[test]
    fn rejects_malformed_bruh_files() {
        assert!(decode(b"short").is_err());
        let mut wrong_hex = Vec::new();
        wrong_hex.extend_from_slice(&1u32.to_le_bytes());
        wrong_hex.extend_from_slice(&1u32.to_le_bytes());
        wrong_hex.extend_from_slice(b"zzzzzz");
        assert!(decode(&wrong_hex).is_err());
    }
}

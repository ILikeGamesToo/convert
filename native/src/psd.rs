// SPDX-License-Identifier: GPL-2.0-or-later

//! Photoshop PSD decoding.
//!
//! The website reads PSD through ImageMagick's WASM build. This module decodes
//! the composite image in pure Rust: the PSD header, the colour-mode palette,
//! and the image-data section in raw, PackBits RLE or ZIP form. Layer data is
//! skipped because the composite is what every image target wants.

use crate::error::ConvertError;
use crate::images::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use std::io::Read;

const SIGNATURE: &[u8; 4] = b"8BPS";

fn corrupt(message: impl Into<String>) -> ConvertError {
    ConvertError::Psd(message.into())
}

fn read_u16(input: &[u8], position: &mut usize) -> Result<u16, ConvertError> {
    let bytes = input
        .get(*position..*position + 2)
        .ok_or_else(|| corrupt("the PSD ends before a 16-bit field"))?;
    *position += 2;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_u32(input: &[u8], position: &mut usize) -> Result<u32, ConvertError> {
    let bytes = input
        .get(*position..*position + 4)
        .ok_or_else(|| corrupt("the PSD ends before a 32-bit field"))?;
    *position += 4;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn skip_section<'a>(input: &'a [u8], position: &mut usize) -> Result<&'a [u8], ConvertError> {
    let length = read_u32(input, position)? as usize;
    let end = position
        .checked_add(length)
        .ok_or_else(|| corrupt("a PSD section length overflows"))?;
    let section = input
        .get(*position..end)
        .ok_or_else(|| corrupt("a PSD section extends past the end of the file"))?;
    *position = end;
    Ok(section)
}

fn read_u64(input: &[u8], position: &mut usize) -> Result<u64, ConvertError> {
    let bytes = input
        .get(*position..*position + 8)
        .ok_or_else(|| corrupt("the PSD ends before a 64-bit field"))?;
    *position += 8;
    Ok(u64::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

fn skip_section64<'a>(input: &'a [u8], position: &mut usize) -> Result<&'a [u8], ConvertError> {
    let length = usize::try_from(read_u64(input, position)?)
        .map_err(|_| corrupt("a PSB section length overflows"))?;
    let end = position
        .checked_add(length)
        .ok_or_else(|| corrupt("a PSB section length overflows"))?;
    let section = input
        .get(*position..end)
        .ok_or_else(|| corrupt("a PSB section extends past the end of the file"))?;
    *position = end;
    Ok(section)
}

fn packbits_row(data: &[u8], expected: usize) -> Result<Vec<u8>, ConvertError> {
    let mut out = Vec::with_capacity(expected);
    let mut index = 0;
    while index < data.len() && out.len() < expected {
        let control = data[index];
        index += 1;
        match control {
            0..=127 => {
                let count = control as usize + 1;
                let end = index
                    .checked_add(count)
                    .ok_or_else(|| corrupt("a PackBits run overflows"))?;
                let literal = data
                    .get(index..end)
                    .ok_or_else(|| corrupt("a PackBits literal run is truncated"))?;
                out.extend_from_slice(literal);
                index = end;
            }
            129..=255 => {
                let count = 257 - control as usize;
                let value = *data
                    .get(index)
                    .ok_or_else(|| corrupt("a PackBits repeat run is truncated"))?;
                index += 1;
                out.extend(std::iter::repeat_n(value, count));
            }
            _ => {}
        }
    }
    if out.len() < expected {
        return Err(corrupt(format!(
            "a PackBits row decoded to {} bytes, expected {expected}",
            out.len()
        )));
    }
    out.truncate(expected);
    Ok(out)
}

fn decode_rle(
    input: &[u8],
    position: &mut usize,
    channels: usize,
    height: usize,
    row_bytes: usize,
    long_lengths: bool,
) -> Result<Vec<Vec<u8>>, ConvertError> {
    let mut lengths = Vec::with_capacity(channels * height);
    for _ in 0..channels * height {
        let length = if long_lengths {
            usize::try_from(read_u32(input, position)?)
                .map_err(|_| corrupt("a PSB row length overflows"))?
        } else {
            read_u16(input, position)? as usize
        };
        lengths.push(length);
    }
    let mut planes = Vec::with_capacity(channels);
    for channel in 0..channels {
        let mut plane = Vec::with_capacity(height * row_bytes);
        for row in 0..height {
            let length = lengths[channel * height + row];
            let end = position
                .checked_add(length)
                .ok_or_else(|| corrupt("a PackBits row length overflows"))?;
            let compressed = input
                .get(*position..end)
                .ok_or_else(|| corrupt("a PackBits row extends past the end of the file"))?;
            *position = end;
            plane.extend_from_slice(&packbits_row(compressed, row_bytes)?);
        }
        planes.push(plane);
    }
    Ok(planes)
}

fn decode_zip(
    input: &[u8],
    position: &mut usize,
    channels: usize,
    height: usize,
    row_bytes: usize,
    depth: u16,
    predicted: bool,
) -> Result<Vec<Vec<u8>>, ConvertError> {
    let compressed = input
        .get(*position..)
        .ok_or_else(|| corrupt("the PSD ends before the ZIP image data"))?;
    let mut decoder = flate2::read::ZlibDecoder::new(compressed);
    let mut data = Vec::new();
    decoder
        .read_to_end(&mut data)
        .map_err(|error| corrupt(format!("the ZIP image data is corrupt: {error}")))?;
    let expected = channels * height * row_bytes;
    if data.len() < expected {
        return Err(corrupt(format!(
            "the ZIP image data decoded to {} bytes, expected {expected}",
            data.len()
        )));
    }
    data.truncate(expected);
    if predicted {
        for channel in 0..channels {
            for row in 0..height {
                let start = (channel * height + row) * row_bytes;
                let row_data = &mut data[start..start + row_bytes];
                match depth {
                    16 => {
                        for index in 1..row_bytes / 2 {
                            let previous = u16::from_be_bytes([
                                row_data[(index - 1) * 2],
                                row_data[(index - 1) * 2 + 1],
                            ]);
                            let current =
                                u16::from_be_bytes([row_data[index * 2], row_data[index * 2 + 1]]);
                            let value = current.wrapping_add(previous);
                            row_data[index * 2..index * 2 + 2]
                                .copy_from_slice(&value.to_be_bytes());
                        }
                    }
                    32 => {
                        for index in 1..row_bytes / 4 {
                            let previous = u32::from_be_bytes([
                                row_data[(index - 1) * 4],
                                row_data[(index - 1) * 4 + 1],
                                row_data[(index - 1) * 4 + 2],
                                row_data[(index - 1) * 4 + 3],
                            ]);
                            let current = u32::from_be_bytes([
                                row_data[index * 4],
                                row_data[index * 4 + 1],
                                row_data[index * 4 + 2],
                                row_data[index * 4 + 3],
                            ]);
                            let value = current.wrapping_add(previous);
                            row_data[index * 4..index * 4 + 4]
                                .copy_from_slice(&value.to_be_bytes());
                        }
                    }
                    _ => {
                        for index in 1..row_bytes {
                            row_data[index] = row_data[index].wrapping_add(row_data[index - 1]);
                        }
                    }
                }
            }
        }
    }
    let plane_length = height * row_bytes;
    Ok((0..channels)
        .map(|channel| data[channel * plane_length..(channel + 1) * plane_length].to_vec())
        .collect())
}

fn sample(plane: &[u8], row: usize, column: usize, row_bytes: usize, depth: u16) -> u8 {
    match depth {
        1 => {
            let byte = plane[row * row_bytes + column / 8];
            if byte & (0x80 >> (column % 8)) != 0 {
                255
            } else {
                0
            }
        }
        8 => plane[row * row_bytes + column],
        16 => {
            let index = row * row_bytes + column * 2;
            u16::from_be_bytes([plane[index], plane[index + 1]]) as u8
        }
        32 => {
            let index = row * row_bytes + column * 4;
            let value = f32::from_be_bytes([
                plane[index],
                plane[index + 1],
                plane[index + 2],
                plane[index + 3],
            ]);
            (value.clamp(0.0, 1.0) * 255.0).round() as u8
        }
        _ => 0,
    }
}

pub(crate) fn decode(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    decode_version(input, 1)
}

pub(crate) fn decode_psb(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    decode_version(input, 2)
}

fn decode_version(
    input: &[u8],
    expected_version: u16,
) -> Result<image::DynamicImage, ConvertError> {
    if input.len() < 26 || &input[0..4] != SIGNATURE {
        return Err(corrupt("not a Photoshop PSD file"));
    }
    let version = u16::from_be_bytes([input[4], input[5]]);
    if version != expected_version {
        return Err(corrupt(format!(
            "PSD version {version} is not supported (expected version {expected_version})"
        )));
    }
    let channels = u16::from_be_bytes([input[12], input[13]]) as usize;
    let height = u32::from_be_bytes([input[14], input[15], input[16], input[17]]) as usize;
    let width = u32::from_be_bytes([input[18], input[19], input[20], input[21]]) as usize;
    let depth = u16::from_be_bytes([input[22], input[23]]);
    let color_mode = u16::from_be_bytes([input[24], input[25]]);
    if width == 0 || height == 0 {
        return Err(corrupt("the PSD has zero width or height"));
    }
    if width as u32 > MAX_IMAGE_DIMENSION || height as u32 > MAX_IMAGE_DIMENSION {
        return Err(corrupt(format!(
            "the PSD is {width} x {height} pixels, over the {MAX_IMAGE_DIMENSION}-pixel limit"
        )));
    }
    if (width as u64)
        .checked_mul(height as u64)
        .and_then(|pixels| pixels.checked_mul(4))
        .is_none_or(|bytes| bytes > MAX_IMAGE_ALLOC)
    {
        return Err(corrupt("the PSD is too large to decode in memory"));
    }
    if channels == 0 {
        return Err(corrupt("the PSD declares no channels"));
    }
    if !matches!(depth, 1 | 8 | 16 | 32) {
        return Err(corrupt(format!("PSD depth {depth} is not supported")));
    }
    if !matches!(color_mode, 0..=4) {
        return Err(corrupt(format!(
            "PSD colour mode {color_mode} is not supported"
        )));
    }
    let mut position = 26;
    let color_mode_data = skip_section(input, &mut position)?;
    let _resources = skip_section(input, &mut position)?;
    if version == 2 {
        let _layers = skip_section64(input, &mut position)?;
    } else {
        let _layers = skip_section(input, &mut position)?;
    }
    let compression = read_u16(input, &mut position)?;
    let row_bytes = match depth {
        1 => width.div_ceil(8),
        8 => width,
        16 => width * 2,
        32 => width * 4,
        _ => unreachable!("checked above"),
    };
    let planes = match compression {
        0 => {
            let plane_length = height * row_bytes;
            let total = channels * plane_length;
            let data = input
                .get(position..position + total)
                .ok_or_else(|| corrupt("the raw image data is truncated"))?;
            (0..channels)
                .map(|channel| data[channel * plane_length..(channel + 1) * plane_length].to_vec())
                .collect()
        }
        1 => decode_rle(
            input,
            &mut position,
            channels,
            height,
            row_bytes,
            version == 2,
        )?,
        2 => decode_zip(
            input,
            &mut position,
            channels,
            height,
            row_bytes,
            depth,
            false,
        )?,
        3 => decode_zip(
            input,
            &mut position,
            channels,
            height,
            row_bytes,
            depth,
            true,
        )?,
        other => return Err(corrupt(format!("PSD compression {other} is not supported"))),
    };
    let palette = if color_mode == 2 && color_mode_data.len() >= 768 {
        Some(&color_mode_data[..768])
    } else {
        None
    };
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        for column in 0..width {
            let channel = |index: usize| -> u8 {
                planes
                    .get(index)
                    .map(|plane| sample(plane, row, column, row_bytes, depth))
                    .unwrap_or(0)
            };
            let (red, green, blue, alpha) = match color_mode {
                0 => {
                    let value = channel(0);
                    (value, value, value, 255)
                }
                1 => {
                    let gray = channel(0);
                    let alpha = if channels >= 2 { channel(1) } else { 255 };
                    (gray, gray, gray, alpha)
                }
                2 => {
                    let index = channel(0) as usize;
                    let (red, green, blue) = match palette {
                        Some(palette) => (
                            palette[index * 3],
                            palette[index * 3 + 1],
                            palette[index * 3 + 2],
                        ),
                        None => (index as u8, index as u8, index as u8),
                    };
                    let alpha = if channels >= 2 { channel(1) } else { 255 };
                    (red, green, blue, alpha)
                }
                3 => {
                    let alpha = if channels >= 4 { channel(3) } else { 255 };
                    (channel(0), channel(1), channel(2), alpha)
                }
                4 => {
                    let cyan = channel(0) as u16;
                    let magenta = channel(1) as u16;
                    let yellow = channel(2) as u16;
                    let black = channel(3) as u16;
                    let red = ((255 - cyan) * (255 - black) / 255) as u8;
                    let green = ((255 - magenta) * (255 - black) / 255) as u8;
                    let blue = ((255 - yellow) * (255 - black) / 255) as u8;
                    let alpha = if channels >= 5 { channel(4) } else { 255 };
                    (red, green, blue, alpha)
                }
                _ => unreachable!("checked above"),
            };
            rgba.extend_from_slice(&[red, green, blue, alpha]);
        }
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or_else(|| corrupt("the decoded PSD pixel buffer has the wrong size"))?;
    Ok(image::DynamicImage::ImageRgba8(image))
}

/// Writes a single-layer, 8-bit RGB Photoshop document with raw (uncompressed)
/// planar channel data. The file has no color mode data, image resources or
/// layer records, which is the minimal PSD that Photoshop, GIMP and
/// ImageMagick open as a flat image. An opaque image uses three channels; an
/// image with transparency uses four.
pub(crate) fn encode(image: &image::DynamicImage) -> Vec<u8> {
    encode_version(image, 1)
}

pub(crate) fn encode_psb(image: &image::DynamicImage) -> Vec<u8> {
    encode_version(image, 2)
}

fn encode_version(image: &image::DynamicImage, version: u16) -> Vec<u8> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] != 255);
    let channels: u16 = if has_alpha { 4 } else { 3 };
    let mut output = Vec::with_capacity(26 + 2 + usize::from(channels) * rgba.len());
    output.extend_from_slice(SIGNATURE);
    output.extend_from_slice(&version.to_be_bytes());
    output.extend_from_slice(&[0u8; 6]);
    output.extend_from_slice(&channels.to_be_bytes());
    output.extend_from_slice(&height.to_be_bytes());
    output.extend_from_slice(&width.to_be_bytes());
    output.extend_from_slice(&8u16.to_be_bytes());
    output.extend_from_slice(&3u16.to_be_bytes());
    output.extend_from_slice(&0u32.to_be_bytes());
    output.extend_from_slice(&0u32.to_be_bytes());
    if version == 2 {
        output.extend_from_slice(&0u64.to_be_bytes());
    } else {
        output.extend_from_slice(&0u32.to_be_bytes());
    }
    output.extend_from_slice(&0u16.to_be_bytes());
    for channel in 0..usize::from(channels) {
        for pixel in rgba.pixels() {
            output.push(pixel[channel]);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;

    fn raw_psd(
        width: u16,
        height: u16,
        channels: u16,
        depth: u16,
        color_mode: u16,
        data: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"8BPS");
        out.extend_from_slice(&1_u16.to_be_bytes());
        out.extend_from_slice(&[0; 6]);
        out.extend_from_slice(&channels.to_be_bytes());
        out.extend_from_slice(&(height as u32).to_be_bytes());
        out.extend_from_slice(&(width as u32).to_be_bytes());
        out.extend_from_slice(&depth.to_be_bytes());
        out.extend_from_slice(&color_mode.to_be_bytes());
        out.extend_from_slice(&0_u32.to_be_bytes());
        out.extend_from_slice(&0_u32.to_be_bytes());
        out.extend_from_slice(&0_u32.to_be_bytes());
        out.extend_from_slice(&0_u16.to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn decodes_a_raw_rgb_psd() {
        // Planar: R [255, 255], G [0, 128], B [0, 64].
        let psd = raw_psd(2, 1, 3, 8, 3, &[255, 255, 0, 128, 0, 64]);
        let image = decode(&psd).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(image.get_pixel(1, 0).0, [255, 128, 64, 255]);
    }

    #[test]
    fn decodes_rle_and_alpha() {
        let mut psd = raw_psd(2, 1, 4, 8, 3, &[]);
        psd.truncate(psd.len() - 2);
        psd.extend_from_slice(&1_u16.to_be_bytes());
        for _ in 0..4 {
            psd.extend_from_slice(&3_u16.to_be_bytes());
        }
        // R, G, B, A rows: literal run of 2 bytes each.
        for value in [10_u8, 20, 30, 40] {
            psd.extend_from_slice(&[1, value, value]);
        }
        let image = decode(&psd).unwrap().to_rgba8();
        assert_eq!(image.get_pixel(0, 0).0, [10, 20, 30, 40]);
        assert_eq!(image.get_pixel(1, 0).0, [10, 20, 30, 40]);
    }

    #[test]
    fn decodes_grayscale_and_indexed() {
        let gray = raw_psd(1, 1, 1, 8, 1, &[77]);
        assert_eq!(
            decode(&gray).unwrap().to_rgba8().get_pixel(0, 0).0,
            [77, 77, 77, 255]
        );

        let mut indexed = raw_psd(1, 1, 1, 8, 2, &[]);
        // Insert a palette in the colour-mode-data section.
        let mut palette = vec![0_u8; 768];
        palette[3..6].copy_from_slice(&[1, 2, 3]);
        let mut with_palette = Vec::new();
        with_palette.extend_from_slice(&indexed[..26]);
        with_palette.extend_from_slice(&(768_u32).to_be_bytes());
        with_palette.extend_from_slice(&palette);
        with_palette.extend_from_slice(&0_u32.to_be_bytes());
        with_palette.extend_from_slice(&0_u32.to_be_bytes());
        with_palette.extend_from_slice(&0_u16.to_be_bytes());
        with_palette.push(1);
        indexed = with_palette;
        assert_eq!(
            decode(&indexed).unwrap().to_rgba8().get_pixel(0, 0).0,
            [1, 2, 3, 255]
        );
    }

    #[test]
    fn psd_converts_to_image_pdf_and_svg() {
        let psd = raw_psd(2, 1, 3, 8, 3, &[255, 255, 0, 128, 0, 64]);
        let png = convert_bytes("art.psd", &psd, OutputFormat::Png).unwrap();
        assert!(png[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let jpeg = convert_bytes("art.psd", &psd, OutputFormat::Jpeg).unwrap();
        assert!(jpeg[0].bytes.starts_with(&[0xff, 0xd8, 0xff]));
        let pdf = convert_bytes("art.psd", &psd, OutputFormat::Pdf).unwrap();
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));
        let svg = convert_bytes("art.psd", &psd, OutputFormat::Svg).unwrap();
        assert!(String::from_utf8_lossy(&svg[0].bytes).contains("<svg"));
    }

    #[test]
    fn writes_psd_that_decodes_back() {
        let mut rgba = image::RgbaImage::new(2, 1);
        rgba.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        rgba.put_pixel(1, 0, image::Rgba([40, 50, 60, 128]));
        let bytes = encode(&image::DynamicImage::ImageRgba8(rgba));
        assert_eq!(&bytes[..4], b"8BPS");
        assert_eq!(u16::from_be_bytes([bytes[12], bytes[13]]), 4);
        let decoded = decode(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [10, 20, 30, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [40, 50, 60, 128]);

        let opaque = image::RgbImage::from_pixel(1, 1, image::Rgb([1, 2, 3]));
        let bytes = encode(&image::DynamicImage::ImageRgb8(opaque));
        assert_eq!(u16::from_be_bytes([bytes[12], bytes[13]]), 3);
        assert_eq!(
            decode(&bytes).unwrap().to_rgba8().get_pixel(0, 0).0,
            [1, 2, 3, 255]
        );
    }

    #[test]
    fn converts_png_and_jpeg_to_psd() {
        let source = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            1,
            1,
            image::Rgb([255, 0, 0]),
        ));
        let mut png_bytes = Vec::new();
        source
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let png = convert_bytes("art.png", &png_bytes, OutputFormat::Psd).unwrap();
        assert_eq!(png[0].name, std::path::PathBuf::from("art.psd"));
        assert_eq!(&png[0].bytes[..4], b"8BPS");
        let decoded = decode(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);

        let mut jpeg_bytes = Vec::new();
        source
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg_bytes),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let jpeg = convert_bytes("art.jpg", &jpeg_bytes, OutputFormat::Psd).unwrap();
        assert_eq!(jpeg[0].name, std::path::PathBuf::from("art.psd"));
        assert_eq!(&jpeg[0].bytes[..4], b"8BPS");
    }

    #[test]
    fn rejects_non_psd_and_truncated_files() {
        assert!(decode(b"not a psd").is_err());
        let psd = raw_psd(2, 2, 3, 8, 3, &[0; 4]);
        assert!(decode(&psd).is_err());
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Flat raster formats: SGI, Sun Raster, raw RGB, PFM, SF3, PDB, DPX and FITS.

use super::{
    check_dimensions, decode_error, encode_error, luma_image, read_i16_be, read_i32_be,
    read_u16_be, read_u16_le, read_u32_be, read_u32_le, rgb_image, rgba_image,
};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use image::DynamicImage;

pub(super) fn decode(
    input: &[u8],
    extension: Option<&str>,
) -> Result<Option<DynamicImage>, ConvertError> {
    if input.starts_with(&[0x01, 0xDA]) {
        return decode_sgi(input).map(Some);
    }
    if input.starts_with(&[0x59, 0xA6, 0x6A, 0x95]) {
        return decode_ras(input).map(Some);
    }
    if input.starts_with(&[
        0x81, b'S', b'F', b'3', 0x00, 0xE0, 0xD0, 0x0D, 0x0A, 0x0A, 0x03,
    ]) {
        return decode_sf3(input).map(Some);
    }
    if super::is_pfm(input) {
        return decode_pfm(input).map(Some);
    }
    if input.len() >= 68 && &input[60..68] == b"vIMGView" {
        return decode_pdb(input).map(Some);
    }
    if input.starts_with(b"SDPX") || input.starts_with(b"XPDS") {
        return decode_dpx(input).map(Some);
    }
    if super::is_fits(input) {
        return decode_fits(input).map(Some);
    }
    if extension == Some("rgb") {
        return decode_rgb(input).map(Some);
    }
    if is_pkm(input) {
        return decode_pkm(input).map(Some);
    }
    if extension == Some("rgba") {
        return decode_rgba(input).map(Some);
    }
    Ok(None)
}

pub(super) fn encode(
    image: &DynamicImage,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    match target {
        OutputFormat::Sgi => encode_sgi(image).map(Some),
        OutputFormat::Ras => encode_ras(image).map(Some),
        OutputFormat::Rgb => encode_rgb(image).map(Some),
        OutputFormat::Rgba => encode_rgba(image).map(Some),
        OutputFormat::Sf3 => encode_sf3(image).map(Some),
        OutputFormat::Pfm => encode_pfm(image).map(Some),
        OutputFormat::Pdb => encode_pdb(image).map(Some),
        OutputFormat::Dpx => encode_dpx(image).map(Some),
        OutputFormat::Fits => encode_fits(image).map(Some),
        OutputFormat::Pkm => encode_pkm(image).map(Some),
        _ => Ok(None),
    }
}

fn decode_rgb(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let side = ((input.len() as f64) / 3.0).sqrt().floor() as u32;
    if side == 0 {
        return Err(decode_error("rgb", "the raw RGB data is too short"));
    }
    let length = (side as usize) * (side as usize) * 3;
    let data = input
        .get(..length)
        .ok_or_else(|| decode_error("rgb", "the raw RGB data is truncated"))?;
    rgb_image("rgb", side, side, data.to_vec())
}

fn encode_rgb(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    Ok(image.to_rgb8().into_raw())
}

fn decode_rgba(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let samples = input.len() / 4;
    let mut side = 0usize;
    while side * side < samples {
        side += 1;
    }
    if side == 0 {
        return Err(decode_error("rgba", "the raw RGBA data is too short"));
    }
    let side_u32 =
        u32::try_from(side).map_err(|_| decode_error("rgba", "the image is too large"))?;
    let mut rgba = vec![0u8; side * side * 4];
    for index in 0..side * side {
        let offset = index * 4;
        if offset + 4 <= input.len() {
            rgba[offset..offset + 4].copy_from_slice(&input[offset..offset + 4]);
        } else {
            rgba[offset..offset + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
    }
    rgba_image("rgba", side_u32, side_u32, rgba)
}

fn encode_rgba(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    Ok(image.to_rgba8().into_raw())
}

fn decode_sgi(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 512 {
        return Err(decode_error("sgi", "the SGI header is truncated"));
    }
    let storage = input[2];
    let bytes_per_sample = input[3];
    if !matches!(bytes_per_sample, 1 | 2) {
        return Err(decode_error("sgi", "the SGI sample size is invalid"));
    }
    let dimension = read_u16_be(input, 4).unwrap_or(0);
    let width = u32::from(read_u16_be(input, 6).unwrap_or(0));
    let height = u32::from(read_u16_be(input, 8).unwrap_or(0));
    let channels = u32::from(read_u16_be(input, 10).unwrap_or(0));
    if !matches!(dimension, 2 | 3) || !(1..=4).contains(&channels) {
        return Err(decode_error("sgi", "the SGI header is invalid"));
    }
    check_dimensions("sgi", width, height)?;
    let width_usize = width as usize;
    let height_usize = height as usize;
    let channels_usize = channels as usize;
    let sample_bytes = usize::from(bytes_per_sample);
    let mut planes = vec![vec![0_u8; width_usize * height_usize]; channels_usize];
    if storage == 0 {
        let row_bytes = width_usize * sample_bytes;
        let mut position: usize = 512;
        for plane in &mut planes {
            for row in 0..height_usize {
                let end = position
                    .checked_add(row_bytes)
                    .ok_or_else(|| decode_error("sgi", "the SGI data overflows"))?;
                let data = input
                    .get(position..end)
                    .ok_or_else(|| decode_error("sgi", "the SGI pixel data is truncated"))?;
                for column in 0..width_usize {
                    plane[row * width_usize + column] = if sample_bytes == 1 {
                        data[column]
                    } else {
                        data[column * 2]
                    };
                }
                position = end;
            }
        }
    } else if storage == 1 {
        let table_entries = height_usize * channels_usize;
        let offsets_start = 512;
        let lengths_start = offsets_start + table_entries * 4;
        let mut offsets = Vec::with_capacity(table_entries);
        let mut lengths = Vec::with_capacity(table_entries);
        for index in 0..table_entries {
            offsets.push(
                read_u32_be(input, offsets_start + index * 4)
                    .ok_or_else(|| decode_error("sgi", "the SGI RLE table is truncated"))?
                    as usize,
            );
            lengths.push(
                read_u32_be(input, lengths_start + index * 4)
                    .ok_or_else(|| decode_error("sgi", "the SGI RLE table is truncated"))?
                    as usize,
            );
        }
        for (channel, plane) in planes.iter_mut().enumerate().take(channels_usize) {
            for row in 0..height_usize {
                let index = channel * height_usize + row;
                let start = offsets[index];
                let end = start
                    .checked_add(lengths[index])
                    .ok_or_else(|| decode_error("sgi", "the SGI RLE row overflows"))?;
                let row_data = input
                    .get(start..end)
                    .ok_or_else(|| decode_error("sgi", "the SGI RLE row is truncated"))?;
                let mut decoded = Vec::with_capacity(width_usize * sample_bytes);
                let mut position = 0;
                while position < row_data.len() && decoded.len() < width_usize * sample_bytes {
                    let control = row_data[position];
                    position += 1;
                    let count = usize::from(control & 0x7F);
                    if count == 0 {
                        break;
                    }
                    if control & 0x80 != 0 {
                        let end = position
                            .checked_add(count * sample_bytes)
                            .ok_or_else(|| decode_error("sgi", "the SGI RLE literal overflows"))?;
                        let literal = row_data.get(position..end).ok_or_else(|| {
                            decode_error("sgi", "the SGI RLE literal is truncated")
                        })?;
                        decoded.extend_from_slice(literal);
                        position = end;
                    } else {
                        let value = row_data
                            .get(position..position + sample_bytes)
                            .ok_or_else(|| decode_error("sgi", "the SGI RLE run is truncated"))?;
                        position += sample_bytes;
                        for _ in 0..count {
                            decoded.extend_from_slice(value);
                        }
                    }
                }
                if decoded.len() < width_usize * sample_bytes {
                    return Err(decode_error("sgi", "an SGI RLE row is too short"));
                }
                for column in 0..width_usize {
                    plane[row * width_usize + column] = if sample_bytes == 1 {
                        decoded[column]
                    } else {
                        decoded[column * 2]
                    };
                }
            }
        }
    } else {
        return Err(decode_error("sgi", "the SGI storage type is invalid"));
    }
    let mut rgba = Vec::with_capacity(width_usize * height_usize * 4);
    for y in 0..height_usize {
        let source_row = height_usize - 1 - y;
        for x in 0..width_usize {
            let index = source_row * width_usize + x;
            let channel = |channel: usize| -> u8 {
                planes.get(channel).map(|plane| plane[index]).unwrap_or(255)
            };
            match channels_usize {
                1 => {
                    let gray = channel(0);
                    rgba.extend_from_slice(&[gray, gray, gray, 255]);
                }
                2 => {
                    let gray = channel(0);
                    rgba.extend_from_slice(&[gray, gray, gray, channel(1)]);
                }
                3 => rgba.extend_from_slice(&[channel(0), channel(1), channel(2), 255]),
                _ => rgba.extend_from_slice(&[channel(0), channel(1), channel(2), channel(3)]),
            }
        }
    }
    rgba_image("sgi", width, height, rgba)
}

fn encode_sgi(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] != 255);
    let channels: u16 = if has_alpha { 4 } else { 3 };
    let mut output = vec![0_u8; 512];
    output[0..2].copy_from_slice(&0x01DA_u16.to_be_bytes());
    output[2] = 0;
    output[3] = 1;
    output[4..6].copy_from_slice(&3_u16.to_be_bytes());
    output[6..8].copy_from_slice(&(width as u16).to_be_bytes());
    output[8..10].copy_from_slice(&(height as u16).to_be_bytes());
    output[10..12].copy_from_slice(&channels.to_be_bytes());
    output[12..16].copy_from_slice(&0_u32.to_be_bytes());
    output[16..20].copy_from_slice(&255_u32.to_be_bytes());
    output[20..24].copy_from_slice(&0_u32.to_be_bytes());
    output[24..30].copy_from_slice(b"image\0");
    for channel in 0..usize::from(channels) {
        for y in (0..height as usize).rev() {
            for x in 0..width as usize {
                output.push(rgba.get_pixel(x as u32, y as u32)[channel]);
            }
        }
    }
    Ok(output)
}

fn decode_ras(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 32 {
        return Err(decode_error("ras", "the Sun Raster header is truncated"));
    }
    let width = read_u32_be(input, 4).unwrap_or(0);
    let height = read_u32_be(input, 8).unwrap_or(0);
    let depth = read_u32_be(input, 12).unwrap_or(0);
    let length = read_u32_be(input, 16).unwrap_or(0) as usize;
    let kind = read_u32_be(input, 20).unwrap_or(0);
    let map_type = read_u32_be(input, 24).unwrap_or(0);
    let map_length = read_u32_be(input, 28).unwrap_or(0) as usize;
    if !matches!(depth, 1 | 8 | 24 | 32) {
        return Err(decode_error("ras", "the Sun Raster depth is unsupported"));
    }
    if !matches!(kind, 1..=3) {
        return Err(decode_error("ras", "the Sun Raster type is unsupported"));
    }
    check_dimensions("ras", width, height)?;
    let width_usize = width as usize;
    let height_usize = height as usize;
    let map_end = 32 + map_length;
    let map = input
        .get(32..map_end)
        .ok_or_else(|| decode_error("ras", "the Sun Raster colormap is truncated"))?;
    let data_start = map_end;
    let data_end = data_start
        .checked_add(length)
        .ok_or_else(|| decode_error("ras", "the Sun Raster data length overflows"))?;
    let raw = input
        .get(data_start..data_end)
        .ok_or_else(|| decode_error("ras", "the Sun Raster pixel data is truncated"))?;
    let bytes_per_line = match depth {
        1 => (width_usize.div_ceil(8) + 1) & !1,
        8 => (width_usize + 1) & !1,
        24 => (width_usize * 3 + 1) & !1,
        _ => width_usize * 4,
    };
    let pixels = if kind == 2 {
        let mut decoded = Vec::with_capacity(bytes_per_line * height_usize);
        let mut position = 0;
        while position < raw.len() && decoded.len() < bytes_per_line * height_usize {
            let byte = raw[position];
            position += 1;
            if byte == 0x80 {
                let count = *raw
                    .get(position)
                    .ok_or_else(|| decode_error("ras", "the Sun Raster RLE run is truncated"))?;
                position += 1;
                let value = *raw
                    .get(position)
                    .ok_or_else(|| decode_error("ras", "the Sun Raster RLE value is truncated"))?;
                position += 1;
                for _ in 0..=count {
                    decoded.push(value);
                }
            } else {
                decoded.push(byte);
            }
        }
        if decoded.len() < bytes_per_line * height_usize {
            return Err(decode_error("ras", "the Sun Raster RLE data is too short"));
        }
        decoded
    } else {
        if raw.len() < bytes_per_line * height_usize {
            return Err(decode_error(
                "ras",
                "the Sun Raster pixel data is too short",
            ));
        }
        raw[..bytes_per_line * height_usize].to_vec()
    };
    let mut rgba = Vec::with_capacity(width_usize * height_usize * 4);
    for y in 0..height_usize {
        let row = &pixels[y * bytes_per_line..(y + 1) * bytes_per_line];
        match depth {
            1 => {
                for x in 0..width_usize {
                    let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
                    let value = if bit == 1 { 0 } else { 255 };
                    rgba.extend_from_slice(&[value, value, value, 255]);
                }
            }
            8 => {
                for &value in row.iter().take(width_usize) {
                    let index = value as usize;
                    let (red, green, blue) = if map_type == 1 && map.len() >= 3 * 256 {
                        (map[index], map[256 + index], map[512 + index])
                    } else {
                        (value, value, value)
                    };
                    rgba.extend_from_slice(&[red, green, blue, 255]);
                }
            }
            24 | 32 => {
                let bytes_per_pixel = if depth == 24 { 3 } else { 4 };
                for x in 0..width_usize {
                    let pixel = &row[x * bytes_per_pixel..(x + 1) * bytes_per_pixel];
                    let (red, green, blue, alpha) = if kind == 3 {
                        if depth == 24 {
                            (pixel[0], pixel[1], pixel[2], 255)
                        } else {
                            (pixel[1], pixel[2], pixel[3], pixel[0])
                        }
                    } else if depth == 24 {
                        (pixel[2], pixel[1], pixel[0], 255)
                    } else {
                        (pixel[3], pixel[2], pixel[1], pixel[0])
                    };
                    rgba.extend_from_slice(&[red, green, blue, alpha]);
                }
            }
            _ => unreachable!("checked above"),
        }
    }
    rgba_image("ras", width, height, rgba)
}

fn encode_ras(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] != 255);
    let depth = if has_alpha { 32_u32 } else { 24_u32 };
    let bytes_per_pixel = if has_alpha { 4 } else { 3 };
    let row_bytes = width as usize * bytes_per_pixel;
    let padded = (row_bytes + 1) & !1;
    let length = padded * height as usize;
    let mut output = Vec::with_capacity(32 + length);
    output.extend_from_slice(&0x59A6_6A95_u32.to_be_bytes());
    output.extend_from_slice(&width.to_be_bytes());
    output.extend_from_slice(&height.to_be_bytes());
    output.extend_from_slice(&depth.to_be_bytes());
    output.extend_from_slice(&(length as u32).to_be_bytes());
    output.extend_from_slice(&3_u32.to_be_bytes());
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&0_u32.to_be_bytes());
    for y in 0..height {
        for x in 0..width {
            let pixel = rgba.get_pixel(x, y);
            if has_alpha {
                output.extend_from_slice(&[pixel[3], pixel[0], pixel[1], pixel[2]]);
            } else {
                output.extend_from_slice(&[pixel[0], pixel[1], pixel[2]]);
            }
        }
        if !row_bytes.is_multiple_of(2) {
            output.push(0);
        }
    }
    Ok(output)
}

fn decode_pfm(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut lines = input.split(|byte| *byte == b'\n');
    let magic = lines
        .next()
        .ok_or_else(|| decode_error("pfm", "the PFM header is empty"))?;
    let color = match magic {
        b"PF" | b"PF\r" => true,
        b"Pf" | b"Pf\r" => false,
        _ => return Err(decode_error("pfm", "the PFM magic is invalid")),
    };
    let dimensions = lines
        .next()
        .ok_or_else(|| decode_error("pfm", "the PFM dimensions are missing"))?;
    let dimensions = String::from_utf8_lossy(dimensions);
    let fields: Vec<&str> = dimensions.split_whitespace().collect();
    if fields.len() < 2 {
        return Err(decode_error("pfm", "the PFM dimensions are invalid"));
    }
    let width = fields[0]
        .parse::<u32>()
        .map_err(|_| decode_error("pfm", "the PFM width is invalid"))?;
    let height = fields[1]
        .parse::<u32>()
        .map_err(|_| decode_error("pfm", "the PFM height is invalid"))?;
    let scale_line = lines
        .next()
        .ok_or_else(|| decode_error("pfm", "the PFM scale is missing"))?;
    let scale = String::from_utf8_lossy(scale_line)
        .trim()
        .parse::<f32>()
        .map_err(|_| decode_error("pfm", "the PFM scale is invalid"))?;
    let little = scale < 0.0;
    check_dimensions("pfm", width, height)?;
    let channels = if color { 3 } else { 1 };
    let header_len = input
        .iter()
        .enumerate()
        .filter(|(_, byte)| **byte == b'\n')
        .nth(2)
        .map(|(index, _)| index + 1)
        .ok_or_else(|| decode_error("pfm", "the PFM header is incomplete"))?;
    let data = input
        .get(header_len..)
        .ok_or_else(|| decode_error("pfm", "the PFM pixel data is missing"))?;
    let expected = width as usize * height as usize * channels * 4;
    if data.len() < expected {
        return Err(decode_error("pfm", "the PFM pixel data is truncated"));
    }
    let sample = |offset: usize| -> u8 {
        let bytes: [u8; 4] = data[offset..offset + 4].try_into().expect("four bytes");
        let value = if little {
            f32::from_le_bytes(bytes)
        } else {
            f32::from_be_bytes(bytes)
        };
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut rgba = Vec::with_capacity(width_usize * height_usize * 4);
    for y in 0..height_usize {
        let source_row = height_usize - 1 - y;
        for x in 0..width_usize {
            let base = (source_row * width_usize + x) * channels * 4;
            if color {
                rgba.extend_from_slice(&[sample(base), sample(base + 4), sample(base + 8), 255]);
            } else {
                let gray = sample(base);
                rgba.extend_from_slice(&[gray, gray, gray, 255]);
            }
        }
    }
    rgba_image("pfm", width, height, rgba)
}

fn encode_pfm(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let mut output = format!("PF\n{width} {height}\n-1.0\n").into_bytes();
    for y in (0..height).rev() {
        for x in 0..width {
            let pixel = rgb.get_pixel(x, y);
            for channel in pixel.0 {
                output.extend_from_slice(&(f32::from(channel) / 255.0).to_le_bytes());
            }
        }
    }
    Ok(output)
}

fn decode_sf3(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 30 {
        return Err(decode_error("sf3", "the SF3 header is truncated"));
    }
    let width = read_u32_le(input, 16).unwrap_or(0);
    let height = read_u32_le(input, 20).unwrap_or(0);
    let layers = read_u32_le(input, 24).unwrap_or(0);
    if layers == 0 {
        return Err(decode_error("sf3", "the SF3 declares no layers"));
    }
    let channels = input[28];
    let format = input[29];
    check_dimensions("sf3", width, height)?;
    let sample_size = usize::from(format & 0x0F);
    let channel_count = usize::from(channels & 0x0F);
    if sample_size == 0 || channel_count == 0 {
        return Err(decode_error("sf3", "the SF3 pixel format is invalid"));
    }
    let pixel_size = sample_size * channel_count;
    let expected = width as usize * height as usize * pixel_size;
    let data = input
        .get(30..30 + expected)
        .ok_or_else(|| decode_error("sf3", "the SF3 pixel data is truncated"))?;
    let sample = |bytes: &[u8]| -> u8 {
        match format {
            0x01 => (i16::from(bytes[0] as i8) + 128).clamp(0, 255) as u8,
            0x02 => {
                let value = i16::from_le_bytes([bytes[0], bytes[1]]);
                ((i32::from(value) + 32768) >> 8).clamp(0, 255) as u8
            }
            0x04 => {
                let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                ((i64::from(value) + (1_i64 << 31)) >> 24).clamp(0, 255) as u8
            }
            0x08 => {
                let value = i64::from_le_bytes(bytes.try_into().expect("eight bytes"));
                ((value + (1_i64 << 63)) >> 56).clamp(0, 255) as u8
            }
            0x11 => bytes[0],
            0x12 => (u16::from_le_bytes([bytes[0], bytes[1]]) >> 8) as u8,
            0x14 => {
                let value = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                (value >> 24) as u8
            }
            0x18 => {
                let value = u64::from_le_bytes(bytes.try_into().expect("eight bytes"));
                (value >> 56) as u8
            }
            0x22 => {
                let value = half::f16::from_bits(u16::from_le_bytes([bytes[0], bytes[1]]));
                (f32::from(value).clamp(0.0, 1.0) * 255.0).round() as u8
            }
            0x24 => {
                let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
                (value.clamp(0.0, 1.0) * 255.0).round() as u8
            }
            0x28 => {
                let value = f64::from_le_bytes(bytes.try_into().expect("eight bytes"));
                (value.clamp(0.0, 1.0) * 255.0).round() as u8
            }
            _ => 0,
        }
    };
    let width_usize = width as usize;
    let height_usize = height as usize;
    let mut rgba = Vec::with_capacity(width_usize * height_usize * 4);
    for pixel in data.chunks_exact(pixel_size) {
        let mut samples = [0_u8; 4];
        for channel in 0..channel_count.min(4) {
            samples[channel] = sample(&pixel[channel * sample_size..(channel + 1) * sample_size]);
        }
        let (red, green, blue, alpha) = match channels {
            0x01 => (samples[0], samples[0], samples[0], 255),
            0x02 => (samples[0], samples[0], samples[0], samples[1]),
            0x12 => (samples[1], samples[1], samples[1], samples[0]),
            0x03 => (samples[0], samples[1], samples[2], 255),
            0x13 => (samples[2], samples[1], samples[0], 255),
            0x04 => (samples[0], samples[1], samples[2], samples[3]),
            0x24 => (samples[1], samples[2], samples[3], samples[0]),
            0x34 => (samples[2], samples[1], samples[0], samples[3]),
            0x14 => (samples[3], samples[2], samples[1], samples[0]),
            0x44 => {
                let cyan = u16::from(samples[0]);
                let magenta = u16::from(samples[1]);
                let yellow = u16::from(samples[2]);
                let black = u16::from(samples[3]);
                (
                    ((255 - cyan) * (255 - black) / 255) as u8,
                    ((255 - magenta) * (255 - black) / 255) as u8,
                    ((255 - yellow) * (255 - black) / 255) as u8,
                    255,
                )
            }
            0x54 => {
                let black = u16::from(samples[0]);
                let yellow = u16::from(samples[1]);
                let magenta = u16::from(samples[2]);
                let cyan = u16::from(samples[3]);
                (
                    ((255 - cyan) * (255 - black) / 255) as u8,
                    ((255 - magenta) * (255 - black) / 255) as u8,
                    ((255 - yellow) * (255 - black) / 255) as u8,
                    255,
                )
            }
            _ => return Err(decode_error("sf3", "the SF3 channel layout is unsupported")),
        };
        rgba.extend_from_slice(&[red, green, blue, alpha]);
    }
    rgba_image("sf3", width, height, rgba)
}

fn encode_sf3(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] != 255);
    let channels: u8 = if has_alpha { 0x04 } else { 0x03 };
    let mut header = Vec::with_capacity(14);
    header.extend_from_slice(&width.to_le_bytes());
    header.extend_from_slice(&height.to_le_bytes());
    header.extend_from_slice(&1_u32.to_le_bytes());
    header.push(channels);
    header.push(0x11);
    let mut pixels = Vec::with_capacity((width * height) as usize * if has_alpha { 4 } else { 3 });
    for pixel in rgba.pixels() {
        if has_alpha {
            pixels.extend_from_slice(&pixel.0);
        } else {
            pixels.extend_from_slice(&pixel.0[..3]);
        }
    }
    let mut crc = flate2::Crc::new();
    crc.update(&header);
    crc.update(&pixels);
    let mut output = Vec::with_capacity(16 + header.len() + pixels.len());
    output.extend_from_slice(&[
        0x81, b'S', b'F', b'3', 0x00, 0xE0, 0xD0, 0x0D, 0x0A, 0x0A, 0x03,
    ]);
    output.extend_from_slice(&crc.sum().to_le_bytes());
    output.push(0);
    output.extend_from_slice(&header);
    output.extend_from_slice(&pixels);
    Ok(output)
}

fn decode_pdb(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 78 || &input[60..68] != b"vIMGView" {
        return Err(decode_error("pdb", "not a Palm Database ImageViewer file"));
    }
    let next_record = read_u32_be(input, 72).unwrap_or(0);
    if next_record != 0 {
        return Err(decode_error(
            "pdb",
            "multiple PDB record lists are unsupported",
        ));
    }
    let image_offset = read_i32_be(input, 78)
        .ok_or_else(|| decode_error("pdb", "the PDB record header is truncated"))?
        .max(0) as usize;
    if image_offset + 58 > input.len() {
        return Err(decode_error("pdb", "the PDB image header is truncated"));
    }
    let version = input[image_offset + 32];
    let kind = input[image_offset + 33];
    let width = i32::from(read_i16_be(input, image_offset + 54).unwrap_or(0)).unsigned_abs();
    let height = i32::from(read_i16_be(input, image_offset + 56).unwrap_or(0)).unsigned_abs();
    check_dimensions("pdb", width, height)?;
    let bits_per_pixel = match kind {
        0 => 2,
        2 => 4,
        _ => 1,
    };
    let width_usize = width as usize;
    let height_usize = height as usize;
    let packets = (bits_per_pixel * width_usize).div_ceil(8);
    let length = packets * height_usize;
    let data_start = image_offset + 58;
    let data = input
        .get(data_start..)
        .ok_or_else(|| decode_error("pdb", "the PDB pixel data is truncated"))?;
    let pixels = match version & 0x07 {
        0 => {
            if data.len() < length {
                return Err(decode_error("pdb", "the PDB pixel data is truncated"));
            }
            data[..length].to_vec()
        }
        1 => {
            let mut decoded = Vec::with_capacity(length);
            let mut position = 0;
            while position < data.len() && decoded.len() < length {
                let control = data[position];
                position += 1;
                if control >= 128 {
                    let count = usize::from(control - 128 + 1);
                    let value = *data
                        .get(position)
                        .ok_or_else(|| decode_error("pdb", "the PDB RLE run is truncated"))?;
                    position += 1;
                    for _ in 0..count {
                        decoded.push(value);
                    }
                } else {
                    let count = usize::from(control + 1);
                    let end = position
                        .checked_add(count)
                        .ok_or_else(|| decode_error("pdb", "the PDB RLE literal overflows"))?;
                    let literal = data
                        .get(position..end)
                        .ok_or_else(|| decode_error("pdb", "the PDB RLE literal is truncated"))?;
                    decoded.extend_from_slice(literal);
                    position = end;
                }
            }
            if decoded.len() < length {
                return Err(decode_error("pdb", "the PDB RLE data is too short"));
            }
            decoded.truncate(length);
            decoded
        }
        _ => return Err(decode_error("pdb", "the PDB compression is unsupported")),
    };
    let mut luma = Vec::with_capacity(width_usize * height_usize);
    for y in 0..height_usize {
        let row = &pixels[y * packets..(y + 1) * packets];
        for x in 0..width_usize {
            let value = match bits_per_pixel {
                1 => {
                    let bit = (row[x / 8] >> (7 - (x % 8))) & 1;
                    if bit == 1 {
                        0
                    } else {
                        255
                    }
                }
                2 => {
                    let shift = 6 - 2 * (x % 4);
                    let value = (row[x / 4] >> shift) & 0x03;
                    (3 - value) * 85
                }
                _ => {
                    let shift = 4 - 4 * (x % 2);
                    let value = (row[x / 2] >> shift) & 0x0F;
                    (15 - value) * 17
                }
            };
            luma.push(value);
        }
    }
    luma_image("pdb", width, height, luma)
}

fn encode_pdb(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let luma = image.to_luma8();
    let (width, height) = luma.dimensions();
    if width > 32767 || height > 32767 {
        return Err(encode_error("pdb", "the image is too large for a PDB"));
    }
    let monochrome = luma.pixels().all(|pixel| pixel[0] == 0 || pixel[0] == 255);
    let bits_per_pixel = if monochrome {
        1
    } else {
        let mut levels = [false; 16];
        for pixel in luma.pixels() {
            levels[usize::from(pixel[0] >> 4)] = true;
        }
        if levels.iter().filter(|level| **level).count() <= 4 {
            2
        } else {
            4
        }
    };
    let kind: u8 = match bits_per_pixel {
        1 => 0xFF,
        2 => 0x00,
        _ => 0x02,
    };
    let width_usize = width as usize;
    let height_usize = height as usize;
    let packets = (bits_per_pixel * width_usize).div_ceil(8);
    let mut pixels = vec![0_u8; packets * height_usize];
    for y in 0..height_usize {
        for x in 0..width_usize {
            let value = luma.get_pixel(x as u32, y as u32)[0];
            let index = match bits_per_pixel {
                1 => u8::from(value < 128),
                2 => 3 - ((u16::from(value) * 3 + 127) / 255) as u8,
                _ => 15 - ((u16::from(value) * 15 + 127) / 255) as u8,
            };
            let offset = y * packets;
            match bits_per_pixel {
                1 => pixels[offset + x / 8] |= index << (7 - (x % 8)),
                2 => pixels[offset + x / 4] |= index << (6 - 2 * (x % 4)),
                _ => pixels[offset + x / 2] |= index << (4 - 4 * (x % 2)),
            }
        }
    }
    let image_offset = 78 + 8;
    let mut output = Vec::with_capacity(image_offset + 58 + pixels.len());
    let mut name = [0_u8; 32];
    name[..5].copy_from_slice(b"image");
    output.extend_from_slice(&name);
    output.extend_from_slice(&0_u16.to_be_bytes());
    output.extend_from_slice(&0_u16.to_be_bytes());
    output.extend_from_slice(&[0_u8; 24]);
    output.extend_from_slice(b"vIMG");
    output.extend_from_slice(b"View");
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&1_u16.to_be_bytes());
    output.extend_from_slice(&(image_offset as u32).to_be_bytes());
    output.push(0x40);
    output.extend_from_slice(&[0x6F, 0x80, 0x00]);
    output.extend_from_slice(&name);
    output.push(0);
    output.push(kind);
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&0_u16.to_be_bytes());
    output.extend_from_slice(&0_u16.to_be_bytes());
    output.extend_from_slice(&0_u32.to_be_bytes());
    output.extend_from_slice(&0xFFFF_u16.to_be_bytes());
    output.extend_from_slice(&0xFFFF_u16.to_be_bytes());
    output.extend_from_slice(&(width as i16).to_be_bytes());
    output.extend_from_slice(&(height as i16).to_be_bytes());
    output.extend_from_slice(&pixels);
    Ok(output)
}

fn decode_dpx(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 2048 {
        return Err(decode_error("dpx", "the DPX header is truncated"));
    }
    let big_endian = input.starts_with(b"SDPX");
    let read_u16 = |offset: usize| -> Option<u16> {
        if big_endian {
            read_u16_be(input, offset)
        } else {
            read_u16_le(input, offset)
        }
    };
    let read_u32 = |offset: usize| -> Option<u32> {
        if big_endian {
            read_u32_be(input, offset)
        } else {
            read_u32_le(input, offset)
        }
    };
    let image_offset = read_u32(4).unwrap_or(0) as usize;
    let orientation = read_u16(768).unwrap_or(0);
    let elements = read_u16(770).unwrap_or(0);
    let width = read_u32(772).unwrap_or(0);
    let height = read_u32(776).unwrap_or(0);
    if elements == 0 {
        return Err(decode_error("dpx", "the DPX declares no image elements"));
    }
    check_dimensions("dpx", width, height)?;
    let descriptor = input[800];
    let bit_size = input[803];
    let encoding = read_u16(806).unwrap_or(0);
    let element_offset = read_u32(808).unwrap_or(0) as usize;
    if encoding != 0 {
        return Err(decode_error("dpx", "RLE-compressed DPX is unsupported"));
    }
    let data_offset = if element_offset == 0 || element_offset == u32::MAX as usize {
        image_offset
    } else {
        element_offset
    };
    let width_usize = width as usize;
    let height_usize = height as usize;
    let channels = match descriptor {
        6 => 1,
        50 => 3,
        51 | 52 => 4,
        _ => {
            return Err(decode_error(
                "dpx",
                "the DPX component descriptor is unsupported",
            ))
        }
    };
    let bytes_per_sample = match bit_size {
        8 => 1,
        16 => 2,
        10 if channels == 3 => 4,
        _ => return Err(decode_error("dpx", "the DPX bit depth is unsupported")),
    };
    let row_bytes = width_usize * channels * bytes_per_sample;
    let data = input
        .get(data_offset..data_offset + row_bytes * height_usize)
        .ok_or_else(|| decode_error("dpx", "the DPX pixel data is truncated"))?;
    let mut rgba = Vec::with_capacity(width_usize * height_usize * 4);
    for y in 0..height_usize {
        let row = &data[y * row_bytes..(y + 1) * row_bytes];
        for x in 0..width_usize {
            let pixel =
                &row[x * channels * bytes_per_sample..(x + 1) * channels * bytes_per_sample];
            let sample = |channel: usize| -> u8 {
                match bit_size {
                    8 => pixel[channel],
                    16 => {
                        let bytes = [pixel[channel * 2], pixel[channel * 2 + 1]];
                        let value = if big_endian {
                            u16::from_be_bytes(bytes)
                        } else {
                            u16::from_le_bytes(bytes)
                        };
                        (value >> 8) as u8
                    }
                    _ => {
                        let bytes: [u8; 4] = pixel[0..4].try_into().expect("four bytes");
                        let word = if big_endian {
                            u32::from_be_bytes(bytes)
                        } else {
                            u32::from_le_bytes(bytes)
                        };
                        let shift = match channel {
                            0 => 22,
                            1 => 12,
                            _ => 2,
                        };
                        ((word >> shift) & 0x3FF) as u8 >> 2
                    }
                }
            };
            let (red, green, blue, alpha) = match channels {
                1 => {
                    let gray = sample(0);
                    (gray, gray, gray, 255)
                }
                3 => (sample(0), sample(1), sample(2), 255),
                _ => {
                    if descriptor == 52 {
                        (sample(3), sample(2), sample(1), sample(0))
                    } else {
                        (sample(0), sample(1), sample(2), sample(3))
                    }
                }
            };
            rgba.extend_from_slice(&[red, green, blue, alpha]);
        }
    }
    let image = rgba_image("dpx", width, height, rgba)?;
    Ok(match orientation {
        2 => image.flipv(),
        3 => image.rotate180(),
        _ => image,
    })
}

fn encode_dpx(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] != 255);
    let channels: u32 = if has_alpha { 4 } else { 3 };
    let data_offset = 2048_u32;
    let data_length = width * height * channels;
    let mut output = vec![0_u8; data_offset as usize];
    output[0..4].copy_from_slice(b"SDPX");
    output[4..8].copy_from_slice(&data_offset.to_be_bytes());
    output[8..12].copy_from_slice(b"V2.0");
    output[16..20].copy_from_slice(&(data_offset + data_length).to_be_bytes());
    output[20..24].copy_from_slice(&1_u32.to_be_bytes());
    output[24..28].copy_from_slice(&0x680_u32.to_be_bytes());
    output[28..32].copy_from_slice(&0x180_u32.to_be_bytes());
    output[660..664].copy_from_slice(&u32::MAX.to_be_bytes());
    output[768..770].copy_from_slice(&0_u16.to_be_bytes());
    output[770..772].copy_from_slice(&1_u16.to_be_bytes());
    output[772..776].copy_from_slice(&width.to_be_bytes());
    output[776..780].copy_from_slice(&height.to_be_bytes());
    output[800] = if has_alpha { 51 } else { 50 };
    output[803] = 8;
    output[804..806].copy_from_slice(&0_u16.to_be_bytes());
    output[806..808].copy_from_slice(&0_u16.to_be_bytes());
    output[808..812].copy_from_slice(&data_offset.to_be_bytes());
    for pixel in rgba.pixels() {
        if has_alpha {
            output.extend_from_slice(&pixel.0);
        } else {
            output.extend_from_slice(&pixel.0[..3]);
        }
    }
    Ok(output)
}

fn decode_fits(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut bitpix = 0_i64;
    let mut naxis = 0_i64;
    let mut naxis1 = 0_i64;
    let mut naxis2 = 0_i64;
    let mut naxis3 = 1_i64;
    let mut bzero = 0_f64;
    let mut bscale = 1_f64;
    let mut header_blocks = 0_usize;
    let mut found_end = false;
    let mut offset = 0;
    while offset + 80 <= input.len() {
        let card = &input[offset..offset + 80];
        offset += 80;
        if offset % 2880 == 0 {
            header_blocks = offset / 2880;
        }
        let text = String::from_utf8_lossy(card);
        let key = text[..8].trim();
        if key == "END" {
            found_end = true;
            header_blocks = offset.div_ceil(2880);
            break;
        }
        if text.as_bytes().get(8) != Some(&b'=') {
            continue;
        }
        let value = text[10..].split('/').next().unwrap_or("").trim();
        match key {
            "BITPIX" => bitpix = value.parse().unwrap_or(0),
            "NAXIS" => naxis = value.parse().unwrap_or(0),
            "NAXIS1" => naxis1 = value.parse().unwrap_or(0),
            "NAXIS2" => naxis2 = value.parse().unwrap_or(0),
            "NAXIS3" => naxis3 = value.parse().unwrap_or(1),
            "BZERO" => bzero = value.parse().unwrap_or(0.0),
            "BSCALE" => bscale = value.parse().unwrap_or(1.0),
            _ => {}
        }
    }
    if !found_end || naxis < 2 || naxis1 <= 0 || naxis2 <= 0 {
        return Err(decode_error("fits", "the FITS header is incomplete"));
    }
    let width =
        u32::try_from(naxis1).map_err(|_| decode_error("fits", "the FITS width is invalid"))?;
    let height =
        u32::try_from(naxis2).map_err(|_| decode_error("fits", "the FITS height is invalid"))?;
    let planes = if naxis >= 3 { naxis3.max(1) } else { 1 };
    if !matches!(planes, 1 | 3) {
        return Err(decode_error(
            "fits",
            "only single-plane and RGB FITS images are supported",
        ));
    }
    check_dimensions("fits", width, height)?;
    let sample_bytes = match bitpix {
        8 => 1,
        16 => 2,
        32 | -32 => 4,
        64 | -64 => 8,
        _ => return Err(decode_error("fits", "the FITS BITPIX is unsupported")),
    };
    let data_start = header_blocks * 2880;
    let count = width as usize * height as usize * planes as usize;
    let data = input
        .get(data_start..data_start + count * sample_bytes)
        .ok_or_else(|| decode_error("fits", "the FITS pixel data is truncated"))?;
    let sample = |index: usize| -> u8 {
        let offset = index * sample_bytes;
        let bytes = &data[offset..offset + sample_bytes];
        let value = match bitpix {
            8 => f64::from(bytes[0]),
            16 => f64::from(i16::from_be_bytes([bytes[0], bytes[1]])),
            32 => f64::from(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            64 => i64::from_be_bytes(bytes.try_into().expect("eight bytes")) as f64,
            -32 => f64::from(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
            _ => f64::from_be_bytes(bytes.try_into().expect("eight bytes")),
        };
        let physical = bzero + bscale * value;
        if bitpix < 0 {
            (physical.clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            let max = if bitpix == 8 {
                255.0
            } else {
                (1_u64 << (bitpix as u32)) as f64 - 1.0
            };
            (physical.clamp(0.0, max) * 255.0 / max).round() as u8
        }
    };
    let width_usize = width as usize;
    let height_usize = height as usize;
    let plane_size = width_usize * height_usize;
    let mut rgba = Vec::with_capacity(plane_size * 4);
    for index in 0..plane_size {
        if planes == 1 {
            let gray = sample(index);
            rgba.extend_from_slice(&[gray, gray, gray, 255]);
        } else {
            rgba.extend_from_slice(&[
                sample(index),
                sample(plane_size + index),
                sample(2 * plane_size + index),
                255,
            ]);
        }
    }
    rgba_image("fits", width, height, rgba)
}

fn encode_fits(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let mut cards = Vec::new();
    let mut card = |text: String| {
        let mut bytes = text.into_bytes();
        bytes.resize(80, b' ');
        cards.extend_from_slice(&bytes);
    };
    card("SIMPLE  =                    T".to_owned());
    card("BITPIX  =                    8".to_owned());
    card("NAXIS   =                    3".to_owned());
    card(format!("NAXIS1  = {width:20}"));
    card(format!("NAXIS2  = {height:20}"));
    card("NAXIS3  =                    3".to_owned());
    card("BZERO   =                    0".to_owned());
    card("BSCALE  =                    1".to_owned());
    card("END".to_owned());
    while cards.len() % 2880 != 0 {
        cards.extend_from_slice(&[b' '; 80]);
    }
    let mut output = cards;
    for channel in 0..3 {
        for pixel in rgb.pixels() {
            output.push(pixel[channel]);
        }
    }
    while output.len() % 2880 != 0 {
        output.push(0);
    }
    Ok(output)
}

/// Whether `bytes` are a MuPDF PKM image: a PAM header whose tuple type is
/// CMYK. A plain PAM starts with the same `P7` magic, so the tuple type is
/// what tells them apart.
pub(super) fn is_pkm(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"P7") {
        return false;
    }
    let head = &bytes[..bytes.len().min(512)];
    head.windows(10).any(|window| window == b"TUPLTYPE C")
        && head.windows(4).any(|window| window == b"CMYK")
}

fn pkm_header(input: &[u8]) -> Result<(u32, u32, usize), ConvertError> {
    let end = input
        .windows(7)
        .position(|window| window == b"ENDHDR\n")
        .map(|position| position + 7)
        .ok_or_else(|| decode_error("pkm", "the PKM header has no ENDHDR line"))?;
    let header = std::str::from_utf8(&input[..end])
        .map_err(|_| decode_error("pkm", "the PKM header is not ASCII"))?;
    let mut width = None;
    let mut height = None;
    let mut depth = None;
    let mut maxval = None;
    let mut tuple = None;
    for line in header.lines() {
        let mut parts = line.split_whitespace();
        match parts.next() {
            Some("WIDTH") => width = parts.next().and_then(|value| value.parse().ok()),
            Some("HEIGHT") => height = parts.next().and_then(|value| value.parse().ok()),
            Some("DEPTH") => depth = parts.next().and_then(|value| value.parse().ok()),
            Some("MAXVAL") => maxval = parts.next().and_then(|value| value.parse().ok()),
            Some("TUPLTYPE") => tuple = parts.next().map(str::to_owned),
            _ => {}
        }
    }
    let width: u32 = width.ok_or_else(|| decode_error("pkm", "the PKM header has no WIDTH"))?;
    let height: u32 = height.ok_or_else(|| decode_error("pkm", "the PKM header has no HEIGHT"))?;
    let depth: u32 = depth.ok_or_else(|| decode_error("pkm", "the PKM header has no DEPTH"))?;
    let maxval: u32 = maxval.ok_or_else(|| decode_error("pkm", "the PKM header has no MAXVAL"))?;
    if depth != 4 || maxval != 255 || tuple.as_deref() != Some("CMYK") {
        return Err(decode_error(
            "pkm",
            "the PKM header is not 8-bit CMYK (DEPTH 4, MAXVAL 255, TUPLTYPE CMYK)",
        ));
    }
    Ok((width, height, end))
}

fn decode_pkm(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let (width, height, offset) = pkm_header(input)?;
    check_dimensions("pkm", width, height)?;
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .and_then(|count| count.checked_mul(4))
        .ok_or_else(|| decode_error("pkm", "the PKM dimensions overflow"))?;
    let data = input
        .get(offset..offset + pixels)
        .ok_or_else(|| decode_error("pkm", "the PKM pixel data is truncated"))?;
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for pixel in data.as_chunks::<4>().0 {
        let c = u32::from(pixel[0]);
        let m = u32::from(pixel[1]);
        let y = u32::from(pixel[2]);
        let k = u32::from(pixel[3]);
        rgb.push(((255 - c) * (255 - k) / 255) as u8);
        rgb.push(((255 - m) * (255 - k) / 255) as u8);
        rgb.push(((255 - y) * (255 - k) / 255) as u8);
    }
    rgb_image("pkm", width, height, rgb)
}

fn encode_pkm(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let mut out =
        format!("P7\nWIDTH {width}\nHEIGHT {height}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n")
            .into_bytes();
    out.reserve((width as usize) * (height as usize) * 4);
    for pixel in rgb.pixels() {
        let r = u32::from(pixel[0]);
        let g = u32::from(pixel[1]);
        let b = u32::from(pixel[2]);
        let k = 255 - r.max(g).max(b);
        if k == 255 {
            out.extend_from_slice(&[0, 0, 0, 255]);
        } else {
            let scale = 255 - k;
            let c = (255 - r - k) * 255 / scale;
            let m = (255 - g - k) * 255 / scale;
            let y = (255 - b - k) * 255 / scale;
            out.extend_from_slice(&[c as u8, m as u8, y as u8, k as u8]);
        }
    }
    Ok(out)
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Container formats: Apple icons, Windows cursors and animations, Krita
//! archives, GIMP projects and camera-raw previews.

use super::{
    check_dimensions, decode_error, read_u16_be, read_u16_le, read_u32_be, read_u32_le, rgba_image,
};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use image::DynamicImage;
use std::io::{Cursor, Read};

const PNG_SIGNATURE: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

pub(super) fn decode(
    input: &[u8],
    extension: Option<&str>,
) -> Result<Option<DynamicImage>, ConvertError> {
    if input.starts_with(b"icns") {
        return decode_icns(input).map(Some);
    }
    if input.len() >= 6
        && input[0] == 0
        && input[1] == 0
        && matches!(input[2], 1 | 2)
        && input[3] == 0
        && u16::from_le_bytes([input[4], input[5]]) >= 1
    {
        return decode_cur(input).map(Some);
    }
    if input.len() >= 12 && input.starts_with(b"RIFF") && &input[8..12] == b"ACON" {
        return decode_ani(input).map(Some);
    }
    if input.starts_with(b"gimp xcf ") {
        return decode_xcf(input).map(Some);
    }
    if input.starts_with(b"PK\x03\x04") {
        if extension == Some("kra") {
            return decode_kra(input, false).map(Some);
        }
        if extension == Some("krz") {
            return decode_kra(input, true).map(Some);
        }
    }
    if matches!(extension, Some("dng") | Some("dcr") | Some("sti")) {
        return decode_raw_preview(input, extension.unwrap_or("dng")).map(Some);
    }
    Ok(None)
}

pub(super) fn encode(
    image: &DynamicImage,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    match target {
        OutputFormat::Ani => encode_ani(image, options).map(Some),
        _ => Ok(None),
    }
}

fn decode_icns(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 8 {
        return Err(decode_error("icns", "the ICNS header is truncated"));
    }
    let declared = read_u32_be(input, 4).unwrap_or(0) as usize;
    if declared < 8 {
        return Err(decode_error("icns", "the ICNS length is invalid"));
    }
    let end = declared.min(input.len());
    let mut best: Option<(u32, usize, &[u8])> = None;
    let mut offset = 8;
    while offset + 8 <= end {
        let kind = &input[offset..offset + 4];
        let length = read_u32_be(input, offset + 4).unwrap_or(0) as usize;
        if length < 8 {
            break;
        }
        let chunk_end = offset + length;
        if chunk_end > end {
            break;
        }
        let payload = &input[offset + 8..chunk_end];
        if payload.starts_with(PNG_SIGNATURE) || super::is_jp2(payload) {
            let size = match kind {
                b"icp4" | b"ic11" => 16,
                b"icp5" | b"ic12" => 32,
                b"icp6" => 64,
                b"ic07" => 128,
                b"ic08" | b"ic13" => 256,
                b"ic09" | b"ic14" => 512,
                b"ic10" => 1024,
                _ => 0,
            };
            let better = match best {
                None => true,
                Some((best_size, best_length, _)) => {
                    size > best_size || (size == best_size && payload.len() > best_length)
                }
            };
            if better {
                best = Some((size, payload.len(), payload));
            }
        }
        offset = chunk_end;
    }
    let (_, _, payload) =
        best.ok_or_else(|| decode_error("icns", "the ICNS file has no PNG or JP2 icon payload"))?;
    let image = if payload.starts_with(PNG_SIGNATURE) {
        image::load_from_memory_with_format(payload, image::ImageFormat::Png)
            .map_err(|error| decode_error("icns", error.to_string()))?
    } else {
        let decoded = oxideav_jpeg2000::decode_rgba8(payload)
            .map_err(|error| decode_error("icns", error.to_string()))?;
        DynamicImage::ImageRgba8(
            image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.data)
                .expect("the JP2 decoder returns a full buffer"),
        )
    };
    check_dimensions("icns", image.width(), image.height())?;
    Ok(image)
}

fn decode_cur(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let kind = read_u16_le(input, 2).unwrap_or(0);
    let count = read_u16_le(input, 4).unwrap_or(0) as usize;
    if !matches!(kind, 1 | 2) || count == 0 {
        return Err(decode_error("cur", "the cursor header is invalid"));
    }
    let mut best: Option<(u32, usize, usize)> = None;
    for index in 0..count {
        let base = 6 + index * 16;
        if base + 16 > input.len() {
            break;
        }
        let width = if input[base] == 0 {
            256
        } else {
            u32::from(input[base])
        };
        let height = if input[base + 1] == 0 {
            256
        } else {
            u32::from(input[base + 1])
        };
        let size = read_u32_le(input, base + 8).unwrap_or(0) as usize;
        let offset = read_u32_le(input, base + 12).unwrap_or(0) as usize;
        let area = width * height;
        let better = match best {
            None => true,
            Some((best_area, best_size, _)) => {
                area > best_area || (area == best_area && size > best_size)
            }
        };
        if better {
            best = Some((area, size, offset));
        }
    }
    let (_, size, offset) =
        best.ok_or_else(|| decode_error("cur", "the cursor has no image entries"))?;
    let end = offset
        .checked_add(size)
        .ok_or_else(|| decode_error("cur", "the cursor entry overflows"))?;
    let payload = input
        .get(offset..end)
        .ok_or_else(|| decode_error("cur", "the cursor image data is truncated"))?;
    if payload.starts_with(PNG_SIGNATURE) {
        let image = image::load_from_memory_with_format(payload, image::ImageFormat::Png)
            .map_err(|error| decode_error("cur", error.to_string()))?;
        check_dimensions("cur", image.width(), image.height())?;
        return Ok(image);
    }
    decode_dib(payload)
}

fn decode_dib(payload: &[u8]) -> Result<DynamicImage, ConvertError> {
    if payload.len() < 16 {
        return Err(decode_error("cur", "the bitmap header is truncated"));
    }
    let header_size = read_u32_le(payload, 0).unwrap_or(0) as usize;
    let (width, stored_height, bit_count, palette_offset, palette_entry_size) = if header_size == 12
    {
        let width = i32::from(read_u16_le(payload, 4).unwrap_or(0));
        let height = i32::from(read_u16_le(payload, 6).unwrap_or(0));
        let bit_count = read_u16_le(payload, 10).unwrap_or(0);
        (width, height, bit_count, 12_usize, 3_usize)
    } else if header_size >= 40 && payload.len() >= 40 {
        let width = read_u32_le(payload, 4).unwrap_or(0) as i32;
        let height = read_u32_le(payload, 8).unwrap_or(0) as i32;
        let bit_count = read_u16_le(payload, 14).unwrap_or(0);
        (width, height, bit_count, header_size, 4_usize)
    } else {
        return Err(decode_error("cur", "the bitmap header is unsupported"));
    };
    if width <= 0 || stored_height == 0 {
        return Err(decode_error("cur", "the bitmap dimensions are invalid"));
    }
    let width = width as u32;
    let height = (stored_height.unsigned_abs() / 2).max(1);
    check_dimensions("cur", width, height)?;
    if !matches!(bit_count, 1 | 4 | 8 | 24 | 32) {
        return Err(decode_error("cur", "the bitmap bit depth is unsupported"));
    }
    let palette_entries = if bit_count <= 8 {
        if header_size == 12 {
            1_usize << bit_count
        } else {
            let used = read_u32_le(payload, 32).unwrap_or(0) as usize;
            if used != 0 {
                used
            } else {
                1_usize << bit_count
            }
        }
    } else {
        0
    };
    let palette_end = palette_offset + palette_entries * palette_entry_size;
    let palette = payload
        .get(palette_offset..palette_end)
        .ok_or_else(|| decode_error("cur", "the bitmap palette is truncated"))?;
    let xor_stride = (width as usize * usize::from(bit_count)).div_ceil(32) * 4;
    let xor_start = palette_end;
    let xor_end = xor_start + xor_stride * height as usize;
    let xor = payload
        .get(xor_start..xor_end)
        .ok_or_else(|| decode_error("cur", "the bitmap pixels are truncated"))?;
    let mask_stride = (width as usize).div_ceil(32) * 4;
    let mask = payload.get(xor_end..xor_end + mask_stride * height as usize);
    let mut rgba = vec![0_u8; width as usize * height as usize * 4];
    let mut all_alpha_zero = bit_count == 32;
    for row in 0..height as usize {
        let source_row = height as usize - 1 - row;
        let xor_row = &xor[source_row * xor_stride..(source_row + 1) * xor_stride];
        let mask_row = mask.map(|mask| {
            let start = source_row * mask_stride;
            &mask[start..start + mask_stride]
        });
        for column in 0..width as usize {
            let (red, green, blue, alpha) = match bit_count {
                1 => {
                    let bit = (xor_row[column / 8] >> (7 - (column % 8))) & 1;
                    let value = if bit == 1 { 255 } else { 0 };
                    (value, value, value, 255)
                }
                4 => {
                    let byte = xor_row[column / 2];
                    let index = if column % 2 == 0 {
                        byte >> 4
                    } else {
                        byte & 0x0F
                    };
                    palette_color(palette, palette_entry_size, usize::from(index))
                }
                8 => palette_color(palette, palette_entry_size, usize::from(xor_row[column])),
                24 => {
                    let pixel = &xor_row[column * 3..column * 3 + 3];
                    (pixel[2], pixel[1], pixel[0], 255)
                }
                _ => {
                    let pixel = &xor_row[column * 4..column * 4 + 4];
                    if pixel[3] != 0 {
                        all_alpha_zero = false;
                    }
                    (pixel[2], pixel[1], pixel[0], pixel[3])
                }
            };
            let mut alpha = alpha;
            if let Some(mask_row) = mask_row {
                let bit = (mask_row[column / 8] >> (7 - (column % 8))) & 1;
                if bit == 1 {
                    alpha = 0;
                }
            }
            let index = (row * width as usize + column) * 4;
            rgba[index] = red;
            rgba[index + 1] = green;
            rgba[index + 2] = blue;
            rgba[index + 3] = alpha;
        }
    }
    if all_alpha_zero {
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    rgba_image("cur", width, height, rgba)
}

fn palette_color(palette: &[u8], entry_size: usize, index: usize) -> (u8, u8, u8, u8) {
    let start = index * entry_size;
    match palette.get(start..start + entry_size) {
        Some(entry) if entry_size >= 4 => (entry[2], entry[1], entry[0], 255),
        Some(entry) if entry_size == 3 => (entry[2], entry[1], entry[0], 255),
        _ => (0, 0, 0, 255),
    }
}

fn decode_ani(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    fn find_icon(bytes: &[u8], start: usize, end: usize) -> Option<(usize, usize)> {
        let mut offset = start;
        while offset + 8 <= end {
            let id = &bytes[offset..offset + 4];
            let size = read_u32_le(bytes, offset + 4)? as usize;
            let data_start = offset + 8;
            let data_end = data_start.saturating_add(size).min(end);
            if id == b"icon" {
                return Some((data_start, data_end));
            }
            if id == b"LIST" && data_end >= data_start + 4 {
                if let Some(found) = find_icon(bytes, data_start + 4, data_end) {
                    return Some(found);
                }
            }
            offset = data_start.saturating_add(size).saturating_add(size & 1);
        }
        None
    }
    let (start, end) = find_icon(input, 12, input.len())
        .ok_or_else(|| decode_error("ani", "the ANI file has no icon frame"))?;
    let icon = &input[start..end];
    if icon.len() >= 6 && icon[0] == 0 && icon[1] == 0 && matches!(icon[2], 1 | 2) && icon[3] == 0 {
        decode_cur(icon)
    } else if icon.starts_with(PNG_SIGNATURE) {
        let image = image::load_from_memory_with_format(icon, image::ImageFormat::Png)
            .map_err(|error| decode_error("ani", error.to_string()))?;
        check_dimensions("ani", image.width(), image.height())?;
        Ok(image)
    } else {
        Err(decode_error(
            "ani",
            "the ANI icon frame is not a cursor or PNG",
        ))
    }
}

fn encode_ani(image: &DynamicImage, options: ConversionOptions) -> Result<Vec<u8>, ConvertError> {
    let cur = crate::images::encode_image_with_metadata(
        image.clone(),
        OutputFormat::Cur,
        options,
        &crate::image_metadata::ImageMetadata::default(),
    )?;
    let pad = cur.len() & 1;
    let anih_size = 36_usize;
    let list_size = 4 + 8 + cur.len() + pad;
    let riff_size = 4 + (8 + anih_size) + (8 + list_size);
    let mut output = vec![0_u8; 8 + riff_size];
    output[0..4].copy_from_slice(b"RIFF");
    output[4..8].copy_from_slice(&(riff_size as u32).to_le_bytes());
    output[8..12].copy_from_slice(b"ACON");
    output[12..16].copy_from_slice(b"anih");
    output[16..20].copy_from_slice(&(anih_size as u32).to_le_bytes());
    output[20..24].copy_from_slice(&(anih_size as u32).to_le_bytes());
    output[24..28].copy_from_slice(&1_u32.to_le_bytes());
    output[28..32].copy_from_slice(&1_u32.to_le_bytes());
    output[48..52].copy_from_slice(&11_u32.to_le_bytes());
    output[52..56].copy_from_slice(&1_u32.to_le_bytes());
    output[56..60].copy_from_slice(b"LIST");
    output[60..64].copy_from_slice(&(list_size as u32).to_le_bytes());
    output[64..68].copy_from_slice(b"fram");
    output[68..72].copy_from_slice(b"icon");
    output[72..76].copy_from_slice(&(cur.len() as u32).to_le_bytes());
    output[76..76 + cur.len()].copy_from_slice(&cur);
    Ok(output)
}

fn decode_kra(input: &[u8], preview_only: bool) -> Result<DynamicImage, ConvertError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input))
        .map_err(|error| decode_error("kra", error.to_string()))?;
    let names: &[&str] = if preview_only {
        &["preview.png"]
    } else {
        &["mergedimage.png", "preview.png"]
    };
    for name in names {
        let Ok(mut file) = archive.by_name(name) else {
            continue;
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(|error| decode_error("kra", error.to_string()))?;
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
            .map_err(|error| decode_error("kra", error.to_string()))?;
        check_dimensions("kra", image.width(), image.height())?;
        return Ok(image);
    }
    Err(decode_error(
        "kra",
        "the Krita archive has no mergedimage.png or preview.png",
    ))
}

fn decode_xcf(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let xcf = xcf_rs::data::xcf::Xcf::load(Cursor::new(input))
        .map_err(|error| decode_error("xcf", error.to_string()))?;
    let width = xcf.width();
    let height = xcf.height();
    check_dimensions("xcf", width, height)?;
    if xcf.layers.is_empty() {
        return Err(decode_error("xcf", "the XCF has no layers"));
    }
    let mut canvas = vec![0_u8; width as usize * height as usize * 4];
    for layer in xcf.layers.iter().rev() {
        let layer_width = layer.width as usize;
        let layer_height = layer.height as usize;
        if layer.pixels.pixels.len() < layer_width * layer_height {
            continue;
        }
        for y in 0..layer_height.min(height as usize) {
            for x in 0..layer_width.min(width as usize) {
                let pixel = layer.pixels.pixels[y * layer_width + x].0;
                let source_alpha = f32::from(pixel[3]) / 255.0;
                if source_alpha <= 0.0 {
                    continue;
                }
                let destination = (y * width as usize + x) * 4;
                let destination_alpha = f32::from(canvas[destination + 3]) / 255.0;
                let out_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
                if out_alpha <= 0.0 {
                    continue;
                }
                let blend = |source: u8, destination: u8| -> u8 {
                    let source = f32::from(source) / 255.0;
                    let destination = f32::from(destination) / 255.0;
                    let value = (source * source_alpha
                        + destination * destination_alpha * (1.0 - source_alpha))
                        / out_alpha;
                    (value.clamp(0.0, 1.0) * 255.0).round() as u8
                };
                canvas[destination] = blend(pixel[0], canvas[destination]);
                canvas[destination + 1] = blend(pixel[1], canvas[destination + 1]);
                canvas[destination + 2] = blend(pixel[2], canvas[destination + 2]);
                canvas[destination + 3] = (out_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    rgba_image("xcf", width, height, canvas)
}

struct TiffEntry {
    tag: u16,
    kind: u16,
    count: u32,
    value: [u8; 4],
}

struct TiffDirectory {
    entries: Vec<TiffEntry>,
    next: u64,
}

fn tiff_u16(bytes: &[u8], offset: usize, big: bool) -> Option<u16> {
    if big {
        read_u16_be(bytes, offset)
    } else {
        read_u16_le(bytes, offset)
    }
}

fn tiff_u32(bytes: &[u8], offset: usize, big: bool) -> Option<u32> {
    if big {
        read_u32_be(bytes, offset)
    } else {
        read_u32_le(bytes, offset)
    }
}

fn tiff_u64(bytes: &[u8], offset: usize, big: bool) -> Option<u64> {
    let low = u64::from(tiff_u32(bytes, offset, big)?);
    let high = u64::from(tiff_u32(bytes, offset + 4, big)?);
    Some(if big {
        (low << 32) | high
    } else {
        low | (high << 32)
    })
}

fn tiff_entry_value(entry: &TiffEntry, big: bool) -> Vec<u64> {
    let size = match entry.kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => return Vec::new(),
    };
    let count = entry.count as usize;
    let total = count.saturating_mul(size);
    let mut values = Vec::with_capacity(count);
    if total <= 4 {
        for index in 0..count {
            let offset = index * size;
            let value = match size {
                1 => u64::from(entry.value[offset]),
                2 => {
                    let bytes = [entry.value[offset], entry.value[offset + 1]];
                    u64::from(if big {
                        u16::from_be_bytes(bytes)
                    } else {
                        u16::from_le_bytes(bytes)
                    })
                }
                4 => {
                    let bytes = [
                        entry.value[offset],
                        entry.value[offset + 1],
                        entry.value[offset + 2],
                        entry.value[offset + 3],
                    ];
                    u64::from(if big {
                        u32::from_be_bytes(bytes)
                    } else {
                        u32::from_le_bytes(bytes)
                    })
                }
                _ => 0,
            };
            values.push(value);
        }
    }
    values
}

fn read_tiff_directory(input: &[u8], offset: u64, big: bool) -> Option<TiffDirectory> {
    let offset = usize::try_from(offset).ok()?;
    let count = usize::from(tiff_u16(input, offset, big)?);
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let base = offset + 2 + index * 12;
        let tag = tiff_u16(input, base, big)?;
        let kind = tiff_u16(input, base + 2, big)?;
        let count = tiff_u32(input, base + 4, big)?;
        let value = input.get(base + 8..base + 12)?.try_into().ok()?;
        entries.push(TiffEntry {
            tag,
            kind,
            count,
            value,
        });
    }
    let next = u64::from(tiff_u32(input, offset + 2 + count * 12, big)?);
    Some(TiffDirectory { entries, next })
}

fn tiff_entry_offset(entry: &TiffEntry, big: bool) -> Option<u64> {
    let size = match entry.kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        _ => 8,
    };
    let total = (entry.count as usize).checked_mul(size)?;
    if total <= 4 {
        return None;
    }
    let bytes: [u8; 4] = entry.value;
    Some(u64::from(if big {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    }))
}

fn tiff_entry_values(input: &[u8], entry: &TiffEntry, big: bool) -> Vec<u64> {
    let inline = tiff_entry_value(entry, big);
    if !inline.is_empty() || entry.count == 0 {
        return inline;
    }
    let Some(offset) = tiff_entry_offset(entry, big) else {
        return Vec::new();
    };
    let Ok(offset) = usize::try_from(offset) else {
        return Vec::new();
    };
    let size = match entry.kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => return Vec::new(),
    };
    let mut values = Vec::with_capacity(entry.count as usize);
    for index in 0..entry.count as usize {
        let base = offset + index * size;
        let value = match size {
            1 => input.get(base).copied().map(u64::from),
            2 => tiff_u16(input, base, big).map(u64::from),
            4 => tiff_u32(input, base, big).map(u64::from),
            _ => tiff_u64(input, base, big),
        };
        let Some(value) = value else {
            break;
        };
        values.push(value);
    }
    values
}

fn decode_raw_preview(input: &[u8], format: &str) -> Result<DynamicImage, ConvertError> {
    if input.len() < 8 {
        return Err(decode_error(format, "the TIFF header is truncated"));
    }
    let big = match &input[0..2] {
        b"II" => false,
        b"MM" => true,
        _ => return Err(decode_error(format, "not a TIFF-based raw file")),
    };
    let magic = tiff_u16(input, 2, big).unwrap_or(0);
    if magic != 42 {
        return decode_tiff_fallback(input, format);
    }
    let first = u64::from(tiff_u32(input, 4, big).unwrap_or(0));
    let mut candidates: Vec<(u64, u64, u64)> = Vec::new();
    let mut pending = vec![first];
    let mut visited = 0;
    while let Some(offset) = pending.pop() {
        if offset == 0 || visited > 64 {
            continue;
        }
        visited += 1;
        let Some(directory) = read_tiff_directory(input, offset, big) else {
            continue;
        };
        let mut width = 0_u64;
        let mut height = 0_u64;
        let mut compression = 1_u64;
        let mut jpeg_offset = None;
        let mut jpeg_length = None;
        let mut strip_offsets: Vec<u64> = Vec::new();
        let mut strip_counts: Vec<u64> = Vec::new();
        for entry in &directory.entries {
            match entry.tag {
                256 => {
                    width = tiff_entry_values(input, entry, big)
                        .first()
                        .copied()
                        .unwrap_or(0)
                }
                257 => {
                    height = tiff_entry_values(input, entry, big)
                        .first()
                        .copied()
                        .unwrap_or(0)
                }
                259 => {
                    compression = tiff_entry_values(input, entry, big)
                        .first()
                        .copied()
                        .unwrap_or(1)
                }
                273 => strip_offsets = tiff_entry_values(input, entry, big),
                279 => strip_counts = tiff_entry_values(input, entry, big),
                330 => {
                    for sub in tiff_entry_values(input, entry, big) {
                        pending.push(sub);
                    }
                }
                513 => {
                    jpeg_offset = tiff_entry_values(input, entry, big).first().copied();
                }
                514 => {
                    jpeg_length = tiff_entry_values(input, entry, big).first().copied();
                }
                _ => {}
            }
        }
        if let (Some(offset), Some(length)) = (jpeg_offset, jpeg_length) {
            if length > 0 {
                candidates.push((width * height, offset, length));
            }
        } else if matches!(compression, 6 | 7) && !strip_offsets.is_empty() {
            let length: u64 = strip_counts.iter().sum();
            if length > 0 {
                candidates.push((width * height, strip_offsets[0], length));
            }
        }
        if directory.next != 0 {
            pending.push(directory.next);
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(b.2.cmp(&a.2)));
    for (_, offset, length) in candidates {
        let Ok(offset) = usize::try_from(offset) else {
            continue;
        };
        let Ok(length) = usize::try_from(length) else {
            continue;
        };
        let Some(data) = input.get(offset..offset.saturating_add(length)) else {
            continue;
        };
        if let Ok(image) = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg) {
            check_dimensions(format, image.width(), image.height())?;
            return Ok(image);
        }
    }
    decode_tiff_fallback(input, format)
}

fn decode_tiff_fallback(input: &[u8], format: &str) -> Result<DynamicImage, ConvertError> {
    let image = image::load_from_memory_with_format(input, image::ImageFormat::Tiff)
        .map_err(|error| decode_error(format, error.to_string()))?;
    check_dimensions(format, image.width(), image.height())?;
    Ok(image)
}

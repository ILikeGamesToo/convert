// SPDX-License-Identifier: GPL-2.0-or-later

//! Valve Texture Format (`.vtf`) decoding.
//!
//! Ports the website's `vtf` handler: the header names the image format,
//! dimensions, frame count, mipmap count and flags; the high-resolution image
//! is located after the low-resolution thumbnail and any resource directory.
//! Uncompressed pixel layouts and the DXT1/DXT3/DXT5/ATI1N/ATI2N block
//! formats are decoded to RGBA8.

use super::{check_dimensions, decode_error, read_u16_le, read_u32_le, rgba_image};
use crate::error::ConvertError;
use image::DynamicImage;

const TEXTUREFLAGS_ENVMAP: u32 = 0x0000_4000;
const RESOURCE_HIGH_RES_IMAGE: u8 = 0x30;

const FORMAT_RGBA8888: i32 = 0;
const FORMAT_ABGR8888: i32 = 1;
const FORMAT_RGB888: i32 = 2;
const FORMAT_BGR888: i32 = 3;
const FORMAT_RGB565: i32 = 4;
const FORMAT_I8: i32 = 5;
const FORMAT_IA88: i32 = 6;
const FORMAT_A8: i32 = 8;
const FORMAT_RGB888_BLUESCREEN: i32 = 9;
const FORMAT_BGR888_BLUESCREEN: i32 = 10;
const FORMAT_ARGB8888: i32 = 11;
const FORMAT_BGRA8888: i32 = 12;
const FORMAT_DXT1: i32 = 13;
const FORMAT_DXT3: i32 = 14;
const FORMAT_DXT5: i32 = 15;
const FORMAT_BGRX8888: i32 = 16;
const FORMAT_BGR565: i32 = 17;
const FORMAT_BGRX5551: i32 = 18;
const FORMAT_BGRA4444: i32 = 19;
const FORMAT_DXT1_ONEBITALPHA: i32 = 20;
const FORMAT_BGRA5551: i32 = 21;
const FORMAT_UV88: i32 = 22;
const FORMAT_UVWQ8888: i32 = 23;
const FORMAT_UVLX8888: i32 = 26;
const FORMAT_ATI2N: i32 = 37;
const FORMAT_ATI1N: i32 = 38;
const FORMAT_RGBA1010102: i32 = 39;
const FORMAT_BGRA1010102: i32 = 40;
const FORMAT_LINEAR_BGRX8888: i32 = 45;
const FORMAT_LINEAR_RGBA8888: i32 = 46;

struct Header {
    version_major: u32,
    version_minor: u32,
    header_size: usize,
    width: u32,
    height: u32,
    flags: u32,
    frames: u32,
    first_frame: u32,
    image_format: i32,
    mipmap_count: u32,
    low_res_format: i32,
    low_res_width: u32,
    low_res_height: u32,
    depth: u32,
    resource_count: u32,
}

fn version_at_least(header: &Header, major: u32, minor: u32) -> bool {
    header.version_major > major || (header.version_major == major && header.version_minor >= minor)
}

fn parse_header(bytes: &[u8]) -> Result<Header, ConvertError> {
    if bytes.len() < 64 {
        return Err(decode_error(
            "vtf",
            format!("input is too small for a VTF file: {} bytes", bytes.len()),
        ));
    }
    if &bytes[0..4] != b"VTF\0" {
        return Err(decode_error("vtf", "invalid VTF signature"));
    }
    let header_size = read_u32_le(bytes, 12).unwrap_or(0) as usize;
    if header_size < 64 || header_size > bytes.len() {
        return Err(decode_error(
            "vtf",
            format!("invalid VTF header size: {header_size}"),
        ));
    }
    let width = u32::from(read_u16_le(bytes, 16).unwrap_or(0));
    let height = u32::from(read_u16_le(bytes, 18).unwrap_or(0));
    if width == 0 || height == 0 {
        return Err(decode_error(
            "vtf",
            format!("invalid VTF image dimensions: {width}x{height}"),
        ));
    }
    let version_major = read_u32_le(bytes, 4).unwrap_or(0);
    let version_minor = read_u32_le(bytes, 8).unwrap_or(0);
    let mut depth = 1;
    if (version_major > 7 || (version_major == 7 && version_minor >= 2)) && bytes.len() >= 65 {
        depth = u32::from(read_u16_le(bytes, 63).unwrap_or(0)).max(1);
    }
    let mut resource_count = 0;
    if (version_major > 7 || (version_major == 7 && version_minor >= 3)) && bytes.len() >= 72 {
        resource_count = read_u32_le(bytes, 68).unwrap_or(0);
        if resource_count > 4096 {
            resource_count = 0;
        }
    }
    let image_format = read_u32_le(bytes, 52).unwrap_or(0) as i32;
    let low_res_format = read_u32_le(bytes, 57).unwrap_or(0) as i32;
    Ok(Header {
        version_major,
        version_minor,
        header_size,
        width,
        height,
        flags: read_u32_le(bytes, 20).unwrap_or(0),
        frames: u32::from(read_u16_le(bytes, 24).unwrap_or(0)).max(1),
        first_frame: u32::from(read_u16_le(bytes, 26).unwrap_or(0)),
        image_format,
        mipmap_count: u32::from(bytes[56]).max(1),
        low_res_format,
        low_res_width: u32::from(bytes[61]),
        low_res_height: u32::from(bytes[62]),
        depth,
        resource_count,
    })
}

fn bytes_per_pixel(format: i32) -> Option<usize> {
    match format {
        FORMAT_RGBA8888
        | FORMAT_ABGR8888
        | FORMAT_ARGB8888
        | FORMAT_BGRA8888
        | FORMAT_BGRX8888
        | FORMAT_UVWQ8888
        | FORMAT_UVLX8888
        | FORMAT_RGBA1010102
        | FORMAT_BGRA1010102
        | FORMAT_LINEAR_BGRX8888
        | FORMAT_LINEAR_RGBA8888 => Some(4),
        FORMAT_RGB888 | FORMAT_BGR888 | FORMAT_RGB888_BLUESCREEN | FORMAT_BGR888_BLUESCREEN => {
            Some(3)
        }
        FORMAT_RGB565 | FORMAT_BGR565 | FORMAT_BGRX5551 | FORMAT_BGRA4444 | FORMAT_BGRA5551
        | FORMAT_IA88 | FORMAT_UV88 => Some(2),
        FORMAT_I8 | FORMAT_A8 => Some(1),
        _ => None,
    }
}

fn image_data_size(format: i32, width: u32, height: u32) -> Result<usize, ConvertError> {
    if matches!(format, FORMAT_DXT1 | FORMAT_DXT1_ONEBITALPHA | FORMAT_ATI1N) {
        let blocks_wide = width.div_ceil(4).max(1) as usize;
        let blocks_high = height.div_ceil(4).max(1) as usize;
        return Ok(blocks_wide * blocks_high * 8);
    }
    if matches!(format, FORMAT_DXT3 | FORMAT_DXT5 | FORMAT_ATI2N) {
        let blocks_wide = width.div_ceil(4).max(1) as usize;
        let blocks_high = height.div_ceil(4).max(1) as usize;
        return Ok(blocks_wide * blocks_high * 16);
    }
    let bpp = bytes_per_pixel(format)
        .ok_or_else(|| decode_error("vtf", format!("unsupported VTF image format: {format}")))?;
    Ok(width as usize * height as usize * bpp)
}

fn low_res_size(header: &Header) -> Result<usize, ConvertError> {
    if header.low_res_format == -1 || header.low_res_width == 0 || header.low_res_height == 0 {
        return Ok(0);
    }
    image_data_size(
        header.low_res_format,
        header.low_res_width,
        header.low_res_height,
    )
}

fn find_high_res_offset(bytes: &[u8], header: &Header) -> Result<usize, ConvertError> {
    let fallback = header.header_size + low_res_size(header)?;
    if !version_at_least(header, 7, 3) || header.resource_count == 0 {
        return Ok(fallback);
    }
    let count = header.resource_count as usize;
    let mut starts = vec![
        80usize,
        header.header_size.saturating_sub(count * 8),
        header.header_size,
    ];
    starts.sort_unstable();
    starts.dedup();
    for start in starts {
        if start + count * 8 > bytes.len() {
            continue;
        }
        for index in 0..count {
            let entry = start + index * 8;
            if bytes[entry] == RESOURCE_HIGH_RES_IMAGE
                && bytes[entry + 1] == 0
                && bytes[entry + 2] == 0
            {
                let offset = read_u32_le(bytes, entry + 4).unwrap_or(0) as usize;
                if offset < bytes.len() {
                    return Ok(offset);
                }
            }
        }
    }
    Ok(fallback)
}

fn unpack565(value: u16) -> [u8; 3] {
    let r = (((u32::from(value) >> 11) & 0x1f) * 255 + 15) / 31;
    let g = (((u32::from(value) >> 5) & 0x3f) * 255 + 31) / 63;
    let b = ((u32::from(value) & 0x1f) * 255 + 15) / 31;
    [r as u8, g as u8, b as u8]
}

fn scale_bits(value: u32, max: u32) -> u8 {
    ((value * 255 + max / 2) / max) as u8
}

fn write_pixel(out: &mut [u8], width: usize, x: usize, y: usize, rgba: [u8; 4]) {
    let index = (y * width + x) * 4;
    if index + 3 < out.len() {
        out[index..index + 4].copy_from_slice(&rgba);
    }
}

fn decode_dxt1(data: &[u8], width: usize, height: usize, one_bit_alpha: bool) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let blocks_wide = width.div_ceil(4).max(1);
    let blocks_high = height.div_ceil(4).max(1);
    for by in 0..blocks_high {
        for bx in 0..blocks_wide {
            let offset = (by * blocks_wide + bx) * 8;
            let Some(block) = data.get(offset..offset + 8) else {
                continue;
            };
            let color0 = u16::from_le_bytes([block[0], block[1]]);
            let color1 = u16::from_le_bytes([block[2], block[3]]);
            let selectors = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
            let c0 = unpack565(color0);
            let c1 = unpack565(color1);
            let mut palette = [[0u8; 4]; 4];
            palette[0] = [c0[0], c0[1], c0[2], 255];
            palette[1] = [c1[0], c1[1], c1[2], 255];
            if color0 <= color1 {
                palette[2] = [
                    ((u16::from(c0[0]) + u16::from(c1[0])) / 2) as u8,
                    ((u16::from(c0[1]) + u16::from(c1[1])) / 2) as u8,
                    ((u16::from(c0[2]) + u16::from(c1[2])) / 2) as u8,
                    255,
                ];
                palette[3] = [0, 0, 0, if one_bit_alpha { 0 } else { 255 }];
            } else {
                palette[2] = [
                    ((2 * u16::from(c0[0]) + u16::from(c1[0])) / 3) as u8,
                    ((2 * u16::from(c0[1]) + u16::from(c1[1])) / 3) as u8,
                    ((2 * u16::from(c0[2]) + u16::from(c1[2])) / 3) as u8,
                    255,
                ];
                palette[3] = [
                    ((u16::from(c0[0]) + 2 * u16::from(c1[0])) / 3) as u8,
                    ((u16::from(c0[1]) + 2 * u16::from(c1[1])) / 3) as u8,
                    ((u16::from(c0[2]) + 2 * u16::from(c1[2])) / 3) as u8,
                    255,
                ];
            }
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let index = (selectors >> (2 * (py * 4 + px))) & 0x3;
                    write_pixel(&mut out, width, x, y, palette[index as usize]);
                }
            }
        }
    }
    out
}

fn dxt_color_block(block: &[u8]) -> [[u8; 3]; 4] {
    let color0 = u16::from_le_bytes([block[0], block[1]]);
    let color1 = u16::from_le_bytes([block[2], block[3]]);
    let c0 = unpack565(color0);
    let c1 = unpack565(color1);
    [
        c0,
        c1,
        [
            ((2 * u16::from(c0[0]) + u16::from(c1[0])) / 3) as u8,
            ((2 * u16::from(c0[1]) + u16::from(c1[1])) / 3) as u8,
            ((2 * u16::from(c0[2]) + u16::from(c1[2])) / 3) as u8,
        ],
        [
            ((u16::from(c0[0]) + 2 * u16::from(c1[0])) / 3) as u8,
            ((u16::from(c0[1]) + 2 * u16::from(c1[1])) / 3) as u8,
            ((u16::from(c0[2]) + 2 * u16::from(c1[2])) / 3) as u8,
        ],
    ]
}

fn decode_dxt3(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let blocks_wide = width.div_ceil(4).max(1);
    let blocks_high = height.div_ceil(4).max(1);
    for by in 0..blocks_high {
        for bx in 0..blocks_wide {
            let offset = (by * blocks_wide + bx) * 16;
            let Some(block) = data.get(offset..offset + 16) else {
                continue;
            };
            let colors = dxt_color_block(&block[8..16]);
            let selectors = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let pixel = py * 4 + px;
                    let alpha_byte = block[pixel >> 1];
                    let alpha_nibble = if pixel & 1 == 0 {
                        alpha_byte & 0x0f
                    } else {
                        alpha_byte >> 4
                    };
                    let selector = ((selectors >> (2 * pixel)) & 0x3) as usize;
                    let color = colors[selector];
                    write_pixel(
                        &mut out,
                        width,
                        x,
                        y,
                        [color[0], color[1], color[2], alpha_nibble * 17],
                    );
                }
            }
        }
    }
    out
}

fn dxt5_alpha_block(block: &[u8]) -> [u8; 16] {
    let alpha0 = block[0];
    let alpha1 = block[1];
    let mut table = [0u8; 8];
    table[0] = alpha0;
    table[1] = alpha1;
    if alpha0 > alpha1 {
        for (index, slot) in table.iter_mut().enumerate().skip(2) {
            let weight = 8 - index;
            *slot = ((u16::from(alpha0) * weight as u16 + u16::from(alpha1) * (index as u16 - 1))
                / 7) as u8;
        }
    } else {
        table[2] = ((4 * u16::from(alpha0) + u16::from(alpha1)) / 5) as u8;
        table[3] = ((3 * u16::from(alpha0) + 2 * u16::from(alpha1)) / 5) as u8;
        table[4] = ((2 * u16::from(alpha0) + 3 * u16::from(alpha1)) / 5) as u8;
        table[5] = ((u16::from(alpha0) + 4 * u16::from(alpha1)) / 5) as u8;
        table[6] = 0;
        table[7] = 255;
    }
    let mut bits: u64 = 0;
    for index in 0..6 {
        bits |= u64::from(block[2 + index]) << (8 * index);
    }
    let mut out = [0u8; 16];
    for (index, value) in out.iter_mut().enumerate() {
        *value = table[((bits >> (3 * index)) & 0x7) as usize];
    }
    out
}

fn decode_dxt5(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let blocks_wide = width.div_ceil(4).max(1);
    let blocks_high = height.div_ceil(4).max(1);
    for by in 0..blocks_high {
        for bx in 0..blocks_wide {
            let offset = (by * blocks_wide + bx) * 16;
            let Some(block) = data.get(offset..offset + 16) else {
                continue;
            };
            let alpha = dxt5_alpha_block(&block[0..8]);
            let colors = dxt_color_block(&block[8..16]);
            let selectors = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let pixel = py * 4 + px;
                    let selector = ((selectors >> (2 * pixel)) & 0x3) as usize;
                    let color = colors[selector];
                    write_pixel(
                        &mut out,
                        width,
                        x,
                        y,
                        [color[0], color[1], color[2], alpha[pixel]],
                    );
                }
            }
        }
    }
    out
}

fn decode_ati1n(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let blocks_wide = width.div_ceil(4).max(1);
    let blocks_high = height.div_ceil(4).max(1);
    for by in 0..blocks_high {
        for bx in 0..blocks_wide {
            let offset = (by * blocks_wide + bx) * 8;
            let Some(block) = data.get(offset..offset + 8) else {
                continue;
            };
            let red = dxt5_alpha_block(block);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let value = red[py * 4 + px];
                    write_pixel(&mut out, width, x, y, [value, value, value, 255]);
                }
            }
        }
    }
    out
}

fn decode_ati2n(data: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let blocks_wide = width.div_ceil(4).max(1);
    let blocks_high = height.div_ceil(4).max(1);
    for by in 0..blocks_high {
        for bx in 0..blocks_wide {
            let offset = (by * blocks_wide + bx) * 16;
            let Some(block) = data.get(offset..offset + 16) else {
                continue;
            };
            let red = dxt5_alpha_block(&block[0..8]);
            let green = dxt5_alpha_block(&block[8..16]);
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x >= width || y >= height {
                        continue;
                    }
                    let pixel = py * 4 + px;
                    write_pixel(&mut out, width, x, y, [red[pixel], green[pixel], 255, 255]);
                }
            }
        }
    }
    out
}

fn decode_uncompressed(
    data: &[u8],
    width: usize,
    height: usize,
    format: i32,
) -> Result<Vec<u8>, ConvertError> {
    let mut out = vec![0u8; width * height * 4];
    let pixel_count = width * height;
    for index in 0..pixel_count {
        let p4 = index * 4;
        let p3 = index * 3;
        let p2 = index * 2;
        let pixel = match format {
            FORMAT_RGBA8888 | FORMAT_LINEAR_RGBA8888 => {
                [data[p4], data[p4 + 1], data[p4 + 2], data[p4 + 3]]
            }
            FORMAT_ABGR8888 => [data[p4 + 3], data[p4 + 2], data[p4 + 1], data[p4]],
            FORMAT_ARGB8888 => [data[p4 + 1], data[p4 + 2], data[p4 + 3], data[p4]],
            FORMAT_BGRA8888 => [data[p4 + 2], data[p4 + 1], data[p4], data[p4 + 3]],
            FORMAT_BGRX8888 | FORMAT_LINEAR_BGRX8888 => [data[p4 + 2], data[p4 + 1], data[p4], 255],
            FORMAT_RGB888 => [data[p3], data[p3 + 1], data[p3 + 2], 255],
            FORMAT_BGR888 => [data[p3 + 2], data[p3 + 1], data[p3], 255],
            FORMAT_RGB888_BLUESCREEN => {
                let (r, g, b) = (data[p3], data[p3 + 1], data[p3 + 2]);
                [r, g, b, if r == 0 && g == 0 && b == 255 { 0 } else { 255 }]
            }
            FORMAT_BGR888_BLUESCREEN => {
                let (r, g, b) = (data[p3 + 2], data[p3 + 1], data[p3]);
                [r, g, b, if r == 0 && g == 0 && b == 255 { 0 } else { 255 }]
            }
            FORMAT_RGB565 => {
                let packed = u16::from_le_bytes([data[p2], data[p2 + 1]]);
                [
                    scale_bits(u32::from(packed) & 0x1f, 31),
                    scale_bits((u32::from(packed) >> 5) & 0x3f, 63),
                    scale_bits((u32::from(packed) >> 11) & 0x1f, 31),
                    255,
                ]
            }
            FORMAT_BGR565 => {
                let packed = u16::from_le_bytes([data[p2], data[p2 + 1]]);
                [
                    scale_bits((u32::from(packed) >> 11) & 0x1f, 31),
                    scale_bits((u32::from(packed) >> 5) & 0x3f, 63),
                    scale_bits(u32::from(packed) & 0x1f, 31),
                    255,
                ]
            }
            FORMAT_BGRX5551 | FORMAT_BGRA5551 => {
                let packed = u16::from_le_bytes([data[p2], data[p2 + 1]]);
                [
                    scale_bits((u32::from(packed) >> 10) & 0x1f, 31),
                    scale_bits((u32::from(packed) >> 5) & 0x1f, 31),
                    scale_bits(u32::from(packed) & 0x1f, 31),
                    if format == FORMAT_BGRA5551 && packed & 0x8000 != 0 {
                        255
                    } else {
                        0
                    },
                ]
            }
            FORMAT_BGRA4444 => {
                let packed = u16::from_le_bytes([data[p2], data[p2 + 1]]);
                [
                    ((packed >> 8) & 0x0f) as u8 * 17,
                    ((packed >> 4) & 0x0f) as u8 * 17,
                    (packed & 0x0f) as u8 * 17,
                    ((packed >> 12) & 0x0f) as u8 * 17,
                ]
            }
            FORMAT_I8 => {
                let value = data[index];
                [value, value, value, 255]
            }
            FORMAT_A8 => [255, 255, 255, data[index]],
            FORMAT_IA88 => {
                let intensity = data[p2];
                [intensity, intensity, intensity, data[p2 + 1]]
            }
            FORMAT_UV88 => [data[p2], data[p2 + 1], 255, 255],
            FORMAT_UVWQ8888 => [data[p4], data[p4 + 1], data[p4 + 2], data[p4 + 3]],
            FORMAT_UVLX8888 => [data[p4], data[p4 + 1], data[p4 + 2], 255],
            FORMAT_RGBA1010102 => {
                let packed =
                    u32::from_le_bytes([data[p4], data[p4 + 1], data[p4 + 2], data[p4 + 3]]);
                [
                    ((packed & 0x3ff) * 255 / 1023) as u8,
                    (((packed >> 10) & 0x3ff) * 255 / 1023) as u8,
                    (((packed >> 20) & 0x3ff) * 255 / 1023) as u8,
                    (((packed >> 30) & 0x3) * 85) as u8,
                ]
            }
            FORMAT_BGRA1010102 => {
                let packed =
                    u32::from_le_bytes([data[p4], data[p4 + 1], data[p4 + 2], data[p4 + 3]]);
                [
                    (((packed >> 20) & 0x3ff) * 255 / 1023) as u8,
                    (((packed >> 10) & 0x3ff) * 255 / 1023) as u8,
                    ((packed & 0x3ff) * 255 / 1023) as u8,
                    (((packed >> 30) & 0x3) * 85) as u8,
                ]
            }
            other => {
                return Err(decode_error(
                    "vtf",
                    format!("unsupported VTF image format: {other}"),
                ))
            }
        };
        out[p4..p4 + 4].copy_from_slice(&pixel);
    }
    Ok(out)
}

fn decode_surface(
    data: &[u8],
    width: usize,
    height: usize,
    format: i32,
) -> Result<Vec<u8>, ConvertError> {
    match format {
        FORMAT_DXT1 => Ok(decode_dxt1(data, width, height, false)),
        FORMAT_DXT1_ONEBITALPHA => Ok(decode_dxt1(data, width, height, true)),
        FORMAT_DXT3 => Ok(decode_dxt3(data, width, height)),
        FORMAT_DXT5 => Ok(decode_dxt5(data, width, height)),
        FORMAT_ATI1N => Ok(decode_ati1n(data, width, height)),
        FORMAT_ATI2N => Ok(decode_ati2n(data, width, height)),
        _ => decode_uncompressed(data, width, height, format),
    }
}

pub(super) fn decode(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let header = parse_header(input)?;
    check_dimensions("vtf", header.width, header.height)?;
    let high_res_offset = find_high_res_offset(input, &header)?;
    let faces = if header.flags & TEXTUREFLAGS_ENVMAP != 0 {
        6
    } else {
        1
    };
    let top_depth = header.depth.max(1);
    let frame_index = if header.first_frame >= header.frames || header.first_frame == 0xffff {
        0
    } else {
        header.first_frame
    };
    let top_image_size = image_data_size(header.image_format, header.width, header.height)?;
    let mut prefix_bytes_small_to_large = 0usize;
    for level in (1..header.mipmap_count).rev() {
        let mip_width = (header.width >> level).max(1);
        let mip_height = (header.height >> level).max(1);
        let mip_depth = (header.depth >> level).max(1);
        let mip_image_size = image_data_size(header.image_format, mip_width, mip_height)?;
        prefix_bytes_small_to_large = prefix_bytes_small_to_large
            .checked_add(
                mip_image_size
                    .checked_mul(header.frames as usize)
                    .and_then(|value| value.checked_mul(faces))
                    .and_then(|value| value.checked_mul(mip_depth as usize))
                    .ok_or_else(|| decode_error("vtf", "the VTF mipmap sizes overflow"))?,
            )
            .ok_or_else(|| decode_error("vtf", "the VTF mipmap sizes overflow"))?;
    }
    let image_index = frame_index as usize * faces * top_depth as usize;
    let frame_offset = image_index.checked_mul(top_image_size);
    let candidates = [
        frame_offset.and_then(|offset| {
            high_res_offset
                .checked_add(prefix_bytes_small_to_large)
                .and_then(|value| value.checked_add(offset))
        }),
        frame_offset.and_then(|offset| high_res_offset.checked_add(offset)),
    ];
    let chosen = candidates
        .into_iter()
        .flatten()
        .find(|offset| {
            offset
                .checked_add(top_image_size)
                .is_some_and(|end| end <= input.len())
        })
        .ok_or_else(|| decode_error("vtf", "VTF image data is truncated"))?;
    let surface = &input[chosen..chosen + top_image_size];
    let pixels = decode_surface(
        surface,
        header.width as usize,
        header.height as usize,
        header.image_format,
    )?;
    rgba_image("vtf", header.width, header.height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vtf_rgba(width: u16, height: u16, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0u8; 80];
        bytes[0..4].copy_from_slice(b"VTF\0");
        bytes[4..8].copy_from_slice(&7u32.to_le_bytes());
        bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
        bytes[12..16].copy_from_slice(&80u32.to_le_bytes());
        bytes[16..18].copy_from_slice(&width.to_le_bytes());
        bytes[18..20].copy_from_slice(&height.to_le_bytes());
        bytes[24..26].copy_from_slice(&1u16.to_le_bytes());
        bytes[52..56].copy_from_slice(&0i32.to_le_bytes());
        bytes[56] = 1;
        bytes[57..61].copy_from_slice(&(-1i32).to_le_bytes());
        bytes.extend_from_slice(pixels);
        bytes
    }

    #[test]
    fn decodes_uncompressed_rgba() {
        let pixels = [
            255u8, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 10, 20, 30, 40,
        ];
        let bytes = vtf_rgba(2, 2, &pixels);
        let image = decode(&bytes).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
        assert_eq!(image.to_rgba8().into_raw(), pixels);
    }

    #[test]
    fn rejects_a_bad_signature() {
        assert!(decode(b"not a vtf file").is_err());
    }
}

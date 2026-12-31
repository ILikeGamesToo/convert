// SPDX-License-Identifier: GPL-2.0-or-later

//! GoldSrc (Half-Life, Counter-Strike 1.6) textures: an uncompressed 8-bit
//! indexed BMP scaled to at most 512 px with both sides a multiple of 16.
//! Palette index 255 is the transparent hole, stored as pure blue; real pure
//! blue is stored one step darker so Wally does not turn it into a hole.

use crate::error::ConvertError;
use image::DynamicImage;
use std::collections::HashMap;

const SIZE_STEP: u32 = 16;
const MAX_SIZE: u32 = 512;
const TRANSPARENT_INDEX: usize = 255;
const TRANSPARENT_COLOR: [u8; 3] = [0, 0, 255];
const OPAQUE_BLUE: [u8; 3] = [0, 0, 254];
const ALPHA_THRESHOLD: u8 = 128;

#[derive(Clone, Copy)]
struct ColorCount {
    color: [u8; 3],
    count: u32,
}

fn fit_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (f64::from(MAX_SIZE) / f64::from(width.max(height))).min(1.0);
    let snap = |side: u32| -> u32 {
        let scaled = (f64::from(side) * scale) / f64::from(SIZE_STEP);
        ((scaled.round() as u32).max(1)) * SIZE_STEP
    };
    (snap(width), snap(height))
}

fn widest_channel(colors: &[ColorCount]) -> (usize, i32) {
    let mut channel = 0;
    let mut range = -1i32;
    for candidate in 0..3 {
        let mut min = 255u8;
        let mut max = 0u8;
        for entry in colors {
            min = min.min(entry.color[candidate]);
            max = max.max(entry.color[candidate]);
        }
        let span = i32::from(max) - i32::from(min);
        if span > range {
            channel = candidate;
            range = span;
        }
    }
    (channel, range)
}

fn split_at_median(colors: &[ColorCount], channel: usize) -> (Vec<ColorCount>, Vec<ColorCount>) {
    let mut sorted = colors.to_vec();
    sorted.sort_by_key(|entry| entry.color[channel]);
    let half = sorted
        .iter()
        .map(|entry| f64::from(entry.count))
        .sum::<f64>()
        / 2.0;
    let mut seen = 0.0;
    let mut at = 0;
    while at < sorted.len().saturating_sub(1) && seen < half {
        seen += f64::from(sorted[at].count);
        at += 1;
    }
    let high = sorted.split_off(at);
    (sorted, high)
}

fn average_color(colors: &[ColorCount]) -> [u8; 3] {
    let mut sum = [0u64; 3];
    let mut total = 0u64;
    for entry in colors {
        for (channel, value) in sum.iter_mut().enumerate() {
            *value += u64::from(entry.color[channel]) * u64::from(entry.count);
        }
        total += u64::from(entry.count);
    }
    [
        ((sum[0] as f64) / (total as f64)).round() as u8,
        ((sum[1] as f64) / (total as f64)).round() as u8,
        ((sum[2] as f64) / (total as f64)).round() as u8,
    ]
}

fn group_colors(colors: &[ColorCount], limit: usize) -> Vec<Vec<ColorCount>> {
    if colors.len() <= limit {
        return colors.iter().map(|entry| vec![*entry]).collect();
    }
    let measure = |group: &[ColorCount]| -> (usize, f64) {
        let (channel, range) = widest_channel(group);
        let pixels: u64 = group.iter().map(|entry| u64::from(entry.count)).sum();
        (channel, f64::from(range) * pixels as f64)
    };
    let mut boxes: Vec<(Vec<ColorCount>, usize, f64)> = {
        let (channel, score) = measure(colors);
        vec![(colors.to_vec(), channel, score)]
    };
    while boxes.len() < limit {
        let mut worst = 0;
        for index in 1..boxes.len() {
            if boxes[index].2 > boxes[worst].2 {
                worst = index;
            }
        }
        let (group, channel, _) = boxes.remove(worst);
        let (low, high) = split_at_median(&group, channel);
        let (low_channel, low_score) = measure(&low);
        let (high_channel, high_score) = measure(&high);
        boxes.insert(worst, (low, low_channel, low_score));
        boxes.insert(worst + 1, (high, high_channel, high_score));
    }
    boxes.into_iter().map(|(group, _, _)| group).collect()
}

fn index_pixels(rgba: &[u8]) -> ([[u8; 3]; 256], Vec<u8>) {
    let mut counts: HashMap<u32, u32> = HashMap::new();
    let mut order: Vec<u32> = Vec::new();
    for pixel in rgba.as_chunks::<4>().0 {
        if pixel[3] < ALPHA_THRESHOLD {
            continue;
        }
        let key = (u32::from(pixel[0]) << 16) | (u32::from(pixel[1]) << 8) | u32::from(pixel[2]);
        if !counts.contains_key(&key) {
            order.push(key);
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    let colors: Vec<ColorCount> = order
        .iter()
        .map(|key| ColorCount {
            color: [
                ((key >> 16) & 255) as u8,
                ((key >> 8) & 255) as u8,
                (key & 255) as u8,
            ],
            count: counts[key],
        })
        .collect();
    let mut palette = [[0u8; 3]; 256];
    palette[TRANSPARENT_INDEX] = TRANSPARENT_COLOR;
    let mut index_of: HashMap<u32, u8> = HashMap::new();
    for (index, group) in group_colors(&colors, TRANSPARENT_INDEX).iter().enumerate() {
        let average = average_color(group);
        let is_pure_blue = average == TRANSPARENT_COLOR;
        palette[index] = if is_pure_blue { OPAQUE_BLUE } else { average };
        for entry in group {
            let key = (u32::from(entry.color[0]) << 16)
                | (u32::from(entry.color[1]) << 8)
                | u32::from(entry.color[2]);
            index_of.insert(key, index as u8);
        }
    }
    let mut indices = vec![TRANSPARENT_INDEX as u8; rgba.len() / 4];
    for (position, pixel) in rgba.as_chunks::<4>().0.iter().enumerate() {
        if pixel[3] < ALPHA_THRESHOLD {
            continue;
        }
        let key = (u32::from(pixel[0]) << 16) | (u32::from(pixel[1]) << 8) | u32::from(pixel[2]);
        if let Some(index) = index_of.get(&key) {
            indices[position] = *index;
        }
    }
    (palette, indices)
}

fn encode_indexed_bmp(
    width: u32,
    height: u32,
    palette: &[[u8; 3]; 256],
    indices: &[u8],
) -> Vec<u8> {
    const FILE_HEADER_SIZE: usize = 14;
    const INFO_HEADER_SIZE: usize = 40;
    let pixel_offset = FILE_HEADER_SIZE + INFO_HEADER_SIZE + palette.len() * 4;
    let stride = (width as usize).div_ceil(4) * 4;
    let file_length = pixel_offset + stride * height as usize;
    let mut bytes = vec![0u8; file_length];
    bytes[0] = b'B';
    bytes[1] = b'M';
    bytes[2..6].copy_from_slice(&(file_length as u32).to_le_bytes());
    bytes[10..14].copy_from_slice(&(pixel_offset as u32).to_le_bytes());
    bytes[14..18].copy_from_slice(&(INFO_HEADER_SIZE as u32).to_le_bytes());
    bytes[18..22].copy_from_slice(&(width as i32).to_le_bytes());
    bytes[22..26].copy_from_slice(&(height as i32).to_le_bytes());
    bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
    bytes[28..30].copy_from_slice(&8u16.to_le_bytes());
    bytes[34..38].copy_from_slice(&((stride * height as usize) as u32).to_le_bytes());
    bytes[46..50].copy_from_slice(&(palette.len() as u32).to_le_bytes());
    for (index, color) in palette.iter().enumerate() {
        let offset = FILE_HEADER_SIZE + INFO_HEADER_SIZE + index * 4;
        bytes[offset] = color[2];
        bytes[offset + 1] = color[1];
        bytes[offset + 2] = color[0];
        bytes[offset + 3] = 0;
    }
    for y in 0..height as usize {
        let row = &indices[y * width as usize..(y + 1) * width as usize];
        let target = pixel_offset + (height as usize - 1 - y) * stride;
        bytes[target..target + row.len()].copy_from_slice(row);
    }
    bytes
}

pub(super) fn encode(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let (width, height) = fit_size(width, height);
    let resized = if (width, height) == rgba.dimensions() {
        rgba
    } else {
        image::imageops::resize(&rgba, width, height, image::imageops::FilterType::Triangle)
    };
    let (palette, indices) = index_pixels(resized.as_raw());
    Ok(encode_indexed_bmp(width, height, &palette, &indices))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snaps_sizes_to_goldsrc_steps() {
        assert_eq!(fit_size(512, 512), (512, 512));
        assert_eq!(fit_size(1024, 512), (512, 256));
        assert_eq!(fit_size(300, 300), (304, 304));
        assert_eq!(fit_size(3, 3), (16, 16));
    }

    #[test]
    fn transparent_pixels_use_the_last_index_and_opaque_blue_is_kept_apart_from_it() {
        let rgba = [
            255, 0, 0, 255, 255, 0, 0, 0, 9, 9, 9, 127, 9, 9, 9, 128, 0, 0, 255, 255,
        ];
        let (palette, indices) = index_pixels(&rgba);
        assert_eq!(palette[255], TRANSPARENT_COLOR);
        assert_eq!(indices, vec![0, 255, 255, 1, 2]);
        assert_eq!(palette[0], [255, 0, 0]);
        assert_eq!(palette[1], [9, 9, 9]);
        assert_eq!(palette[2], OPAQUE_BLUE);
    }

    #[test]
    fn writes_an_indexed_bmp_bottom_row_first() {
        let (palette, indices) = index_pixels(&[255, 0, 0, 255, 0, 0, 0, 0]);
        let bytes = encode_indexed_bmp(2, 1, &palette, &indices);
        assert_eq!(&bytes[0..2], b"BM");
        assert_eq!(u16::from_le_bytes([bytes[28], bytes[29]]), 8);
        assert_eq!(u32::from_le_bytes(bytes[10..14].try_into().unwrap()), 1078);
        let palette_offset = 54;
        let palette_entry = |index: usize| -> [u8; 3] {
            let offset = palette_offset + index * 4;
            [bytes[offset + 2], bytes[offset + 1], bytes[offset]]
        };
        assert_eq!(palette_entry(0), [255, 0, 0]);
        assert_eq!(palette_entry(255), TRANSPARENT_COLOR);
        assert_eq!(&bytes[1078..], &[0, 255, 0, 0]);
    }
}

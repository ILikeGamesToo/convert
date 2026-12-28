// SPDX-License-Identifier: GPL-2.0-or-later

//! PCL 5 raster graphics input and output.
//!
//! The reader handles the raster commands ImageMagick and common PCL 5
//! writers emit: source width/height, Configure Image Data for direct RGB or
//! 1-bit monochrome, compression methods 0-3 (unencoded, RLE, PackBits and
//! delta row), and repeated rows. Vector PCL and PCL XL are not decoded here.

use super::{check_dimensions, decode_error, rgb_image};
use crate::error::ConvertError;
use image::DynamicImage;

const ESC: u8 = 0x1b;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Mono,
    Rgb,
}

struct State {
    width: Option<u32>,
    height: Option<u32>,
    mode: Mode,
    compression: u8,
    seed: Vec<u8>,
    rows: Vec<Vec<u8>>,
    in_raster: bool,
}

impl State {
    fn new() -> Self {
        Self {
            width: None,
            height: None,
            mode: Mode::Mono,
            compression: 0,
            seed: Vec::new(),
            rows: Vec::new(),
            in_raster: false,
        }
    }

    fn row_bytes(&self) -> Option<usize> {
        let width = self.width? as usize;
        Some(match self.mode {
            Mode::Mono => width.div_ceil(8),
            Mode::Rgb => width.checked_mul(3)?,
        })
    }

    fn reset_seed(&mut self) {
        self.seed = vec![0; self.row_bytes().unwrap_or(0)];
    }

    fn push_row(&mut self, mut row: Vec<u8>) {
        let Some(row_bytes) = self.row_bytes() else {
            return;
        };
        row.resize(row_bytes, 0);
        row.truncate(row_bytes);
        self.seed = row.clone();
        self.rows.push(row);
    }

    fn repeat_row(&mut self) {
        let Some(row_bytes) = self.row_bytes() else {
            return;
        };
        let row = if self.seed.len() == row_bytes {
            self.seed.clone()
        } else {
            vec![0; row_bytes]
        };
        self.rows.push(row);
    }

    fn skip_rows(&mut self, count: usize) {
        let Some(row_bytes) = self.row_bytes() else {
            return;
        };
        for _ in 0..count {
            self.rows.push(vec![0; row_bytes]);
        }
        self.seed = vec![0; row_bytes];
    }
}

fn parse_number(bytes: &[u8], start: usize) -> (Option<i64>, usize) {
    let mut index = start;
    let mut negative = false;
    if bytes.get(index) == Some(&b'-') {
        negative = true;
        index += 1;
    }
    let digits_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == digits_start {
        return (None, start);
    }
    let value = std::str::from_utf8(&bytes[digits_start..index])
        .ok()
        .and_then(|text| text.parse::<i64>().ok())
        .map(|value| if negative { -value } else { value });
    (value, index)
}

fn read_numbers(bytes: &[u8], start: usize) -> (Vec<i64>, usize) {
    let mut numbers = Vec::new();
    let mut index = start;
    loop {
        let (value, next) = parse_number(bytes, index);
        if next > index {
            if let Some(value) = value {
                numbers.push(value);
            }
            index = next;
        } else {
            break;
        }
        while index < bytes.len() && matches!(bytes[index], b';' | b',') {
            index += 1;
        }
        if index >= bytes.len() || bytes[index].is_ascii_alphabetic() {
            break;
        }
    }
    (numbers, index)
}

fn decode_rle(data: &[u8], row_bytes: usize) -> Vec<u8> {
    let mut row = Vec::with_capacity(row_bytes);
    let mut index = 0;
    while index + 1 < data.len() && row.len() < row_bytes {
        let count = usize::from(data[index]) + 1;
        let value = data[index + 1];
        index += 2;
        for _ in 0..count {
            if row.len() >= row_bytes {
                break;
            }
            row.push(value);
        }
    }
    row
}

fn decode_packbits(data: &[u8], row_bytes: usize) -> Vec<u8> {
    let mut row = Vec::with_capacity(row_bytes);
    let mut index = 0;
    while index < data.len() && row.len() < row_bytes {
        let control = data[index] as i8;
        index += 1;
        if control >= 0 {
            let count = usize::from(control as u8) + 1;
            let end = (index + count).min(data.len());
            let take = (end - index).min(row_bytes - row.len());
            row.extend_from_slice(&data[index..index + take]);
            index = end;
        } else if control != -128 {
            let count = (1_i16 - i16::from(control)) as usize;
            if index >= data.len() {
                break;
            }
            let value = data[index];
            index += 1;
            for _ in 0..count {
                if row.len() >= row_bytes {
                    break;
                }
                row.push(value);
            }
        }
    }
    row
}

fn decode_delta_row(data: &[u8], seed: &[u8], row_bytes: usize) -> Vec<u8> {
    let mut row = seed.to_vec();
    row.resize(row_bytes, 0);
    let mut index = 0;
    let mut cursor = 0usize;
    while index < data.len() && cursor < row_bytes {
        let control = data[index];
        index += 1;
        let count = usize::from(control >> 5) + 1;
        let mut offset = usize::from(control & 0x1f);
        if offset == 31 {
            offset = 0;
            while index < data.len() {
                let value = data[index];
                index += 1;
                offset += usize::from(value);
                if value != 255 {
                    break;
                }
            }
        }
        cursor = cursor.saturating_add(offset);
        for _ in 0..count {
            if index >= data.len() || cursor >= row_bytes {
                break;
            }
            row[cursor] = data[index];
            index += 1;
            cursor += 1;
        }
    }
    row
}

fn decode_row(data: &[u8], state: &State) -> Vec<u8> {
    let Some(row_bytes) = state.row_bytes() else {
        return Vec::new();
    };
    match state.compression {
        0 => data.to_vec(),
        1 => decode_rle(data, row_bytes),
        2 => decode_packbits(data, row_bytes),
        3 => decode_delta_row(data, &state.seed, row_bytes),
        _ => Vec::new(),
    }
}

/// Whether the bytes start like a PCL 5 job rather than another ESC-prefixed
/// format.
pub(super) fn is_pcl(input: &[u8]) -> bool {
    input.starts_with(b"\x1bE")
        || input.starts_with(b"\x1b*r")
        || input.starts_with(b"\x1b%-12345X")
}

pub(super) fn decode(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut state = State::new();
    let mut index = 0;
    while index < input.len() {
        if input[index] != ESC {
            index += 1;
            continue;
        }
        index += 1;
        if index >= input.len() {
            break;
        }
        if input[index] == b'E' {
            index += 1;
            continue;
        }
        let prefix = input[index];
        index += 1;
        if index >= input.len() {
            break;
        }
        let command = input[index];
        index += 1;
        let mut numbers = Vec::new();
        let mut final_letter = command;
        if prefix == b'*' && matches!(command, b'r' | b'R') {
            loop {
                let (values, next) = read_numbers(input, index);
                numbers.extend(values);
                index = next;
                if index < input.len() && input[index].is_ascii_alphabetic() {
                    let letter = input[index];
                    index += 1;
                    final_letter = letter;
                    if matches!(letter, b's' | b'S') {
                        continue;
                    }
                }
                break;
            }
        } else {
            let (values, next) = read_numbers(input, index);
            numbers = values;
            index = next;
            if index < input.len() && input[index].is_ascii_alphabetic() {
                final_letter = input[index];
                index += 1;
            }
        }
        let first = numbers.first().copied().unwrap_or(0);
        match (prefix, command, final_letter) {
            (b'*', b'r' | b'R', b's' | b'S') => {
                if first > 0 {
                    state.width = Some(first as u32);
                }
            }
            (b'*', b'r' | b'R', b't' | b'T') => {
                if numbers.len() >= 2 {
                    state.width = Some(numbers[0].max(0) as u32);
                    state.height = Some(numbers[1].max(0) as u32);
                } else if first > 0 {
                    state.height = Some(first as u32);
                }
            }
            (b'*', b'r' | b'R', b'A' | b'a') => {
                state.in_raster = true;
                state.rows.clear();
                state.reset_seed();
            }
            (b'*', b'r' | b'R', b'B' | b'C' | b'b' | b'c') => {
                if state.in_raster && !state.rows.is_empty() {
                    break;
                }
                state.in_raster = false;
            }
            (b'*', b'b' | b'B', b'M' | b'm') => {
                state.compression = first.clamp(0, 255) as u8;
            }
            (b'*', b'b' | b'B', b'Y' | b'y') => {
                if first > 0 {
                    state.skip_rows(first as usize);
                }
            }
            (b'*', b'b' | b'B', b'W' | b'w') => {
                let count = first.max(0) as usize;
                if count == 0 {
                    state.repeat_row();
                } else {
                    let end = (index + count).min(input.len());
                    let data = &input[index..end];
                    index = end;
                    let row = decode_row(data, &state);
                    state.push_row(row);
                }
            }
            (b'*', b'b' | b'B', b'V' | b'v') => {
                let count = first.max(0) as usize;
                index = (index + count).min(input.len());
            }
            (b'*', b'v' | b'V', b'W' | b'w') => {
                let count = first.max(0) as usize;
                let end = (index + count).min(input.len());
                let data = &input[index..end];
                index = end;
                if data.len() >= 6 {
                    let color_space = data[0];
                    let encoding = data[1];
                    let bits = [data[3], data[4], data[5]];
                    if matches!(color_space, 0 | 2) && encoding == 3 && bits == [8, 8, 8] {
                        state.mode = Mode::Rgb;
                    } else if matches!(color_space, 0 | 2) && encoding == 0 {
                        state.mode = Mode::Mono;
                    } else {
                        return Err(decode_error(
                            "pcl",
                            format!(
                                "the PCL colour configuration (space {color_space}, encoding {encoding}, bits {:?}) is unsupported",
                                bits
                            ),
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    let width = state
        .width
        .ok_or_else(|| decode_error("pcl", "the PCL raster width is missing"))?;
    if state.rows.is_empty() {
        return Err(decode_error("pcl", "the PCL file has no raster rows"));
    }
    let height = state.height.unwrap_or(state.rows.len() as u32);
    if height == 0 {
        return Err(decode_error("pcl", "the PCL raster height is zero"));
    }
    check_dimensions("pcl", width, height)?;
    let width = width as usize;
    let height = height as usize;
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row_index in 0..height {
        let row = state
            .rows
            .get(row_index)
            .cloned()
            .unwrap_or_else(|| vec![0; state.row_bytes().unwrap_or(0)]);
        match state.mode {
            Mode::Rgb => {
                let take = row.len().min(width * 3);
                rgb.extend_from_slice(&row[..take]);
                rgb.resize((row_index + 1) * width * 3, 0);
            }
            Mode::Mono => {
                for x in 0..width {
                    let byte = row.get(x / 8).copied().unwrap_or(0);
                    let bit = (byte >> (7 - (x % 8))) & 1;
                    let value = if bit == 1 { 0 } else { 255 };
                    rgb.extend_from_slice(&[value, value, value]);
                }
            }
        }
    }
    rgb_image("pcl", width as u32, height as u32, rgb)
}

pub(super) fn encode(image: &DynamicImage) -> Vec<u8> {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let mut output = Vec::new();
    output.extend_from_slice(b"\x1bE");
    output.extend_from_slice(b"\x1b*r3F");
    output.extend_from_slice(format!("\x1b*r{width}S").as_bytes());
    output.extend_from_slice(format!("\x1b*r{height}T").as_bytes());
    output.extend_from_slice(b"\x1b*t75R");
    output.extend_from_slice(b"\x1b&l0E");
    output.extend_from_slice(b"\x1b*v6W");
    output.extend_from_slice(&[0, 3, 0, 8, 8, 8]);
    output.extend_from_slice(b"\x1b*r1A");
    output.extend_from_slice(b"\x1b*b0Y");
    output.extend_from_slice(b"\x1b*b0M");
    let row_bytes = width as usize * 3;
    for row in rgb.as_raw().chunks(row_bytes) {
        output.extend_from_slice(format!("\x1b*b{}W", row.len()).as_bytes());
        output.extend_from_slice(row);
    }
    output.extend_from_slice(b"\x1b*rB");
    output.extend_from_slice(b"\x1bE");
    output
}

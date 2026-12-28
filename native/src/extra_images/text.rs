// SPDX-License-Identifier: GPL-2.0-or-later

//! Text-based image formats: XPM, XBM and WBMP.

use super::{decode_error, encode_error, luma_image, rgba_image};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use image::DynamicImage;
use std::collections::HashMap;
use std::io::Cursor;

pub(super) fn decode(
    input: &[u8],
    extension: Option<&str>,
) -> Result<Option<DynamicImage>, ConvertError> {
    if extension == Some("xpm") || super::is_xpm(input) {
        return decode_xpm(input).map(Some);
    }
    if extension == Some("xbm") || super::is_xbm(input) {
        return decode_xbm(input).map(Some);
    }
    if extension == Some("wbmp") {
        return decode_wbmp(input).map(Some);
    }
    if extension == Some("apf") || input.starts_with(b"APERTURE IMAGE FORMAT (c) 1985") {
        return decode_apf(input).map(Some);
    }
    if extension == Some("otb") {
        return decode_ota(input).map(Some);
    }
    Ok(None)
}

pub(super) fn encode(
    image: &DynamicImage,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    match target {
        OutputFormat::Xpm => encode_xpm(image).map(Some),
        OutputFormat::Xbm => encode_xbm(image).map(Some),
        OutputFormat::Wbmp => encode_wbmp(image).map(Some),
        OutputFormat::Apf => encode_apf(image).map(Some),
        OutputFormat::Otb => encode_ota(image).map(Some),
        _ => Ok(None),
    }
}

fn decode_xpm(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let strings = quoted_strings(input);
    let Some(header) = strings.first() else {
        return Err(decode_error("xpm", "the XPM has no header string"));
    };
    let fields: Vec<&str> = header.split_whitespace().collect();
    if fields.len() < 4 {
        return Err(decode_error("xpm", "the XPM header is incomplete"));
    }
    let parse = |value: &str| -> Result<usize, ConvertError> {
        value
            .parse::<usize>()
            .map_err(|_| decode_error("xpm", format!("invalid XPM header value {value:?}")))
    };
    let width = parse(fields[0])?;
    let height = parse(fields[1])?;
    let colors = parse(fields[2])?;
    let cpp = parse(fields[3])?;
    if cpp == 0 || cpp > 8 {
        return Err(decode_error(
            "xpm",
            "the XPM characters-per-pixel is invalid",
        ));
    }
    if strings.len() < 1 + colors + height {
        return Err(decode_error("xpm", "the XPM is truncated"));
    }
    let mut palette: HashMap<String, [u8; 4]> = HashMap::new();
    for line in &strings[1..1 + colors] {
        if line.len() < cpp {
            continue;
        }
        let key = line[..cpp].to_owned();
        let rest = &line[cpp..];
        let tokens: Vec<&str> = rest.split_whitespace().collect();
        let mut color = [0, 0, 0, 255];
        let mut index = 0;
        while index + 1 < tokens.len() {
            if tokens[index] == "c" {
                color = parse_xpm_color(tokens[index + 1]);
                break;
            }
            index += 2;
        }
        palette.insert(key, color);
    }
    let width_u32 =
        u32::try_from(width).map_err(|_| decode_error("xpm", "the XPM width is too large"))?;
    let height_u32 =
        u32::try_from(height).map_err(|_| decode_error("xpm", "the XPM height is too large"))?;
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in &strings[1 + colors..1 + colors + height] {
        let chars: Vec<char> = row.chars().collect();
        if chars.len() < width * cpp {
            return Err(decode_error("xpm", "an XPM row is shorter than its width"));
        }
        for column in 0..width {
            let key: String = chars[column * cpp..(column + 1) * cpp].iter().collect();
            let color = palette.get(&key).copied().unwrap_or([0, 0, 0, 0]);
            rgba.extend_from_slice(&color);
        }
    }
    rgba_image("xpm", width_u32, height_u32, rgba)
}

fn parse_xpm_color(value: &str) -> [u8; 4] {
    if value.eq_ignore_ascii_case("none") {
        return [0, 0, 0, 0];
    }
    if let Some(hex) = value.strip_prefix('#') {
        let digits: Vec<u8> = hex
            .chars()
            .filter_map(|character| character.to_digit(16).map(|digit| digit as u8))
            .collect();
        let channel = |index: usize, width: usize| -> u8 {
            let mut value: u32 = 0;
            for digit in &digits[index * width..(index + 1) * width] {
                value = (value << 4) | u32::from(*digit);
            }
            let max = (1_u32 << (4 * width)) - 1;
            ((value * 255 + max / 2) / max) as u8
        };
        match digits.len() {
            3 => return [digits[0] * 17, digits[1] * 17, digits[2] * 17, 255],
            6 => return [channel(0, 2), channel(1, 2), channel(2, 2), 255],
            9 => return [channel(0, 3), channel(1, 3), channel(2, 3), 255],
            12 => return [channel(0, 4), channel(1, 4), channel(2, 4), 255],
            _ => {}
        }
    }
    let named = match value.to_ascii_lowercase().as_str() {
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" | "aqua" => [0, 255, 255],
        "magenta" | "fuchsia" => [255, 0, 255],
        "gray" | "grey" => [128, 128, 128],
        "darkgray" | "darkgrey" => [169, 169, 169],
        "lightgray" | "lightgrey" => [211, 211, 211],
        "orange" => [255, 165, 0],
        "purple" => [128, 0, 128],
        "brown" => [165, 42, 42],
        "pink" => [255, 192, 203],
        "navy" => [0, 0, 128],
        "teal" => [0, 128, 128],
        "olive" => [128, 128, 0],
        "maroon" => [128, 0, 0],
        "lime" => [0, 255, 0],
        "silver" => [192, 192, 192],
        _ => [0, 0, 0],
    };
    [named[0], named[1], named[2], 255]
}

fn quoted_strings(input: &[u8]) -> Vec<String> {
    let mut strings = Vec::new();
    let mut index = 0;
    while index < input.len() {
        if input[index] != b'"' {
            index += 1;
            continue;
        }
        index += 1;
        let mut bytes = Vec::new();
        while index < input.len() {
            let byte = input[index];
            index += 1;
            if byte == b'"' {
                break;
            }
            if byte == b'\\' && index < input.len() {
                let escaped = input[index];
                index += 1;
                match escaped {
                    b'n' => bytes.push(b'\n'),
                    b't' => bytes.push(b'\t'),
                    b'r' => bytes.push(b'\r'),
                    other => bytes.push(other),
                }
            } else {
                bytes.push(byte);
            }
        }
        strings.push(String::from_utf8_lossy(&bytes).into_owned());
    }
    strings
}

const XPM_CHARS: &[u8] =
    b"!#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[]^_`abcdefghijklmnopqrstuvwxyz{|}~";

fn encode_xpm(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut palette: Vec<Option<[u8; 3]>> = Vec::new();
    let mut lookup: HashMap<Option<[u8; 3]>, usize> = HashMap::new();
    let mut pixels: Vec<usize> = Vec::with_capacity((width * height) as usize);
    for pixel in rgba.pixels() {
        let key = if pixel[3] < 128 {
            None
        } else {
            Some([pixel[0], pixel[1], pixel[2]])
        };
        let index = match lookup.get(&key) {
            Some(index) => *index,
            None => {
                let index = palette.len();
                palette.push(key);
                lookup.insert(key, index);
                index
            }
        };
        pixels.push(index);
    }
    let cpp = if palette.len() <= XPM_CHARS.len() {
        1
    } else if palette.len() <= XPM_CHARS.len() * XPM_CHARS.len() {
        2
    } else {
        3
    };
    let key_for = |index: usize| -> String {
        let mut key = String::with_capacity(cpp);
        let mut value = index;
        for _ in 0..cpp {
            key.push(XPM_CHARS[value % XPM_CHARS.len()] as char);
            value /= XPM_CHARS.len();
        }
        key
    };
    let mut output = String::new();
    output.push_str("/* XPM */\nstatic char *image[] = {\n");
    output.push_str(&format!("\"{width} {height} {} {cpp}\",\n", palette.len()));
    for (index, color) in palette.iter().enumerate() {
        let key = key_for(index);
        match color {
            None => output.push_str(&format!("\"{key} c None\",\n")),
            Some([red, green, blue]) => {
                output.push_str(&format!("\"{key} c #{red:02X}{green:02X}{blue:02X}\",\n"))
            }
        }
    }
    for row in 0..height as usize {
        output.push('"');
        for column in 0..width as usize {
            output.push_str(&key_for(pixels[row * width as usize + column]));
        }
        output.push_str("\",\n");
    }
    output.push_str("};\n");
    Ok(output.into_bytes())
}

fn decode_xbm(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let decoder = xbm::Decoder::new(Cursor::new(input))
        .map_err(|error| decode_error("xbm", error.to_string()))?;
    let width = decoder.width();
    let height = decoder.height();
    let mut bits = vec![0_u8; (width as usize) * (height as usize)];
    decoder
        .decode(&mut bits)
        .map_err(|error| decode_error("xbm", error.to_string()))?;
    let luma: Vec<u8> = bits
        .into_iter()
        .map(|bit| if bit == 0 { 255 } else { 0 })
        .collect();
    luma_image("xbm", width, height, luma)
}

fn encode_xbm(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let luma = image.to_luma8();
    let (width, height) = luma.dimensions();
    let bits: Vec<u8> = luma
        .pixels()
        .map(|pixel| u8::from(pixel[0] < 128))
        .collect();
    let mut output = Vec::new();
    xbm::Encoder::new(&mut output)
        .encode(&bits, "image", width, height, None, None)
        .map_err(|error| encode_error("xbm", error.to_string()))?;
    Ok(output)
}

fn decode_wbmp(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut decoder = wbmp::Decoder::new(Cursor::new(input))
        .map_err(|error| decode_error("wbmp", error.to_string()))?;
    let (width, height) = decoder.dimensions();
    let mut pixels = vec![0_u8; (width as usize) * (height as usize)];
    decoder
        .read_image_data(&mut pixels)
        .map_err(|error| decode_error("wbmp", error.to_string()))?;
    luma_image("wbmp", width, height, pixels)
}

fn encode_wbmp(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let luma = image.to_luma8();
    let (width, height) = luma.dimensions();
    let mut output = Vec::new();
    wbmp::Encoder::new(&mut output)
        .encode(luma.as_raw(), width, height, wbmp::ColorType::Luma8)
        .map_err(|error| encode_error("wbmp", error.to_string()))?;
    Ok(output)
}

fn decode_apf(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let text = String::from_utf8_lossy(input);
    let mut lines = text.split(['\r', '\n']);
    let magic = lines.next().unwrap_or_default();
    if magic != "APERTURE IMAGE FORMAT (c) 1985" {
        return Err(decode_error("apf", "the APF magic header is missing"));
    }
    let sk: i32 = lines
        .next()
        .unwrap_or_default()
        .trim()
        .parse()
        .map_err(|_| decode_error("apf", "the APF SK value is invalid"))?;
    if sk <= 0 {
        return Err(decode_error("apf", "the APF SK value must be positive"));
    }
    let data: String = lines.collect::<Vec<_>>().join("");
    let width = 320usize;
    let height = 200usize;
    let mut bitmap = vec![0u8; width * height];
    let mut x = 0i32;
    let mut y = (height as i32) - 1;
    let mut draw = true;
    let mut sn = 0i32;
    for character in data.chars() {
        let mut run = character as i32 - 32;
        draw = !draw;
        while run > 0 {
            if x >= width as i32 {
                x = 0;
                y -= sk;
                if y < 0 {
                    sn += 1;
                    y = (height as i32) - 1 - sn;
                }
            }
            if y < 0 || y >= height as i32 {
                break;
            }
            let available = width as i32 - x;
            let step = run.min(available);
            if draw && step > 0 {
                let start = (y as usize) * width + x as usize;
                let end = start + step as usize;
                if end <= bitmap.len() {
                    bitmap[start..end].fill(1);
                }
            }
            x += step;
            run -= step;
        }
    }
    let mut rgba = Vec::with_capacity(width * height * 4);
    for value in bitmap {
        let channel = if value != 0 { 255 } else { 0 };
        rgba.extend_from_slice(&[channel, channel, channel, 255]);
    }
    rgba_image("apf", width as u32, height as u32, rgba)
}

fn encode_apf(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let width = 320u32;
    let height = 200u32;
    let flattened = crate::images::flatten_image(image.clone(), [255, 255, 255]);
    let resized = image::imageops::resize(
        &flattened.to_rgba8(),
        width,
        height,
        image::imageops::FilterType::Triangle,
    );
    let mut data = Vec::with_capacity((width * height) as usize);
    for pixel in resized.pixels() {
        let brightness =
            0.299 * f64::from(pixel[0]) + 0.587 * f64::from(pixel[1]) + 0.114 * f64::from(pixel[2]);
        data.push(if brightness < 128.0 { 0u8 } else { 255u8 });
    }
    let rows = data.len() / width as usize;
    let mut reversed = vec![0u8; rows * width as usize];
    for row in 0..rows {
        let start = row * width as usize;
        let target = (rows - 1 - row) * width as usize;
        reversed[target..target + width as usize]
            .copy_from_slice(&data[start..start + width as usize]);
    }
    let mut output = String::from("APERTURE IMAGE FORMAT (c) 1985\n1\n");
    let mut runlen = 0usize;
    let mut current = 0u8;
    for value in reversed {
        if value == current {
            runlen += 1;
            if runlen == 94 {
                runlen = 0;
                output.push_str("~ ");
            }
        } else {
            output.push(char::from_u32((runlen + 32) as u32).unwrap_or(' '));
            current = value;
            runlen = 1;
        }
    }
    output.push(char::from_u32((runlen + 32) as u32).unwrap_or(' '));
    Ok(output.into_bytes())
}

fn decode_ota(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    if input.len() < 4 {
        return Err(decode_error("otb", "the OTA header is truncated"));
    }
    let width = u32::from(input[1]);
    let height = u32::from(input[2]);
    if width == 0 || height == 0 {
        return Err(decode_error("otb", "the OTA dimensions are zero"));
    }
    let total = (width as usize) * (height as usize);
    let mut rgba = Vec::with_capacity(total * 4);
    let data = &input[4..];
    'outer: for &byte in data {
        for bit in (0..8).rev() {
            if byte & (1 << bit) != 0 {
                rgba.extend_from_slice(&[0, 0, 0, 255]);
            } else {
                rgba.extend_from_slice(&[255, 255, 255, 255]);
            }
            if rgba.len() >= total * 4 {
                break 'outer;
            }
        }
    }
    while rgba.len() < total * 4 {
        rgba.extend_from_slice(&[255, 255, 255, 255]);
    }
    rgba_image("otb", width, height, rgba)
}

fn encode_ota(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let width = image.width().clamp(1, 255);
    let height = image.height().clamp(1, 255);
    let flattened = crate::images::flatten_image(image.clone(), [255, 255, 255]);
    let resized = image::imageops::resize(
        &flattened.to_rgba8(),
        width,
        height,
        image::imageops::FilterType::Triangle,
    );
    let mut bits = Vec::with_capacity((width * height) as usize);
    for pixel in resized.pixels() {
        let luminance = 0.2126 * f64::from(pixel[0])
            + 0.7152 * f64::from(pixel[1])
            + 0.0722 * f64::from(pixel[2]);
        bits.push(u8::from(luminance <= 0.5 * 255.0));
    }
    while bits.len() % 8 != 0 {
        bits.push(0);
    }
    let mut output = vec![0u8, width as u8, height as u8, 1];
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | bit;
        }
        output.push(byte);
    }
    Ok(output)
}

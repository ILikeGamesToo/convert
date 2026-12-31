// SPDX-License-Identifier: GPL-2.0-or-later

//! Text encoding conversions.

use crate::convert::ConvertedFile;
use crate::data::{
    json_to_bson, json_to_csv, json_to_ini, json_to_json5, json_to_jsonc, json_to_jsonl,
    json_to_lang, json_to_pbf, json_to_toml, json_to_toon, json_to_xml, parse_data_bytes_to_json,
    text_to_csv, xml_to_rows,
};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::{file_extension, is_data_extension, output_name, unsupported};

pub(crate) fn convert_text(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    if !is_data_extension(&extension) {
        return Err(unsupported(&extension, target));
    }

    if matches!(
        target,
        OutputFormat::TextUtf8NoBom
            | OutputFormat::TextUtf8Bom
            | OutputFormat::TextUtf16Le
            | OutputFormat::TextUtf16Be
            | OutputFormat::TextUtf32Le
            | OutputFormat::TextUtf32Be
            | OutputFormat::TextUtf1
            | OutputFormat::TextUtf7
            | OutputFormat::TextUtf8Mod
            | OutputFormat::TextUtfEBCDIC
    ) {
        if extension != "txt" {
            return Err(unsupported(&extension, target));
        }
        let text = decode_text(input)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: encode_text(&text, target)?,
        }]);
    }

    let output = match target {
        OutputFormat::Text => match extension.as_str() {
            "json" | "har" => {
                let value = parse_data_bytes_to_json(&extension, input)?;
                match value {
                    serde_json::Value::String(value) => value.into_bytes(),
                    value => serde_json::to_vec_pretty(&value)?,
                }
            }
            "xml" => serde_json::to_vec_pretty(&parse_data_bytes_to_json(&extension, input)?)?,
            "yaml" | "yml" | "toml" | "txt" | "json5" | "jsonc" | "ini" | "jsonl" | "toon"
            | "lang" => {
                if extension == "txt" {
                    decode_text(input)?.into_bytes()
                } else {
                    decode_data_text(input)?.into_bytes()
                }
            }
            "bson" | "pbf" => {
                serde_json::to_vec_pretty(&parse_data_bytes_to_json(&extension, input)?)?
            }
            _ => input.to_vec(),
        },
        OutputFormat::Json => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            serde_json::to_vec_pretty(&value)?
        }
        OutputFormat::Json5 => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_json5(&value)?.into_bytes()
        }
        OutputFormat::Jsonc => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_jsonc(&value)?.into_bytes()
        }
        OutputFormat::Ini => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_ini(&value)?.into_bytes()
        }
        OutputFormat::Jsonl => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_jsonl(&value)?.into_bytes()
        }
        OutputFormat::Bson => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_bson(&value)?
        }
        OutputFormat::Toon => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_toon(&value)?.into_bytes()
        }
        OutputFormat::Pbf => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_pbf(&value)?
        }
        OutputFormat::Lang => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_lang(&value)?.into_bytes()
        }
        OutputFormat::Csv => match extension.as_str() {
            "csv" => input.to_vec(),
            "tsv" => {
                let value = parse_data_bytes_to_json(&extension, input)?;
                json_to_csv(&value)?
            }
            "txt" => text_to_csv(&decode_text(input)?)?,
            "xml" => {
                let value = parse_data_bytes_to_json(&extension, input)?;
                json_to_csv(&xml_to_rows(&value))?
            }
            _ => {
                let value = parse_data_bytes_to_json(&extension, input)?;
                json_to_csv(&value)?
            }
        },
        OutputFormat::Yaml => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            serde_yaml_ng::to_string(&value)?.into_bytes()
        }
        OutputFormat::Toml => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_toml(&value)?.into_bytes()
        }
        OutputFormat::Xml => {
            let value = parse_data_bytes_to_json(&extension, input)?;
            json_to_xml(&value).into_bytes()
        }
        OutputFormat::Markdown => match extension.as_str() {
            "bson" | "pbf" => {
                serde_json::to_vec_pretty(&parse_data_bytes_to_json(&extension, input)?)?
            }
            "txt" => decode_text(input)?.into_bytes(),
            _ => decode_data_text(input)?.into_bytes(),
        },
        _ => return Err(unsupported(&extension, target)),
    };

    let output_extension = target.extension();
    Ok(vec![ConvertedFile {
        name: output_name(input_name, output_extension),
        bytes: output,
    }])
}

/// Decodes a UTF-8 data file, stripping a leading UTF-8 BOM. Unlike
/// [`decode_text`], invalid UTF-8 is an error rather than being replaced.
pub(crate) fn decode_data_text(input: &[u8]) -> Result<String, ConvertError> {
    let bytes = input.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(input);
    Ok(String::from_utf8(bytes.to_vec())?)
}

pub(crate) fn decode_text(input: &[u8]) -> Result<String, ConvertError> {
    if let Some(bytes) = input.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Ok(String::from_utf8_lossy(bytes).into_owned());
    }
    if let Some(bytes) = input.strip_prefix(&[0xff, 0xfe, 0x00, 0x00]) {
        return decode_utf32(bytes, true);
    }
    if let Some(bytes) = input.strip_prefix(&[0x00, 0x00, 0xfe, 0xff]) {
        return decode_utf32(bytes, false);
    }
    if let Some(bytes) = input.strip_prefix(&[0xff, 0xfe]) {
        return Ok(decode_utf16(bytes, true));
    }
    if let Some(bytes) = input.strip_prefix(&[0xfe, 0xff]) {
        return Ok(decode_utf16(bytes, false));
    }
    if let Some(bytes) = input.strip_prefix(&[0xf7, 0x64, 0x4c]) {
        return from_utf1(bytes);
    }
    if input.starts_with(&[0x2b, 0x2f, 0x76])
        && matches!(input.get(3), Some(0x38 | 0x39 | 0x2b | 0x2f))
    {
        let text = from_utf7(input)?;
        return Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned());
    }
    if let Some(bytes) = input.strip_prefix(&[0xf1, 0xbf, 0xb7, 0xbf]) {
        return decode_utf8_mod(bytes);
    }
    if let Some(bytes) = input.strip_prefix(&[0xdd, 0x73, 0x66, 0x73]) {
        return decode_utf_ebcdic(bytes);
    }
    Ok(String::from_utf8_lossy(input).into_owned())
}

pub(crate) fn decode_utf16(input: &[u8], little_endian: bool) -> String {
    let words = input
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes(*pair)
            } else {
                u16::from_be_bytes(*pair)
            }
        })
        .collect::<Vec<_>>();
    String::from_utf16_lossy(&words)
}

pub(crate) fn decode_utf32(input: &[u8], little_endian: bool) -> Result<String, ConvertError> {
    input
        .as_chunks::<4>()
        .0
        .iter()
        .map(|chunk| {
            let bytes = *chunk;
            let code_point = if little_endian {
                u32::from_le_bytes(bytes)
            } else {
                u32::from_be_bytes(bytes)
            };
            char::from_u32(code_point).ok_or(ConvertError::InvalidUnicodeCodePoint(code_point))
        })
        .collect()
}

pub(crate) fn encode_text(text: &str, target: OutputFormat) -> Result<Vec<u8>, ConvertError> {
    match target {
        OutputFormat::TextUtf8Bom => {
            let mut bytes = vec![0xef, 0xbb, 0xbf];
            bytes.extend_from_slice(text.as_bytes());
            Ok(bytes)
        }
        OutputFormat::TextUtf16Le | OutputFormat::TextUtf16Be => {
            let little_endian = target == OutputFormat::TextUtf16Le;
            let mut bytes = if little_endian {
                vec![0xff, 0xfe]
            } else {
                vec![0xfe, 0xff]
            };
            for word in text.encode_utf16() {
                let encoded = if little_endian {
                    word.to_le_bytes()
                } else {
                    word.to_be_bytes()
                };
                bytes.extend_from_slice(&encoded);
            }
            Ok(bytes)
        }
        OutputFormat::TextUtf32Le | OutputFormat::TextUtf32Be => {
            let little_endian = target == OutputFormat::TextUtf32Le;
            let mut bytes = if little_endian {
                vec![0xff, 0xfe, 0x00, 0x00]
            } else {
                vec![0x00, 0x00, 0xfe, 0xff]
            };
            for code_point in text.chars().map(u32::from) {
                let encoded = if little_endian {
                    code_point.to_le_bytes()
                } else {
                    code_point.to_be_bytes()
                };
                bytes.extend_from_slice(&encoded);
            }
            Ok(bytes)
        }
        OutputFormat::TextUtf1 => Ok(to_utf1(text)),
        OutputFormat::TextUtf7 => Ok(to_utf7(text)),
        OutputFormat::TextUtf8Mod => Ok(encode_utf8_mod(text)),
        OutputFormat::TextUtfEBCDIC => Ok(encode_utf_ebcdic(text)),
        OutputFormat::Text | OutputFormat::TextUtf8NoBom => Ok(text.as_bytes().to_vec()),
        _ => Err(unsupported("txt", target)),
    }
}

fn text_encoding_error(message: impl Into<String>) -> ConvertError {
    ConvertError::TextEncoding(message.into())
}

fn utf1_length(character: char) -> usize {
    let code_point = character as u32;
    if code_point < 0xa0 {
        1
    } else if code_point < 0x4016 {
        2
    } else if code_point < 0x38e2e {
        3
    } else {
        5
    }
}

fn to_utf1(text: &str) -> Vec<u8> {
    let remainder = |value: u32| -> u8 {
        if value < 94 {
            (0x21 + value) as u8
        } else {
            (0x42 + value) as u8
        }
    };
    let mut output = Vec::new();
    for character in text.chars() {
        let code_point = character as u32;
        match utf1_length(character) {
            1 => output.push(code_point as u8),
            2 => {
                if code_point < 0x100 {
                    output.push(0xa0);
                    output.push(code_point as u8);
                } else {
                    let value = code_point - 0x100;
                    output.push((0xa1 + value / 190) as u8);
                    output.push(remainder(value % 190));
                }
            }
            3 => {
                let value = code_point - 0x4016;
                output.push((0xf6 + value / 190 / 190) as u8);
                output.push(remainder((value / 190) % 190));
                output.push(remainder(value % 190));
            }
            _ => {
                let value = code_point - 0x38e2e;
                output.push((0xfc + value / 190 / 190 / 190 / 190) as u8);
                output.push(remainder((value / 190 / 190 / 190) % 190));
                output.push(remainder((value / 190 / 190) % 190));
                output.push(remainder((value / 190) % 190));
                output.push(remainder(value % 190));
            }
        }
    }
    output
}

fn from_utf1(bytes: &[u8]) -> Result<String, ConvertError> {
    let mut result = String::new();
    let mut run = 0u32;
    let mut current = 0u32;
    let index = |byte: u8| -> u32 {
        if byte & 0x80 != 0 {
            u32::from(byte) - 0x42
        } else {
            u32::from(byte) - 0x21
        }
    };
    for &byte in bytes {
        if run > 0 {
            if (byte & 0x7f) < 0x20 || byte == 0x20 || byte == 0x7f {
                return Err(text_encoding_error(
                    "input UTF-1 bytestring is (probably) malformed.",
                ));
            }
            run -= 1;
            current += 190u32.pow(run) * index(byte);
            if run == 0 {
                result.push(char::from_u32(current).ok_or_else(|| {
                    text_encoding_error("input UTF-1 contains an invalid code point.")
                })?);
                current = 0;
            }
        } else {
            match byte {
                0x00..=0x9f => result.push(char::from(byte)),
                0xa0 => {
                    current = 0x42;
                    run = 1;
                }
                0xa1..=0xf5 => {
                    current = 0x100 + 190 * u32::from(byte - 0xa1);
                    run = 1;
                }
                0xf6..=0xfb => {
                    current = 0x4016 + 190 * 190 * u32::from(byte - 0xf6);
                    run = 2;
                }
                0xfc..=0xff => {
                    current = 0x38e2e + 190u32.pow(4) * u32::from(byte - 0xfc);
                    run = 4;
                }
            }
        }
    }
    if run > 0 {
        return Err(text_encoding_error("input UTF-1 bytestring is truncated."));
    }
    Ok(result)
}

fn utf7_direct(character: char) -> bool {
    matches!(
        character,
        'A'..='Z' | 'a'..='z' | ','..='9' | '\'' | '(' | ')' | ':' | '?' | ' ' | '\t' | '\r' | '\n'
    )
}

fn utf7_allowed_direct(byte: char) -> bool {
    matches!(
        byte as u32,
        0x09 | 0x0a | 0x0d | 0x20..=0x2a | 0x2c..=0x5b | 0x5d..=0x7d
    )
}

fn to_utf7(text: &str) -> Vec<u8> {
    use base64::Engine;
    let mut output = String::new();
    let mut pending: Vec<u8> = Vec::new();
    let flush = |output: &mut String, pending: &mut Vec<u8>| {
        if !pending.is_empty() {
            output.push('+');
            output.push_str(&base64::engine::general_purpose::STANDARD_NO_PAD.encode(&*pending));
            output.push('-');
            pending.clear();
        }
    };
    for character in text.chars() {
        if character == '+' {
            flush(&mut output, &mut pending);
            output.push_str("+-");
        } else if utf7_direct(character) {
            flush(&mut output, &mut pending);
            output.push(character);
        } else {
            let mut units = [0u16; 2];
            for unit in character.encode_utf16(&mut units) {
                pending.extend_from_slice(&unit.to_be_bytes());
            }
        }
    }
    flush(&mut output, &mut pending);
    output.into_bytes()
}

fn utf7_decode_base64(encoded: &str) -> Result<String, ConvertError> {
    use base64::Engine;
    let mut padded = encoded.to_owned();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(padded.as_bytes())
        .map_err(|_| text_encoding_error("malformed UTF-7 base64 sequence."))?;
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    Ok(String::from_utf16_lossy(&words))
}

fn from_utf7(bytes: &[u8]) -> Result<String, ConvertError> {
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();
    let mut pm = false;
    let mut buffer = String::new();
    for byte in bytes {
        let character = char::from(*byte);
        if pm {
            if character.is_ascii() && B64.contains(byte) {
                buffer.push(character);
            } else {
                pm = character == '+';
                if buffer.is_empty() {
                    if character == '-' {
                        result.push('+');
                    } else if character != '+' {
                        result.push(character);
                    }
                } else {
                    result.push_str(&utf7_decode_base64(&buffer)?);
                    if character != '-' && !pm {
                        result.push(character);
                    }
                }
                buffer.clear();
            }
        } else if character == '+' {
            pm = true;
        } else {
            if !utf7_allowed_direct(character) {
                return Err(text_encoding_error(format!(
                    "invalid character in UTF-7 input: {character:?}"
                )));
            }
            result.push(character);
        }
    }
    if pm && !buffer.is_empty() {
        result.push_str(&utf7_decode_base64(&buffer)?);
    }
    Ok(result)
}

fn utf8_mod_length(code_point: u32) -> usize {
    if code_point < 0xa0 {
        1
    } else if code_point < 0x400 {
        2
    } else if code_point < 0x4000 {
        3
    } else if code_point < 0x40000 {
        4
    } else {
        5
    }
}

fn encode_utf8_mod(text: &str) -> Vec<u8> {
    let mut output = Vec::new();
    for character in text.chars() {
        let code_point = character as u32;
        match utf8_mod_length(code_point) {
            1 => output.push(code_point as u8),
            2 => {
                let x = code_point & 31;
                let y = code_point >> 5;
                output.push((y | 192) as u8);
                output.push((x | 160) as u8);
            }
            3 => {
                let x = code_point & 31;
                let y = (code_point >> 5) & 31;
                let z = code_point >> 10;
                output.push((z | 224) as u8);
                output.push((y | 160) as u8);
                output.push((x | 160) as u8);
            }
            4 => {
                let x = code_point & 31;
                let y = (code_point >> 5) & 31;
                let z = (code_point >> 10) & 31;
                let w = code_point >> 15;
                output.push((w | 240) as u8);
                output.push((z | 160) as u8);
                output.push((y | 160) as u8);
                output.push((x | 160) as u8);
            }
            _ => {
                let x = code_point & 31;
                let y = (code_point >> 5) & 31;
                let z = (code_point >> 10) & 31;
                let w = (code_point >> 15) & 31;
                let r = code_point >> 20;
                output.push((r | 248) as u8);
                output.push((w | 160) as u8);
                output.push((z | 160) as u8);
                output.push((y | 160) as u8);
                output.push((x | 160) as u8);
            }
        }
    }
    output
}

fn decode_utf8_mod(bytes: &[u8]) -> Result<String, ConvertError> {
    let mut result = String::new();
    let mut run = 0u32;
    let mut value = 0u32;
    for &byte in bytes {
        let kind = (byte & 0xe0) >> 5;
        if run > 0 {
            if kind != 5 {
                return Err(text_encoding_error("expected continuation byte"));
            }
            run -= 1;
            value += u32::from(byte & 0x1f) << (5 * run);
            if run == 0 {
                result.push(char::from_u32(value).ok_or_else(|| {
                    text_encoding_error("UTF-8-Mod input contains an invalid code point.")
                })?);
                value = 0;
            }
        } else {
            if kind == 5 {
                return Err(text_encoding_error("unexpected continuation byte"));
            }
            if value != 0 {
                result.push(char::from_u32(value).ok_or_else(|| {
                    text_encoding_error("UTF-8-Mod input contains an invalid code point.")
                })?);
                value = 0;
            }
            if kind <= 4 {
                result.push(char::from(byte));
                continue;
            }
            match byte {
                0xc0..=0xdf => {
                    run = 1;
                    value = u32::from(byte & 0x1f) << 5;
                }
                0xe0..=0xef => {
                    run = 2;
                    value = u32::from(byte & 0x0f) << 10;
                }
                0xf0..=0xf7 => {
                    run = 3;
                    value = u32::from(byte & 0x07) << 15;
                }
                0xf8..=0xfb => {
                    run = 4;
                    value = u32::from(byte & 0x03) << 20;
                }
                _ => return Err(text_encoding_error("invalid lead byte")),
            }
        }
    }
    if run > 0 {
        return Err(text_encoding_error("expected continuation byte"));
    }
    if value != 0 {
        result.push(char::from_u32(value).ok_or_else(|| {
            text_encoding_error("UTF-8-Mod input contains an invalid code point.")
        })?);
    }
    Ok(result)
}

const TO_EBCDIC: [u8; 256] = [
    0, 1, 2, 3, 0x37, 0x2d, 0x2e, 0x2f, 0x16, 0x05, 0x15, 11, 12, 13, 14, 15, 16, 17, 18, 19, 0x3c,
    0x3d, 0x32, 0x26, 24, 25, 0x3f, 0x27, 28, 29, 30, 31, 0x40, 0x5a, 0x7f, 0x7b, 0x5b, 0x6c, 0x50,
    0x7d, 0x4d, 0x5d, 0x5c, 0x4e, 0x6b, 0x60, 0x4b, 0x61, 240, 241, 242, 243, 244, 245, 246, 247,
    248, 249, 0x7a, 0x5e, 0x4c, 0x7e, 0x6e, 0x6f, 0x7c, 193, 194, 195, 196, 197, 198, 199, 200,
    201, 209, 210, 211, 212, 213, 214, 215, 216, 217, 226, 227, 228, 229, 230, 231, 232, 233, 0xad,
    0xe0, 0xbd, 0x5f, 0x6d, 0x79, 129, 130, 131, 132, 133, 134, 135, 136, 137, 145, 146, 147, 148,
    149, 150, 151, 152, 153, 162, 163, 164, 165, 166, 167, 168, 169, 0xc0, 0x4f, 0xd0, 0xa1, 0x07,
    32, 33, 34, 35, 36, 37, 0x06, 0x17, 40, 41, 42, 43, 44, 0x09, 0x0a, 0x1b, 0x30, 0x31, 0x1a, 51,
    52, 53, 54, 0x08, 56, 57, 58, 59, 0x04, 0x14, 0x3e, 0xff, 65, 66, 67, 68, 69, 70, 71, 72, 73,
    74, 81, 82, 83, 84, 85, 86, 87, 88, 89, 98, 99, 100, 101, 102, 103, 104, 105, 106, 112, 113,
    114, 115, 116, 117, 118, 119, 120, 0x80, 138, 139, 140, 141, 142, 143, 0x90, 154, 155, 156,
    157, 158, 159, 0xa0, 170, 171, 172, 174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185,
    186, 187, 188, 190, 191, 202, 203, 204, 205, 206, 207, 218, 219, 220, 221, 222, 223, 0xe1, 234,
    235, 236, 237, 238, 239, 250, 251, 252, 253, 254,
];

fn encode_utf_ebcdic(text: &str) -> Vec<u8> {
    encode_utf8_mod(text)
        .into_iter()
        .map(|byte| TO_EBCDIC[usize::from(byte)])
        .collect()
}

fn decode_utf_ebcdic(bytes: &[u8]) -> Result<String, ConvertError> {
    let mut from_ebcdic = [0u8; 256];
    for (index, mapped) in TO_EBCDIC.iter().enumerate() {
        from_ebcdic[usize::from(*mapped)] = index as u8;
    }
    let mapped: Vec<u8> = bytes
        .iter()
        .map(|byte| from_ebcdic[usize::from(*byte)])
        .collect();
    decode_utf8_mod(&mapped)
}

#[cfg(test)]
mod tests {

    use super::{
        decode_text, decode_utf8_mod, decode_utf_ebcdic, encode_utf8_mod, encode_utf_ebcdic,
        from_utf1, from_utf7, to_utf1, to_utf7,
    };
    use crate::convert::convert_bytes;
    use crate::error::ConvertError;
    use crate::format::OutputFormat;
    #[test]
    fn converts_plain_text_to_json_string_and_back() {
        let json = convert_bytes("note.txt", b"hello\nworld", OutputFormat::Json).unwrap();
        assert_eq!(
            serde_json::from_slice::<String>(&json[0].bytes).unwrap(),
            "hello\nworld"
        );
        let text = convert_bytes("note.json", &json[0].bytes, OutputFormat::Text).unwrap();
        assert_eq!(text[0].bytes, b"hello\nworld");
    }
    #[test]
    fn converts_text_between_the_web_supported_unicode_encodings() {
        let content = "Hello 🌍";
        for target in [
            OutputFormat::TextUtf8NoBom,
            OutputFormat::TextUtf8Bom,
            OutputFormat::TextUtf16Le,
            OutputFormat::TextUtf16Be,
            OutputFormat::TextUtf32Le,
            OutputFormat::TextUtf32Be,
        ] {
            let encoded = convert_bytes("sample.txt", content.as_bytes(), target).unwrap();
            let decoded =
                convert_bytes("sample.txt", &encoded[0].bytes, OutputFormat::Text).unwrap();
            assert_eq!(decoded[0].bytes, content.as_bytes());
        }
    }

    #[test]
    fn converts_utf1_and_utf7_to_known_bytes() {
        let utf1 = convert_bytes("a.txt", "A\u{a0}".as_bytes(), OutputFormat::TextUtf1).unwrap();
        assert_eq!(utf1[0].bytes, [0x41, 0xa0, 0xa0]);
        assert_eq!(from_utf1(&utf1[0].bytes).unwrap(), "A\u{a0}");
        let utf7 = convert_bytes("a.txt", "Hi + ☺".as_bytes(), OutputFormat::TextUtf7).unwrap();
        assert_eq!(utf7[0].bytes, b"Hi +- +Jjo-");
        assert_eq!(from_utf7(&utf7[0].bytes).unwrap(), "Hi + ☺");
    }

    #[test]
    fn converts_utf8_mod_and_utf_ebcdic() {
        let mod_bytes = convert_bytes(
            "a.txt",
            "A\u{a1}\u{4016}".as_bytes(),
            OutputFormat::TextUtf8Mod,
        )
        .unwrap();
        assert_eq!(
            mod_bytes[0].bytes,
            [0x41, 0xc5, 0xa1, 0xf0, 0xb0, 0xa0, 0xb6]
        );
        assert_eq!(
            decode_utf8_mod(&mod_bytes[0].bytes).unwrap(),
            "A\u{a1}\u{4016}"
        );
        let ebcdic = convert_bytes("a.txt", "AB".as_bytes(), OutputFormat::TextUtfEBCDIC).unwrap();
        assert_eq!(ebcdic[0].bytes, [193, 194]);
        assert_eq!(decode_utf_ebcdic(&ebcdic[0].bytes).unwrap(), "AB");
    }

    #[test]
    fn detects_the_extra_unicode_encodings_from_their_bom() {
        let content = "Hello 🌍";
        let cases: [(&[u8], Vec<u8>); 4] = [
            (&[0xf7, 0x64, 0x4c], to_utf1(content)),
            (&[0x2b, 0x2f, 0x76, 0x38, 0x2d], to_utf7(content)),
            (&[0xf1, 0xbf, 0xb7, 0xbf], encode_utf8_mod(content)),
            (&[0xdd, 0x73, 0x66, 0x73], encode_utf_ebcdic(content)),
        ];
        for (bom, body) in cases {
            let mut bytes = bom.to_vec();
            bytes.extend_from_slice(&body);
            assert_eq!(decode_text(&bytes).unwrap(), content);
        }
    }
    #[test]
    fn rejects_invalid_unicode_code_points_in_utf32_text() {
        let input = [0xff, 0xfe, 0x00, 0x00, 0x00, 0xd8, 0x00, 0x00];
        assert!(matches!(
            convert_bytes("sample.txt", &input, OutputFormat::Text),
            Err(ConvertError::InvalidUnicodeCodePoint(0xd800))
        ));
    }
}

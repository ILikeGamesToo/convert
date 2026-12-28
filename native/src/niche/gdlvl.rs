// SPDX-License-Identifier: GPL-2.0-or-later

//! Geometry Dash level formats: plain `.gmd`, zipped `.gmd2` and the
//! base64url-gzip `.gdlvl`.

use crate::archive::{create_zip, gunzip_bytes, gzip_bytes};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;
use std::io::{Cursor, Read};

fn gdlvl_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Gdlvl(message.into())
}

fn base64url_decode(text: &str) -> Result<Vec<u8>, ConvertError> {
    let mut output = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err(gdlvl_error("invalid base64url character")),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Ok(output)
}

fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        output.push(TABLE[(first >> 2) as usize] as char);
        output.push(TABLE[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            output.push(TABLE[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            output.push('=');
        }
        if chunk.len() > 2 {
            output.push(TABLE[(third & 0x3f) as usize] as char);
        } else {
            output.push('=');
        }
    }
    output
}

fn read_gmd2(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input))
        .map_err(|error| gdlvl_error(format!("could not open the gmd2 archive: {error}")))?;
    let mut file = archive
        .by_name("level.data")
        .map_err(|_| gdlvl_error("the gmd2 file did not have level.data"))?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    Ok(data)
}

fn write_gmd2(data: &[u8]) -> Result<Vec<u8>, ConvertError> {
    create_zip(
        &[
            (std::path::PathBuf::from("level.meta"), b"{}".to_vec()),
            (std::path::PathBuf::from("level.data"), data.to_vec()),
        ],
        None,
    )
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if !matches!(extension, "gmd" | "gmd2" | "gdlvl") {
        return Ok(None);
    }
    if !matches!(
        target,
        OutputFormat::Gmd | OutputFormat::Gmd2 | OutputFormat::Gdlvl
    ) {
        return Ok(None);
    }
    let data = match extension {
        "gmd" => input.to_vec(),
        "gmd2" => read_gmd2(input)?,
        "gdlvl" => {
            let compressed = base64url_decode(&String::from_utf8_lossy(input))?;
            gunzip_bytes(&compressed)?
        }
        _ => unreachable!(),
    };
    let bytes = match target {
        OutputFormat::Gmd => data,
        OutputFormat::Gmd2 => write_gmd2(&data)?,
        OutputFormat::Gdlvl => {
            let compressed = gzip_bytes(&data, None)?;
            base64url_encode(&compressed).into_bytes()
        }
        _ => unreachable!(),
    };
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_between_gmd_gmd2_and_gdlvl() {
        let data = b"kS38,1_40_2_125_3_255_11_255_12_255_13_255_4_-1_6_1000_7_1_15_1_18_0_8_1|,kA13,0,kA15,0";
        let gmd2 = try_convert("level.gmd", data, "gmd", OutputFormat::Gmd2)
            .unwrap()
            .unwrap();
        assert!(gmd2[0].bytes.starts_with(b"PK"));
        let gdlvl = try_convert("level.gmd2", &gmd2[0].bytes, "gmd2", OutputFormat::Gdlvl)
            .unwrap()
            .unwrap();
        let back = try_convert("level.gdlvl", &gdlvl[0].bytes, "gdlvl", OutputFormat::Gmd)
            .unwrap()
            .unwrap();
        assert_eq!(back[0].bytes, data);
    }
}

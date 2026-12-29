use std::io::{Cursor, Read, Write};

use base64::Engine as _;

use crate::error::ConvertError;
use crate::format::OutputFormat;

fn scratch_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "Scratch project",
        message: message.into(),
    }
}

fn base85_value_v1(code: u8) -> Option<u32> {
    if code == 0x7e {
        Some(u32::from(0x5cu8 - 0x29))
    } else if (0x29..=0x7d).contains(&code) {
        Some(u32::from(code - 0x29))
    } else {
        None
    }
}

fn base85_value_html_safe(code: u8) -> Option<u32> {
    let code = match code {
        0x28 => 0x3c,
        0x29 => 0x3e,
        other => other,
    };
    if (0x2a..=0x7e).contains(&code) {
        Some(u32::from(code - 0x2a))
    } else {
        None
    }
}

fn decode_base85_groups(
    data: &str,
    byte_length: usize,
    value: fn(u8) -> Option<u32>,
) -> Result<Vec<u8>, ConvertError> {
    let bytes = data.as_bytes();
    let groups = bytes.len() / 5;
    let mut output = vec![0u8; groups * 4];
    for (group, chunk) in bytes.as_chunks::<5>().0.iter().enumerate() {
        let mut number = 0u64;
        let mut multiplier = 1u64;
        for &byte in chunk {
            let digit =
                value(byte).ok_or_else(|| scratch_error("the embedded base85 data is invalid"))?;
            number += u64::from(digit) * multiplier;
            multiplier *= 85;
        }
        output[group * 4..group * 4 + 4].copy_from_slice(&(number as u32).to_le_bytes());
    }
    if byte_length > output.len() {
        return Err(scratch_error(
            "the embedded base85 data is shorter than its length header",
        ));
    }
    output.truncate(byte_length);
    Ok(output)
}

fn decode_base85_with_length_header(data: &str) -> Result<Vec<u8>, ConvertError> {
    let comma = data
        .find(',')
        .ok_or_else(|| scratch_error("the embedded base85 data has no length header"))?;
    let header = &data[..comma];
    let payload = &data[comma + 1..];
    if header.is_empty() {
        return Err(scratch_error(
            "the embedded base85 data has an empty length header",
        ));
    }
    if header.bytes().all(|byte| byte.is_ascii_digit()) {
        let byte_length = header
            .parse::<usize>()
            .map_err(|_| scratch_error("the embedded base85 length header is invalid"))?;
        if data.contains('\\') {
            decode_base85_groups(payload, byte_length, base85_value_html_safe)
        } else {
            decode_base85_groups(payload, byte_length, base85_value_v1)
        }
    } else {
        let mut digits = String::with_capacity(header.len());
        for character in header.chars() {
            let code = character as u32;
            if code < 49 {
                return Err(scratch_error(
                    "the embedded base85 length header is invalid",
                ));
            }
            let digit = char::from_u32(code - 49)
                .ok_or_else(|| scratch_error("the embedded base85 length header is invalid"))?;
            digits.push(digit);
        }
        let byte_length = digits
            .parse::<usize>()
            .map_err(|_| scratch_error("the embedded base85 length header is invalid"))?;
        decode_base85_groups(payload, byte_length, base85_value_html_safe)
    }
}

fn decode_base85_without_length_header(data: &str, length: usize) -> Result<Vec<u8>, ConvertError> {
    decode_base85_groups(data, length, base85_value_html_safe)
}

fn decode_base64(data: &str) -> Result<Vec<u8>, ConvertError> {
    let cleaned: String = data
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&cleaned))
        .map_err(|_| scratch_error("the embedded base64 data is invalid"))
}

fn decode_data_uri(uri: &str) -> Result<Vec<u8>, ConvertError> {
    let (_, encoded) = uri
        .split_once(";base64,")
        .ok_or_else(|| scratch_error("the embedded data URI is not base64"))?;
    decode_base64(encoded)
}

fn find_after(text: &str, start: usize, needle: &str) -> Option<usize> {
    text.get(start..)?.find(needle).map(|offset| start + offset)
}

fn extract_quoted(text: &str, start: usize, quote: char) -> Option<(&str, usize)> {
    let rest = text.get(start..)?;
    let end = rest.find(quote)?;
    Some((&rest[..end], start + end + 1))
}

fn decode_decode_chunk(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let mut chunks = Vec::new();
    let mut total_length = 0usize;
    let mut cursor = 0usize;
    let mut found = false;
    while let Some(offset) = text[cursor..].find("<script data=\"") {
        let tag_start = cursor + offset;
        let data_start = tag_start + "<script data=\"".len();
        let Some((data, after_quote)) = extract_quoted(text, data_start, '"') else {
            cursor = data_start;
            continue;
        };
        let rest = &text[after_quote..];
        let Some(rest) = rest.strip_prefix(">decodeChunk(") else {
            cursor = after_quote;
            continue;
        };
        let Some(close) = rest.find(')') else {
            cursor = after_quote;
            continue;
        };
        let Ok(length) = rest[..close].parse::<usize>() else {
            cursor = after_quote;
            continue;
        };
        let after_close = &rest[close + 1..];
        if !after_close.starts_with("</script>") {
            cursor = after_quote;
            continue;
        }
        found = true;
        chunks.push(data);
        total_length = total_length.saturating_add(length);
        cursor = after_quote + close + 1 + "</script>".len();
    }
    if !found {
        return None;
    }
    let combined = chunks.concat();
    Some(decode_base85_without_length_header(&combined, total_length))
}

fn decode_p4_project_script(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let mut chunks = Vec::new();
    let mut cursor = 0usize;
    let mut found = false;
    while let Some(offset) = text[cursor..].find("<script type=\"p4-project\">") {
        let start = cursor + offset + "<script type=\"p4-project\">".len();
        let Some(end) = find_after(text, start, "</script>") else {
            break;
        };
        chunks.push(&text[start..end]);
        found = true;
        cursor = end + "</script>".len();
    }
    if !found {
        return None;
    }
    Some(decode_base85_with_length_header(&chunks.concat()))
}

fn decode_p4_encoded_script(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let needle = "<script id=\"p4-encoded-project-data\" type=\"p4-encoded-project-data\">";
    let start = text.find(needle)? + needle.len();
    let end = find_after(text, start, "</script>")?;
    Some(decode_base85_with_length_header(&text[start..end]))
}

fn decode_base85decode_call(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let needle = "const result = base85decode(\"";
    let start = text.find(needle)? + needle.len();
    let (data, _) = extract_quoted(text, start, '"')?;
    Some(decode_base85_with_length_header(data))
}

fn decode_data_uri_patterns(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let prefixes = [
        "const getProjectData = () => fetch(\"",
        "var project = '",
        "window.__PACKAGER__ = {\n    projectData: \"",
    ];
    for prefix in prefixes {
        if let Some(start) = text.find(prefix) {
            let quote = prefix.chars().last().unwrap_or('"');
            if let Some((uri, _)) = extract_quoted(text, start + prefix.len(), quote) {
                return Some(decode_data_uri(uri));
            }
        }
    }
    let mut cursor = 0usize;
    while let Some(offset) = text[cursor..].find("FILE = \"") {
        let line_start = cursor + offset;
        let at_line_start = line_start == 0
            || text[..line_start]
                .chars()
                .next_back()
                .is_some_and(|character| character == '\n' || character == '\r');
        let value_start = line_start + "FILE = \"".len();
        if at_line_start {
            if let Some((uri, _)) = extract_quoted(text, value_start, '"') {
                return Some(decode_data_uri(uri));
            }
        }
        cursor = value_start;
    }
    None
}

fn build_zip_from_assets(
    assets: &serde_json::Map<String, serde_json::Value>,
) -> Result<Vec<u8>, ConvertError> {
    if assets.contains_key("file") {
        return Err(scratch_error(
            "Scratch 1 projects embedded in HTML are not supported",
        ));
    }
    let mut entries = Vec::new();
    for (name, value) in assets {
        let Some(uri) = value.as_str() else {
            continue;
        };
        let bytes = decode_data_uri(uri)?;
        let entry_name = if name == "project" {
            "project.json".to_owned()
        } else {
            name.clone()
        };
        entries.push((entry_name, bytes));
    }
    if !entries.iter().any(|(name, _)| name == "project.json") {
        return Err(scratch_error("the HTML does not contain a Scratch project"));
    }
    crate::archive::create_zip(
        &entries
            .into_iter()
            .map(|(name, bytes)| (std::path::PathBuf::from(name), bytes))
            .collect::<Vec<_>>(),
        None,
    )
}

fn decode_htmlifier_options(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let needle = "const initOptions = ";
    let start = text.find(needle)? + needle.len();
    let end = find_after(text, start, "\ninit(initOptions)")?;
    let json = text[start..end].trim();
    let value: serde_json::Value = match serde_json::from_str(json) {
        Ok(value) => value,
        Err(error) => {
            return Some(Err(scratch_error(format!(
                "could not read the HTMLifier options: {error}"
            ))))
        }
    };
    let Some(assets) = value.get("assets").and_then(|assets| assets.as_object()) else {
        return Some(Err(scratch_error("the HTMLifier options have no assets")));
    };
    Some(build_zip_from_assets(assets))
}

fn decode_htmlifier_legacy(text: &str) -> Option<Result<Vec<u8>, ConvertError>> {
    let project_needle = "PROJECT_JSON = \"";
    let project_start = text.find(project_needle)? + project_needle.len();
    let (project_uri, _) = extract_quoted(text, project_start, '"')?;
    let project = match decode_data_uri(project_uri) {
        Ok(bytes) => bytes,
        Err(error) => return Some(Err(error)),
    };
    let assets_needle = "ASSETS = ";
    let assets_start = text.find(assets_needle)? + assets_needle.len();
    let rest = text[assets_start..]
        .strip_prefix('(')
        .unwrap_or(&text[assets_start..]);
    let end = rest.find('}')? + 1;
    let assets: serde_json::Value = match serde_json::from_str(&rest[..end]) {
        Ok(value) => value,
        Err(error) => {
            return Some(Err(scratch_error(format!(
                "could not read the HTMLifier assets: {error}"
            ))))
        }
    };
    let Some(assets) = assets.as_object() else {
        return Some(Err(scratch_error("the HTMLifier assets are not an object")));
    };
    let mut entries = vec![("project.json".to_owned(), project)];
    for (name, value) in assets {
        let Some(uri) = value.as_str() else {
            continue;
        };
        match decode_data_uri(uri) {
            Ok(bytes) => entries.push((name.clone(), bytes)),
            Err(error) => return Some(Err(error)),
        }
    }
    Some(crate::archive::create_zip(
        &entries
            .into_iter()
            .map(|(name, bytes)| (std::path::PathBuf::from(name), bytes))
            .collect::<Vec<_>>(),
        None,
    ))
}

fn normalize_project_blob(blob: &[u8]) -> Result<Vec<u8>, ConvertError> {
    if blob.starts_with(b"PK\x03\x04") || blob.starts_with(b"PK\x05\x06") {
        let mut archive = zip::ZipArchive::new(Cursor::new(blob))
            .map_err(|error| scratch_error(format!("could not read the embedded ZIP: {error}")))?;
        let mut entries = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            let entry = archive.by_index(index).map_err(|error| {
                scratch_error(format!("could not read the embedded ZIP: {error}"))
            })?;
            if !entry.is_dir() {
                entries.push((index, entry.name().to_owned()));
            }
        }
        if entries.iter().any(|(_, name)| name == "project.json") {
            return Ok(blob.to_vec());
        }
        if let Some((_, project_name)) = entries
            .iter()
            .find(|(_, name)| name.ends_with("/project.json"))
        {
            let prefix = &project_name[..project_name.len() - "project.json".len()];
            let mut extracted = Vec::new();
            for (index, name) in &entries {
                if let Some(relative) = name.strip_prefix(prefix) {
                    let mut entry = archive.by_index(*index).map_err(|error| {
                        scratch_error(format!("could not read the embedded ZIP: {error}"))
                    })?;
                    let mut bytes = Vec::new();
                    entry.read_to_end(&mut bytes).map_err(|error| {
                        scratch_error(format!("could not read the embedded ZIP: {error}"))
                    })?;
                    extracted.push((std::path::PathBuf::from(relative), bytes));
                }
            }
            return crate::archive::create_zip(&extracted, None);
        }
        if let Some((index, _)) = entries
            .iter()
            .find(|(_, name)| name == "project.zip" || name.ends_with("/project.zip"))
        {
            let mut entry = archive.by_index(*index).map_err(|error| {
                scratch_error(format!("could not read the embedded ZIP: {error}"))
            })?;
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|error| {
                scratch_error(format!("could not read the embedded ZIP: {error}"))
            })?;
            return normalize_project_blob(&bytes);
        }
        if entries
            .iter()
            .any(|(_, name)| name == "project" || name.ends_with("/project"))
        {
            return Err(scratch_error(
                "Scratch 1 projects embedded in HTML are not supported",
            ));
        }
        return Err(scratch_error(
            "the embedded ZIP does not contain a Scratch project",
        ));
    }
    let trimmed = blob
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|start| &blob[start..])
        .unwrap_or(blob);
    if trimmed.starts_with(b"{") {
        let value: serde_json::Value = serde_json::from_slice(trimmed).map_err(|error| {
            scratch_error(format!("could not read the embedded project JSON: {error}"))
        })?;
        if value.get("targets").is_some() {
            let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer
                .start_file("project.json", options)
                .map_err(|error| {
                    scratch_error(format!("could not write the Scratch project: {error}"))
                })?;
            writer.write_all(trimmed).map_err(|error| {
                scratch_error(format!("could not write the Scratch project: {error}"))
            })?;
            return writer
                .finish()
                .map(|cursor| cursor.into_inner())
                .map_err(|error| {
                    scratch_error(format!("could not write the Scratch project: {error}"))
                });
        }
        if value.get("objName").is_some() {
            return Err(scratch_error(
                "Scratch 2 projects embedded in HTML are not supported",
            ));
        }
        return Err(scratch_error(
            "the embedded JSON is not a Scratch 3 project",
        ));
    }
    Err(scratch_error(
        "the HTML does not contain a recognizable Scratch project",
    ))
}

pub(crate) fn html_to_sb3(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let text = String::from_utf8_lossy(input);
    let candidates: [Option<Result<Vec<u8>, ConvertError>>; 7] = [
        decode_decode_chunk(&text),
        decode_p4_project_script(&text),
        decode_p4_encoded_script(&text),
        decode_base85decode_call(&text),
        decode_data_uri_patterns(&text),
        decode_htmlifier_options(&text),
        decode_htmlifier_legacy(&text),
    ];
    if let Some(candidate) = candidates.into_iter().flatten().next() {
        let blob = candidate?;
        return normalize_project_blob(&blob);
    }
    Err(scratch_error(
        "the HTML does not contain a recognizable Scratch project",
    ))
}

pub(crate) fn convert_to_sb3(
    _input_name: &str,
    input: &[u8],
    extension: &str,
) -> Result<Vec<u8>, ConvertError> {
    match extension {
        "html" | "htm" | "xhtml" => html_to_sb3(input),
        "sb3" | "zip" => normalize_project_blob(input),
        _ => Err(ConvertError::Unsupported {
            input_extension: extension.to_owned(),
            target: OutputFormat::Sb3.label(),
        }),
    }
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: crate::options::ConversionOptions,
) -> Result<Option<Vec<crate::convert::ConvertedFile>>, ConvertError> {
    if target != OutputFormat::Sb3 {
        return Ok(None);
    }
    let bytes = convert_to_sb3(input_name, input, extension)?;
    Ok(Some(vec![crate::convert::ConvertedFile {
        name: crate::shared::output_name(input_name, target.extension()),
        bytes,
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_base85_v4(data: &[u8]) -> String {
        let mut output = String::new();
        for chunk in data.chunks(4) {
            let mut number = 0u32;
            for (index, byte) in chunk.iter().enumerate() {
                number |= u32::from(*byte) << (index * 8);
            }
            let mut digits = [0u8; 5];
            for digit in &mut digits {
                *digit = (number % 85) as u8;
                number /= 85;
            }
            for digit in digits {
                let mut code = digit + 0x2a;
                if code == 0x3c {
                    code = 0x28;
                } else if code == 0x3e {
                    code = 0x29;
                }
                output.push(char::from(code));
            }
        }
        output
    }

    fn sample_sb3() -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("project.json", options).unwrap();
        writer
            .write_all(br#"{"targets":[],"monitors":[],"extensions":[],"meta":{"semver":"3.0.0"}}"#)
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn decodes_turbowarp_chunked_base85() {
        let project = sample_sb3();
        let encoded = encode_base85_v4(&project);
        let (first, second) = encoded.split_at(encoded.len() / 2);
        let html = format!(
            "<script data=\"{first}\">decodeChunk({})</script><script data=\"{second}\">decodeChunk({})</script>",
            project.len() / 2,
            project.len() - project.len() / 2
        );
        let result = html_to_sb3(html.as_bytes()).unwrap();
        assert_eq!(result, project);
    }

    #[test]
    fn decodes_data_uri_packager_html() {
        let project = sample_sb3();
        let uri = format!(
            "data:application/octet-stream;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&project)
        );
        let html = format!("const getProjectData = () => fetch(\"{uri}\");");
        let result = html_to_sb3(html.as_bytes()).unwrap();
        assert_eq!(result, project);
    }

    #[test]
    fn wraps_raw_project_json() {
        let json = br#"{"targets":[],"monitors":[],"extensions":[],"meta":{"semver":"3.0.0"}}"#;
        let result = normalize_project_blob(json).unwrap();
        let mut archive = zip::ZipArchive::new(Cursor::new(result)).unwrap();
        let mut entry = archive.by_name("project.json").unwrap();
        let mut content = String::new();
        entry.read_to_string(&mut content).unwrap();
        assert!(content.contains("\"targets\""));
    }

    #[test]
    fn rejects_scratch_two_json() {
        let error = normalize_project_blob(br#"{"objName":"Stage"}"#).unwrap_err();
        assert!(error.to_string().contains("Scratch 2"));
    }
}

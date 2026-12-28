// SPDX-License-Identifier: GPL-2.0-or-later

//! CSV, JSON, YAML and TOML conversions.

use crate::error::ConvertError;
use quick_xml::events::Event;
use quick_xml::{Reader as XmlReader, XmlVersion};
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashSet};

pub(crate) fn csv_to_json(text: &str) -> Result<serde_json::Value, ConvertError> {
    csv_to_json_with_delimiter(text, b',')
}

pub(crate) fn csv_to_json_with_delimiter(
    text: &str,
    delimiter: u8,
) -> Result<serde_json::Value, ConvertError> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let headers = reader.headers()?.clone();
    let mut seen_headers = HashSet::new();
    for header in &headers {
        if !seen_headers.insert(header) {
            return Err(ConvertError::DuplicateCsvHeader);
        }
    }

    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record?;
        let mut object = serde_json::Map::new();
        for (header, value) in headers.iter().zip(record.iter()) {
            object.insert(
                header.to_owned(),
                serde_json::Value::String(value.to_owned()),
            );
        }
        rows.push(serde_json::Value::Object(object));
    }
    Ok(serde_json::Value::Array(rows))
}

pub(crate) fn json_to_csv(value: &serde_json::Value) -> Result<Vec<u8>, ConvertError> {
    let rows = value.as_array().ok_or(ConvertError::JsonNotTabular)?;
    if rows.is_empty() {
        return Err(ConvertError::JsonNotTabular);
    }

    let mut headers = BTreeSet::new();
    for row in rows {
        let object = row.as_object().ok_or(ConvertError::JsonNotTabular)?;
        headers.extend(object.keys().cloned());
    }
    if headers.is_empty() {
        return Err(ConvertError::JsonNotTabular);
    }
    let headers: Vec<_> = headers.into_iter().collect();

    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(&headers)?;
    for row in rows {
        let object = row.as_object().ok_or(ConvertError::JsonNotTabular)?;
        let record: Vec<String> = headers
            .iter()
            .map(|header| match object.get(header) {
                None | Some(serde_json::Value::Null) => String::new(),
                Some(serde_json::Value::String(value)) => value.clone(),
                Some(value) => value.to_string(),
            })
            .collect();
        writer.write_record(record)?;
    }
    writer.flush()?;
    Ok(writer.into_inner().map_err(|error| error.into_error())?)
}

pub(crate) fn text_to_csv(text: &str) -> Result<Vec<u8>, ConvertError> {
    let mut writer = csv::Writer::from_writer(Vec::new());
    writer.write_record(["text"])?;
    for line in text.lines() {
        writer.write_record([line])?;
    }
    writer.flush()?;
    Ok(writer.into_inner().map_err(|error| error.into_error())?)
}

pub(crate) fn parse_data_to_json(
    extension: &str,
    text: &str,
) -> Result<serde_json::Value, ConvertError> {
    match extension {
        "json" | "har" => Ok(serde_json::from_str(text)?),
        "json5" => parse_json5(text),
        "jsonc" => parse_jsonc(text),
        "jsonl" => parse_jsonl(text),
        "ini" => parse_ini(text),
        "yaml" | "yml" => Ok(serde_yaml_ng::from_str(text)?),
        "toml" => {
            let value: toml::Value = toml::from_str(text)?;
            Ok(toml_to_json(value))
        }
        "csv" => csv_to_json(text),
        "tsv" => csv_to_json_with_delimiter(text, b'\t'),
        "xml" => xml_to_json(text),
        "toon" => parse_toon(text),
        "lang" => lang_to_json(text),
        _ => Ok(serde_json::Value::String(text.to_owned())),
    }
}

/// Parses a data input to a JSON value. BSON and protobuf are binary and are
/// decoded from the raw bytes; every other data format is UTF-8 text.
pub(crate) fn parse_data_bytes_to_json(
    extension: &str,
    input: &[u8],
) -> Result<serde_json::Value, ConvertError> {
    match extension {
        "bson" => bson_to_json(input),
        "pbf" => pbf_to_json(input),
        _ => {
            let text = crate::text::decode_data_text(input)?;
            parse_data_to_json(extension, &text)
        }
    }
}

pub(crate) fn toml_to_json(value: toml::Value) -> serde_json::Value {
    match value {
        toml::Value::String(value) => serde_json::Value::String(value),
        toml::Value::Integer(value) => serde_json::Value::Number(value.into()),
        toml::Value::Float(value) => serde_json::Number::from_f64(value)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        toml::Value::Boolean(value) => serde_json::Value::Bool(value),
        toml::Value::Datetime(value) => serde_json::Value::String(value.to_string()),
        toml::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(toml_to_json).collect())
        }
        toml::Value::Table(table) => serde_json::Value::Object(
            table
                .into_iter()
                .map(|(key, value)| (key, toml_to_json(value)))
                .collect(),
        ),
    }
}

pub(crate) fn json_to_toml(value: &serde_json::Value) -> Result<String, ConvertError> {
    let object = value.as_object().ok_or(ConvertError::TomlNotTabular)?;
    Ok(toml::to_string_pretty(&json_object_to_toml(object))?)
}

pub(crate) fn json_object_to_toml(
    object: &serde_json::Map<String, serde_json::Value>,
) -> toml::Table {
    object
        .iter()
        .filter_map(|(key, value)| json_to_toml_value(value).map(|value| (key.to_owned(), value)))
        .collect()
}

pub(crate) fn json_to_toml_value(value: &serde_json::Value) -> Option<toml::Value> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(value) => Some(toml::Value::Boolean(*value)),
        serde_json::Value::Number(value) => value
            .as_i64()
            .map(toml::Value::Integer)
            .or_else(|| value.as_f64().map(toml::Value::Float)),
        serde_json::Value::String(value) => Some(toml::Value::String(value.to_owned())),
        serde_json::Value::Array(values) => Some(toml::Value::Array(
            values.iter().filter_map(json_to_toml_value).collect(),
        )),
        serde_json::Value::Object(object) => Some(toml::Value::Table(json_object_to_toml(object))),
    }
}

// ---- XML ---------------------------------------------------------------

#[derive(Debug)]
struct XmlElement {
    tag: String,
    attributes: Vec<(String, String)>,
    children: Vec<XmlChild>,
}

#[derive(Debug)]
enum XmlChild {
    Text(String),
    Element(XmlElement),
}

fn xml_attributes(element: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    element
        .attributes()
        .flatten()
        .map(|attribute| {
            let key = attribute.key.as_ref().to_owned();
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map(|value| value.into_owned())
                .unwrap_or_default();
            (key, value)
        })
        .collect()
}

fn flush_xml_text(element: &mut XmlElement, pending: &mut String) {
    let text = pending.trim();
    if !text.is_empty() {
        element.children.push(XmlChild::Text(text.to_owned()));
    }
    pending.clear();
}

/// Parses XML into the same shape the website's `parseXML` produces: an array
/// of root elements, each an object with `_tag`, its attributes as keys, and a
/// `_children` array of text strings and child elements.
pub(crate) fn xml_to_json(text: &str) -> Result<Value, ConvertError> {
    let mut reader = XmlReader::from_str(text);
    let mut stack: Vec<XmlElement> = Vec::new();
    let mut roots: Vec<XmlElement> = Vec::new();
    let mut pending = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                if let Some(top) = stack.last_mut() {
                    flush_xml_text(top, &mut pending);
                }
                let tag = element.name().as_ref().to_owned();
                stack.push(XmlElement {
                    tag,
                    attributes: xml_attributes(&element),
                    children: Vec::new(),
                });
            }
            Ok(Event::Empty(element)) => {
                if let Some(top) = stack.last_mut() {
                    flush_xml_text(top, &mut pending);
                }
                let tag = element.name().as_ref().to_owned();
                let node = XmlElement {
                    tag,
                    attributes: xml_attributes(&element),
                    children: Vec::new(),
                };
                match stack.last_mut() {
                    Some(top) => top.children.push(XmlChild::Element(node)),
                    None => roots.push(node),
                }
            }
            Ok(Event::End(_)) => {
                if let Some(mut element) = stack.pop() {
                    flush_xml_text(&mut element, &mut pending);
                    match stack.last_mut() {
                        Some(top) => top.children.push(XmlChild::Element(element)),
                        None => roots.push(element),
                    }
                }
            }
            Ok(Event::Text(element)) => {
                pending.push_str(&element.xml10_content());
            }
            Ok(Event::CData(element)) => {
                pending.push_str(element.as_ref());
            }
            Ok(Event::GeneralRef(reference)) => match reference.resolve_char_ref() {
                Ok(Some(character)) => pending.push(character),
                Ok(None) => match reference.as_ref() {
                    "amp" => pending.push('&'),
                    "lt" => pending.push('<'),
                    "gt" => pending.push('>'),
                    "quot" => pending.push('"'),
                    "apos" => pending.push('\''),
                    _ => {}
                },
                Err(_) => {}
            },
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => return Err(ConvertError::Xml(error.to_string())),
        }
    }
    if !stack.is_empty() {
        return Err(ConvertError::Xml(
            "the document has unclosed elements".to_owned(),
        ));
    }
    Ok(Value::Array(
        roots.iter().map(xml_element_to_json).collect(),
    ))
}

fn xml_element_to_json(element: &XmlElement) -> Value {
    let mut object = Map::new();
    object.insert("_tag".to_owned(), Value::String(element.tag.clone()));
    for (key, value) in &element.attributes {
        object.insert(key.clone(), Value::String(value.clone()));
    }
    let children = element
        .children
        .iter()
        .map(|child| match child {
            XmlChild::Text(text) => Value::String(text.clone()),
            XmlChild::Element(element) => xml_element_to_json(element),
        })
        .collect();
    object.insert("_children".to_owned(), Value::Array(children));
    Value::Object(object)
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            character => out.push(character),
        }
    }
    out
}

fn is_xml_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_alphabetic() || first == '_')
        && characters
            .all(|character| character.is_alphanumeric() || matches!(character, '_' | '.' | '-'))
}

fn xml_tags(name: &str) -> (String, String) {
    if is_xml_name(name) {
        (format!("<{name}>"), format!("</{name}>"))
    } else {
        (
            format!("<Item key=\"{}\">", xml_escape(name)),
            "</Item>".to_owned(),
        )
    }
}

/// Serializes JSON to XML with the same rules as the website's `fromJson`
/// handler: arrays become repeated `<Item>` elements, objects become elements
/// with one child per key, and a parsed-XML object (`_tag` + `_children`) is
/// written back with its original tag.
pub(crate) fn json_to_xml(value: &Value) -> String {
    let mut out = String::new();
    write_xml_value(value, None, &mut out);
    out
}

fn write_xml_value(value: &Value, tag_name: Option<&str>, out: &mut String) {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            let text = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let text = xml_escape(&text);
            if let Some(tag) = tag_name {
                let (open, close) = xml_tags(tag);
                out.push_str(&open);
                out.push_str(&text);
                out.push_str(&close);
            } else {
                out.push_str(&text);
            }
        }
        Value::Array(items) => {
            let tag = tag_name.unwrap_or("Array");
            let (open, close) = xml_tags(tag);
            out.push_str(&open);
            for item in items {
                write_xml_value(item, Some("Item"), out);
            }
            out.push_str(&close);
        }
        Value::Object(object) => {
            let xml_tag = object
                .get("_tag")
                .and_then(Value::as_str)
                .filter(|_| object.get("_children").is_some_and(Value::is_array));
            let tag = tag_name.or(xml_tag).unwrap_or("Object");
            let (open, close) = xml_tags(tag);
            out.push_str(&open);
            for (key, child) in object {
                if xml_tag.is_some() && matches!(key.as_str(), "_tag" | "_children") {
                    continue;
                }
                write_xml_value(child, Some(key), out);
            }
            if xml_tag.is_some() {
                if let Some(children) = object.get("_children").and_then(Value::as_array) {
                    for child in children {
                        write_xml_value(child, None, out);
                    }
                }
            }
            out.push_str(&close);
        }
    }
}

fn xml_child_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(object) => {
            if let Some(children) = object.get("_children").and_then(Value::as_array) {
                let text = children
                    .iter()
                    .filter_map(|child| match child {
                        Value::String(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("");
                if !text.is_empty() {
                    return text;
                }
            }
            value.to_string()
        }
        other => other.to_string(),
    }
}

fn xml_element_row(value: &Value) -> Value {
    let Some(object) = value.as_object() else {
        return value.clone();
    };
    let Some(children) = object.get("_children").and_then(Value::as_array) else {
        return value.clone();
    };
    let mut row = Map::new();
    for child in children {
        let Some(child_object) = child.as_object() else {
            continue;
        };
        let Some(tag) = child_object.get("_tag").and_then(Value::as_str) else {
            continue;
        };
        row.insert(tag.to_owned(), Value::String(xml_child_text(child)));
    }
    if row.is_empty() {
        value.clone()
    } else {
        Value::Object(row)
    }
}

/// Converts XML to a tabular JSON array suitable for CSV: repeated root
/// elements become rows, and a single wrapper element whose children share a
/// tag is unwrapped to those children.
pub(crate) fn xml_to_rows(value: &Value) -> Value {
    let Some(items) = value.as_array() else {
        return value.clone();
    };
    if items.len() == 1 {
        if let Some(children) = items[0]
            .as_object()
            .and_then(|object| object.get("_children"))
            .and_then(Value::as_array)
        {
            if !children.is_empty() && children.iter().all(|child| child.is_object()) {
                return Value::Array(children.iter().map(xml_element_row).collect());
            }
        }
    }
    Value::Array(items.iter().map(xml_element_row).collect())
}

// ---- JSON5, JSONC, JSON Lines, INI, BSON, TOON, PBF and Minecraft .lang ----

pub(crate) fn parse_json5(text: &str) -> Result<Value, ConvertError> {
    json5::from_str(text).map_err(|error| ConvertError::Json5(error.to_string()))
}

pub(crate) fn json_to_json5(value: &Value) -> Result<String, ConvertError> {
    json5::to_string(value).map_err(|error| ConvertError::Json5(error.to_string()))
}

/// Removes `//` and `/* */` comments outside strings, keeping line breaks so
/// parse errors still point at the right line. Trailing commas are left alone,
/// matching the website's `stripJsonComments` call.
fn strip_json_comments(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            index += 1;
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            index += 2;
            while index < chars.len() && chars[index] != '\n' && chars[index] != '\r' {
                out.push(' ');
                index += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'*') {
            out.push(' ');
            out.push(' ');
            index += 2;
            while index < chars.len() {
                if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                    out.push(' ');
                    out.push(' ');
                    index += 2;
                    break;
                }
                out.push(if chars[index] == '\n' || chars[index] == '\r' {
                    chars[index]
                } else {
                    ' '
                });
                index += 1;
            }
            continue;
        }
        out.push(ch);
        index += 1;
    }
    out
}

pub(crate) fn parse_jsonc(text: &str) -> Result<Value, ConvertError> {
    Ok(serde_json::from_str(&strip_json_comments(text))?)
}

pub(crate) fn json_to_jsonc(value: &Value) -> Result<String, ConvertError> {
    Ok(serde_json::to_string_pretty(value)?)
}

pub(crate) fn parse_jsonl(text: &str) -> Result<Value, ConvertError> {
    let mut items = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(line)
            .map_err(|error| ConvertError::Jsonl(format!("line {}: {error}", index + 1)))?;
        items.push(value);
    }
    Ok(Value::Array(items))
}

pub(crate) fn json_to_jsonl(value: &Value) -> Result<String, ConvertError> {
    match value {
        Value::Array(items) => {
            let lines: Result<Vec<String>, _> = items.iter().map(serde_json::to_string).collect();
            Ok(format!("{}\n", lines?.join("\n")))
        }
        other => Ok(serde_json::to_string(other)?),
    }
}

fn ini_quoted(value: &str) -> bool {
    value.len() > 1
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
}

/// The npm `ini` package's `unsafe` value decoder: trims, unquotes, and stops
/// at an unescaped `;` or `#`.
fn ini_unsafe(value: &str) -> String {
    let mut value = value.trim().to_owned();
    if ini_quoted(&value) {
        if value.starts_with('\'') {
            value = value[1..value.len() - 1].to_owned();
        }
        if let Ok(parsed) = serde_json::from_str::<String>(&value) {
            return parsed;
        }
        return value;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            if ch != ';' && ch != '#' {
                out.push('\\');
            }
            out.push(ch);
            escaped = false;
        } else if ch == ';' || ch == '#' {
            break;
        } else if ch == '\\' {
            escaped = true;
        } else {
            out.push(ch);
        }
    }
    if escaped {
        out.push('\\');
    }
    out.trim().to_owned()
}

fn ini_split_unescaped(value: &str, separator: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut escaped = false;
    for ch in value.chars() {
        if escaped {
            current.push('\\');
            current.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == separator {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if escaped {
        current.push('\\');
    }
    parts.push(current);
    parts
}

fn ini_insert(target: &mut Map<String, Value>, key: &str, value: Value, is_array: bool) {
    if is_array {
        match target.get_mut(key) {
            Some(Value::Array(items)) => items.push(value),
            Some(existing) => {
                let previous = std::mem::replace(existing, Value::Null);
                *existing = Value::Array(vec![previous, value]);
            }
            None => {
                target.insert(key.to_owned(), Value::Array(vec![value]));
            }
        }
    } else {
        match target.get_mut(key) {
            Some(Value::Array(items)) => items.push(value),
            _ => {
                target.insert(key.to_owned(), value);
            }
        }
    }
}

pub(crate) fn parse_ini(text: &str) -> Result<Value, ConvertError> {
    let mut root = Map::new();
    let mut current: Option<String> = None;
    for line in text.split(['\n', '\r']) {
        if line.trim().is_empty() || line.trim_start().starts_with([';', '#']) {
            continue;
        }
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('[') {
            if let Some(name) = rest.strip_suffix(']') {
                let name = ini_unsafe(name);
                if name == "__proto__" {
                    current = None;
                    continue;
                }
                let entry = root
                    .entry(name.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !entry.is_object() {
                    *entry = Value::Object(Map::new());
                }
                current = Some(name);
                continue;
            }
        }
        let Some((key_part, value_part)) = line.split_once('=') else {
            let key = ini_unsafe(line);
            if key == "__proto__" {
                continue;
            }
            let target = match current.as_deref() {
                Some(name) => root
                    .get_mut(name)
                    .and_then(Value::as_object_mut)
                    .expect("section object"),
                None => &mut root,
            };
            ini_insert(target, &key, Value::Bool(true), false);
            continue;
        };
        let key_raw = ini_unsafe(key_part);
        let is_array = key_raw.len() > 2 && key_raw.ends_with("[]");
        let key = if is_array {
            key_raw[..key_raw.len() - 2].to_owned()
        } else {
            key_raw
        };
        if key == "__proto__" {
            continue;
        }
        let raw_value = ini_unsafe(value_part);
        let value = match raw_value.as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            "null" => Value::Null,
            _ => Value::String(raw_value),
        };
        let target = match current.as_deref() {
            Some(name) => root
                .get_mut(name)
                .and_then(Value::as_object_mut)
                .expect("section object"),
            None => &mut root,
        };
        ini_insert(target, &key, value, is_array);
    }
    let keys: Vec<String> = root.keys().cloned().collect();
    for key in keys {
        if !root.get(&key).is_some_and(Value::is_object) {
            continue;
        }
        let mut segments = ini_split_unescaped(&key, '.');
        if segments.len() <= 1 {
            continue;
        }
        let Some(section) = root.remove(&key) else {
            continue;
        };
        let last = segments.pop().expect("at least one segment");
        let last = last.replace("\\.", ".");
        let mut target = &mut root;
        for segment in segments {
            if segment == "__proto__" {
                continue;
            }
            let entry = target
                .entry(segment)
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            target = entry.as_object_mut().expect("object");
        }
        target.insert(last, section);
    }
    Ok(Value::Object(root))
}

fn ini_safe(value: &str) -> String {
    if value.contains(['=', '\r', '\n'])
        || value.starts_with('[')
        || ini_quoted(value)
        || value != value.trim()
    {
        return serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    }
    value.replace(';', "\\;").replace('#', "\\#")
}

fn ini_safe_value(value: &Value) -> String {
    match value {
        Value::String(text) => ini_safe(text),
        other => serde_json::to_string(other).unwrap_or_else(|_| "null".to_owned()),
    }
}

fn ini_stringify_object(object: &Map<String, Value>, section: Option<&str>) -> String {
    let mut out = String::new();
    let mut sections: Vec<(&String, &Map<String, Value>)> = Vec::new();
    for (key, value) in object {
        match value {
            Value::Array(items) => {
                let key = ini_safe(&format!("{key}[]"));
                for item in items {
                    out.push_str(&key);
                    out.push_str(" = ");
                    out.push_str(&ini_safe_value(item));
                    out.push('\n');
                }
            }
            Value::Object(child) => sections.push((key, child)),
            other => {
                out.push_str(&ini_safe(key));
                out.push_str(" = ");
                out.push_str(&ini_safe_value(other));
                out.push('\n');
            }
        }
    }
    if let Some(section) = section {
        if !out.is_empty() {
            out = format!("[{}]\n{out}", ini_safe(section));
        }
    }
    for (key, child) in sections {
        let escaped = key.replace('.', "\\.");
        let child_section = match section {
            Some(parent) => format!("{parent}.{escaped}"),
            None => escaped,
        };
        let child_out = ini_stringify_object(child, Some(&child_section));
        if !out.is_empty() && !child_out.is_empty() {
            out.push('\n');
        }
        out.push_str(&child_out);
    }
    out
}

pub(crate) fn json_to_ini(value: &Value) -> Result<String, ConvertError> {
    let object = value.as_object().ok_or_else(|| {
        ConvertError::Ini("INI output requires an object at the top level".to_owned())
    })?;
    Ok(ini_stringify_object(object, None))
}

fn json_to_bson_value(value: &Value) -> Result<bson::Bson, ConvertError> {
    Ok(match value {
        Value::Null => bson::Bson::Null,
        Value::Bool(value) => bson::Bson::Boolean(*value),
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                match i32::try_from(integer) {
                    Ok(value) => bson::Bson::Int32(value),
                    Err(_) => bson::Bson::Int64(integer),
                }
            } else if let Some(integer) = number.as_u64() {
                match i64::try_from(integer) {
                    Ok(value) => bson::Bson::Int64(value),
                    Err(_) => bson::Bson::Double(integer as f64),
                }
            } else if let Some(value) = number.as_f64() {
                bson::Bson::Double(value)
            } else {
                return Err(ConvertError::Bson("unsupported number".to_owned()));
            }
        }
        Value::String(text) => bson::Bson::String(text.clone()),
        Value::Array(items) => bson::Bson::Array(
            items
                .iter()
                .map(json_to_bson_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        Value::Object(object) => bson::Bson::Document(json_object_to_bson(object)?),
    })
}

fn json_object_to_bson(object: &Map<String, Value>) -> Result<bson::Document, ConvertError> {
    let mut document = bson::Document::new();
    for (key, value) in object {
        document.insert(key.clone(), json_to_bson_value(value)?);
    }
    Ok(document)
}

pub(crate) fn json_to_bson(value: &Value) -> Result<Vec<u8>, ConvertError> {
    let document = match value {
        Value::Object(object) => json_object_to_bson(object)?,
        Value::Array(items) => {
            let mut document = bson::Document::new();
            document.insert(
                "$convertArrayRoot".to_owned(),
                bson::Bson::Array(
                    items
                        .iter()
                        .map(json_to_bson_value)
                        .collect::<Result<Vec<_>, _>>()?,
                ),
            );
            document
        }
        _ => {
            return Err(ConvertError::Bson(
                "BSON output requires an object or array at the top level".to_owned(),
            ))
        }
    };
    document
        .to_vec()
        .map_err(|error| ConvertError::Bson(error.to_string()))
}

fn bson_document_to_json(document: &bson::Document) -> Value {
    let mut object = Map::new();
    for (key, value) in document {
        object.insert(key.clone(), bson_value_to_json(value));
    }
    Value::Object(object)
}

fn bson_value_to_json(value: &bson::Bson) -> Value {
    match value {
        bson::Bson::Double(value) => serde_json::Number::from_f64(*value)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        bson::Bson::String(text) => Value::String(text.clone()),
        bson::Bson::Array(items) => Value::Array(items.iter().map(bson_value_to_json).collect()),
        bson::Bson::Document(document) => bson_document_to_json(document),
        bson::Bson::Boolean(value) => Value::Bool(*value),
        bson::Bson::Null | bson::Bson::Undefined => Value::Null,
        bson::Bson::RegularExpression(regex) => {
            let mut object = Map::new();
            object.insert(
                "pattern".to_owned(),
                Value::String(regex.pattern.as_str().to_owned()),
            );
            object.insert(
                "options".to_owned(),
                Value::String(regex.options.as_str().to_owned()),
            );
            Value::Object(object)
        }
        bson::Bson::JavaScriptCode(code) => {
            let mut object = Map::new();
            object.insert("code".to_owned(), Value::String(code.clone()));
            Value::Object(object)
        }
        bson::Bson::JavaScriptCodeWithScope(code) => {
            let mut object = Map::new();
            object.insert("code".to_owned(), Value::String(code.code.clone()));
            object.insert("scope".to_owned(), bson_document_to_json(&code.scope));
            Value::Object(object)
        }
        bson::Bson::Int32(value) => Value::Number((*value).into()),
        bson::Bson::Int64(value) => Value::Number((*value).into()),
        bson::Bson::Timestamp(timestamp) => {
            let mut object = Map::new();
            let bits = (u64::from(timestamp.time) << 32) | u64::from(timestamp.increment);
            object.insert(
                "$timestamp".to_owned(),
                Value::String((bits as i64).to_string()),
            );
            Value::Object(object)
        }
        bson::Bson::Binary(binary) => Value::String(crate::shared::base64_encode(&binary.bytes)),
        bson::Bson::ObjectId(id) => Value::String(id.to_hex()),
        bson::Bson::DateTime(datetime) => Value::String(
            datetime
                .try_to_rfc3339_string()
                .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_owned()),
        ),
        bson::Bson::Symbol(symbol) => Value::String(symbol.clone()),
        bson::Bson::Decimal128(decimal) => {
            let mut object = Map::new();
            object.insert(
                "$numberDecimal".to_owned(),
                Value::String(decimal.to_string()),
            );
            Value::Object(object)
        }
        bson::Bson::MaxKey | bson::Bson::MinKey | bson::Bson::DbPointer(_) => {
            Value::Object(Map::new())
        }
    }
}

pub(crate) fn bson_to_json(input: &[u8]) -> Result<Value, ConvertError> {
    let document = bson::Document::from_reader(input)
        .map_err(|error| ConvertError::Bson(error.to_string()))?;
    let value = bson_document_to_json(&document);
    if let Value::Object(object) = &value {
        if object.len() == 1 {
            if let Some(Value::Array(items)) = object.get("$convertArrayRoot") {
                return Ok(Value::Array(items.clone()));
            }
        }
    }
    Ok(value)
}

pub(crate) fn parse_toon(text: &str) -> Result<Value, ConvertError> {
    toon_format::decode_default::<Value>(text)
        .map_err(|error| ConvertError::Toon(error.to_string()))
}

pub(crate) fn json_to_toon(value: &Value) -> Result<String, ConvertError> {
    toon_format::encode_default(value).map_err(|error| ConvertError::Toon(error.to_string()))
}

fn pbf_read_varint(bytes: &[u8], position: &mut usize) -> Result<u64, ConvertError> {
    let mut result = 0_u64;
    let mut shift = 0_u32;
    for index in 0..10 {
        let byte = *bytes
            .get(*position)
            .ok_or_else(|| ConvertError::Pbf("unexpected end of input".to_owned()))?;
        *position += 1;
        if index == 9 && byte > 1 {
            return Err(ConvertError::Pbf(
                "varint is longer than 64 bits".to_owned(),
            ));
        }
        result |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(ConvertError::Pbf(
        "varint is longer than 64 bits".to_owned(),
    ))
}

fn pbf_number(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

pub(crate) fn pbf_to_json(input: &[u8]) -> Result<Value, ConvertError> {
    let mut data = Map::new();
    let mut position = 0_usize;
    while position < input.len() {
        let tag = pbf_read_varint(input, &mut position)?;
        let field = tag >> 3;
        let wire = (tag & 7) as u8;
        if field == 0 {
            break;
        }
        let value = match wire {
            0 => Value::String(pbf_read_varint(input, &mut position)?.to_string()),
            1 => {
                let end = position
                    .checked_add(8)
                    .filter(|end| *end <= input.len())
                    .ok_or_else(|| ConvertError::Pbf("truncated 64-bit field".to_owned()))?;
                let bytes: [u8; 8] = input[position..end].try_into().expect("eight bytes");
                position = end;
                pbf_number(f64::from_le_bytes(bytes))
            }
            2 => {
                let length = pbf_read_varint(input, &mut position)?;
                let length = usize::try_from(length)
                    .map_err(|_| ConvertError::Pbf("field length is too large".to_owned()))?;
                let end = position
                    .checked_add(length)
                    .filter(|end| *end <= input.len())
                    .ok_or_else(|| {
                        ConvertError::Pbf("truncated length-delimited field".to_owned())
                    })?;
                let bytes = &input[position..end];
                position = end;
                Value::String(crate::shared::base64_encode(bytes))
            }
            5 => {
                let end = position
                    .checked_add(4)
                    .filter(|end| *end <= input.len())
                    .ok_or_else(|| ConvertError::Pbf("truncated 32-bit field".to_owned()))?;
                let bytes: [u8; 4] = input[position..end].try_into().expect("four bytes");
                position = end;
                pbf_number(f64::from(f32::from_le_bytes(bytes)))
            }
            other => {
                return Err(ConvertError::Pbf(format!(
                    "unsupported wire type {other} on field {field}"
                )))
            }
        };
        let key = field.to_string();
        match data.get_mut(&key) {
            Some(Value::Array(items)) => items.push(value),
            Some(existing) => {
                let previous = std::mem::replace(existing, Value::Null);
                *existing = Value::Array(vec![previous, value]);
            }
            None => {
                data.insert(key, value);
            }
        }
    }
    if position < input.len() {
        return Err(ConvertError::Pbf(
            "failed to read the protobuf file".to_owned(),
        ));
    }
    Ok(Value::Object(data))
}

fn pbf_parse_field(key: &str) -> Option<u64> {
    let trimmed = key.trim_start();
    let (negative, rest) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    let (radix, digits) =
        if let Some(rest) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            (16_u64, rest)
        } else {
            (10_u64, rest)
        };
    let mut value = 0_u64;
    let mut count = 0_usize;
    for ch in digits.chars() {
        let Some(digit) = ch.to_digit(radix as u32) else {
            break;
        };
        value = value.saturating_mul(radix).saturating_add(u64::from(digit));
        count += 1;
    }
    if count == 0 {
        return None;
    }
    if negative {
        return Some(0);
    }
    Some(value)
}

fn pbf_write_varint(mut value: u64, out: &mut Vec<u8>) {
    while value >= 0x80 {
        out.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn pbf_write_tag(field: u32, wire: u8, out: &mut Vec<u8>) {
    pbf_write_varint((u64::from(field) << 3) | u64::from(wire), out);
}

fn pbf_write_varint_field(field: u32, value: u64, out: &mut Vec<u8>) {
    pbf_write_tag(field, 0, out);
    pbf_write_varint(value, out);
}

fn pbf_write_bytes_field(field: u32, bytes: &[u8], out: &mut Vec<u8>) {
    pbf_write_tag(field, 2, out);
    pbf_write_varint(bytes.len() as u64, out);
    out.extend_from_slice(bytes);
}

fn pbf_parse_bigint(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0);
    }
    let (negative, rest) = if let Some(rest) = trimmed.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = trimmed.strip_prefix('+') {
        (false, rest)
    } else {
        (false, trimmed)
    };
    let (radix, digits) =
        if let Some(rest) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            (16_u64, rest)
        } else if let Some(rest) = rest.strip_prefix("0o").or_else(|| rest.strip_prefix("0O")) {
            (8_u64, rest)
        } else if let Some(rest) = rest.strip_prefix("0b").or_else(|| rest.strip_prefix("0B")) {
            (2_u64, rest)
        } else {
            (10_u64, rest)
        };
    if digits.is_empty() {
        return None;
    }
    let mut value = 0_u64;
    for ch in digits.chars() {
        let digit = ch.to_digit(radix as u32)?;
        value = value.wrapping_mul(radix).wrapping_add(u64::from(digit));
    }
    if negative {
        value = value.wrapping_neg();
    }
    Some(value)
}

fn pbf_base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Strict standard base64, matching `Uint8Array.fromBase64(value, {
/// lastChunkHandling: "strict" })` in the website's PBF handler.
fn pbf_base64_decode(input: &str) -> Option<Vec<u8>> {
    let filtered: Vec<u8> = input
        .bytes()
        .filter(|byte| !matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c))
        .collect();
    if filtered.is_empty() {
        return Some(Vec::new());
    }
    if !filtered.len().is_multiple_of(4) {
        return None;
    }
    let chunks = filtered.len() / 4;
    let mut out = Vec::with_capacity(chunks * 3);
    for (index, chunk) in filtered.chunks(4).enumerate() {
        let last = index + 1 == chunks;
        let mut values = [0_u8; 4];
        let mut padding = 0_usize;
        for (position, &byte) in chunk.iter().enumerate() {
            if byte == b'=' {
                if !last || position < 2 {
                    return None;
                }
                padding += 1;
                values[position] = 0;
            } else {
                if padding > 0 {
                    return None;
                }
                values[position] = pbf_base64_value(byte)?;
            }
        }
        if padding > 2 {
            return None;
        }
        out.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            out.push((values[1] << 4) | (values[2] >> 2));
        }
        if padding < 1 {
            out.push((values[2] << 6) | values[3]);
        }
    }
    Some(out)
}

fn pbf_write_value(field: u32, value: &Value, out: &mut Vec<u8>) -> Result<(), ConvertError> {
    match value {
        Value::Null => {
            pbf_write_varint_field(field, 0, out);
            Ok(())
        }
        Value::Array(items) => {
            for item in items {
                pbf_write_value(field, item, out)?;
            }
            Ok(())
        }
        Value::Object(_) => {
            let mut nested = Vec::new();
            pbf_write_object(value, &mut nested)?;
            pbf_write_bytes_field(field, &nested, out);
            Ok(())
        }
        Value::String(text) => {
            if text.is_empty() {
                pbf_write_bytes_field(field, text.as_bytes(), out);
                return Ok(());
            }
            if let Some(value) = pbf_parse_bigint(text) {
                pbf_write_varint_field(field, value, out);
                return Ok(());
            }
            if let Some(bytes) = pbf_base64_decode(text) {
                pbf_write_bytes_field(field, &bytes, out);
                return Ok(());
            }
            pbf_write_bytes_field(field, text.as_bytes(), out);
            Ok(())
        }
        Value::Number(number) => {
            let value = number
                .as_f64()
                .ok_or_else(|| ConvertError::Pbf("unsupported number".to_owned()))?;
            pbf_write_tag(field, 1, out);
            out.extend_from_slice(&value.to_le_bytes());
            Ok(())
        }
        Value::Bool(value) => {
            pbf_write_varint_field(field, u64::from(*value), out);
            Ok(())
        }
    }
}

fn pbf_write_object(value: &Value, out: &mut Vec<u8>) -> Result<(), ConvertError> {
    let entries: Vec<(String, &Value)> = match value {
        Value::Object(object) => object
            .iter()
            .map(|(key, value)| (key.clone(), value))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        _ => {
            return Err(ConvertError::Pbf(
                "protobuf output requires an object at the top level".to_owned(),
            ))
        }
    };
    let mut used = HashSet::new();
    let mut normalized: Vec<(u32, &Value)> = Vec::new();
    let mut deferred: Vec<&Value> = Vec::new();
    for (key, value) in entries {
        match pbf_parse_field(&key) {
            Some(field) if field > 0 && field <= 0x1fff_ffff && !used.contains(&(field as u32)) => {
                used.insert(field as u32);
                normalized.push((field as u32, value));
            }
            Some(field) if field > 0x1fff_ffff => {
                return Err(ConvertError::Pbf(format!(
                    "field number {field} is out of range"
                )))
            }
            _ => deferred.push(value),
        }
    }
    let mut next_field = 1_u32;
    for value in deferred {
        while used.contains(&next_field) {
            next_field += 1;
        }
        used.insert(next_field);
        normalized.push((next_field, value));
        next_field += 1;
    }
    for (field, value) in normalized {
        pbf_write_value(field, value, out)?;
    }
    Ok(())
}

pub(crate) fn json_to_pbf(value: &Value) -> Result<Vec<u8>, ConvertError> {
    let mut out = Vec::new();
    pbf_write_object(value, &mut out)?;
    Ok(out)
}

pub(crate) fn lang_to_json(text: &str) -> Result<Value, ConvertError> {
    let mut object = Map::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(index) = line.find('=') else {
            continue;
        };
        let key = line[..index].trim();
        let value = line[index + 1..].trim();
        object.insert(key.to_owned(), Value::String(value.to_owned()));
    }
    Ok(Value::Object(object))
}

pub(crate) fn json_to_lang(value: &Value) -> Result<String, ConvertError> {
    let object = value
        .as_object()
        .ok_or_else(|| ConvertError::Lang("JSON must be a flat object".to_owned()))?;
    let mut lines = Vec::with_capacity(object.len());
    for (key, value) in object {
        let rendered = match value {
            Value::String(text) => text.clone(),
            other => serde_json::to_string(other)?,
        };
        lines.push(format!("{key}={rendered}"));
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {

    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    #[test]
    fn converts_csv_to_json_and_back() {
        let csv = b"name,age\nAda,36\nLin,28\n";
        let json = convert_bytes("people.csv", csv, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value[0]["name"], "Ada");
        assert_eq!(value[1]["age"], "28");

        let round_trip = convert_bytes("people.json", &json[0].bytes, OutputFormat::Csv).unwrap();
        let mut reader = csv::Reader::from_reader(round_trip[0].bytes.as_slice());
        let headers = reader.headers().unwrap().clone();
        let name_column = headers.iter().position(|header| header == "name").unwrap();
        let age_column = headers.iter().position(|header| header == "age").unwrap();
        let first = reader.records().next().unwrap().unwrap();
        assert_eq!(&first[name_column], "Ada");
        assert_eq!(&first[age_column], "36");
    }
    #[test]
    fn converts_xml_to_json_csv_and_back() {
        let xml = br#"<rows><row id="1"><name>Ada</name><age>36</age></row><row id="2"><name>Lin</name><age>28</age></row></rows>"#;
        let json = convert_bytes("people.xml", xml, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value[0]["_tag"], "rows");
        assert_eq!(value[0]["_children"][0]["_tag"], "row");
        assert_eq!(value[0]["_children"][0]["id"], "1");
        assert_eq!(
            value[0]["_children"][0]["_children"][0]["_children"][0],
            "Ada"
        );

        let csv = convert_bytes("people.xml", xml, OutputFormat::Csv).unwrap();
        let text = String::from_utf8(csv[0].bytes.clone()).unwrap();
        assert!(text.contains("age,name"), "{text}");
        assert!(text.contains("36,Ada"), "{text}");
        assert!(text.contains("28,Lin"), "{text}");

        let back = convert_bytes("people.json", &json[0].bytes, OutputFormat::Xml).unwrap();
        let xml_text = String::from_utf8(back[0].bytes.clone()).unwrap();
        assert!(xml_text.contains("<Array>"), "{xml_text}");
        assert!(xml_text.contains("<row>"), "{xml_text}");
        assert!(xml_text.contains("<name>Ada</name>"), "{xml_text}");
    }

    #[test]
    fn converts_tsv_to_csv_and_json() {
        let tsv = b"name\tage\nAda\t36\nLin\t28\n";
        let csv = convert_bytes("people.tsv", tsv, OutputFormat::Csv).unwrap();
        assert_eq!(
            String::from_utf8(csv[0].bytes.clone()).unwrap(),
            "age,name\n36,Ada\n28,Lin\n"
        );
        let json = convert_bytes("people.tsv", tsv, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value[1]["age"], "28");
    }

    #[test]
    fn converts_between_json_yaml_and_toml() {
        let json = br#"{"name":"Ada","age":36,"tags":["math","code"]}"#;

        let yaml = convert_bytes("person.json", json, OutputFormat::Yaml).unwrap();
        let back = convert_bytes("person.yaml", &yaml[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(value["name"], "Ada");
        assert_eq!(value["age"], 36);
        assert_eq!(value["tags"][1], "code");

        let toml = convert_bytes("person.json", json, OutputFormat::Toml).unwrap();
        let back = convert_bytes("person.toml", &toml[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(value["name"], "Ada");
        assert_eq!(value["age"], 36);
        assert_eq!(value["tags"][1], "code");
    }

    #[test]
    fn converts_json5_and_jsonc() {
        let json5 = br#"{
            // a comment
            name: 'Ada',
            age: 36,
            tags: ['math', 'code',],
            hex: 0x10,
        }"#;
        let json = convert_bytes("config.json5", json5, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value["name"], "Ada");
        assert_eq!(value["age"], 36);
        assert_eq!(value["tags"][1], "code");
        assert_eq!(value["hex"], 16);

        let written = convert_bytes("config.json", &json[0].bytes, OutputFormat::Json5).unwrap();
        let written_text = String::from_utf8(written[0].bytes.clone()).unwrap();
        assert!(written_text.contains("name:"), "{written_text}");
        let back = convert_bytes("config.json5", &written[0].bytes, OutputFormat::Json).unwrap();
        let back_value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(back_value, value);

        let jsonc = br#"{
            // line comment
            "name": "Ada", /* block comment */
            "url": "https://example.com//path"
        }"#;
        let json = convert_bytes("config.jsonc", jsonc, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value["name"], "Ada");
        assert_eq!(value["url"], "https://example.com//path");

        let written = convert_bytes("config.json", &json[0].bytes, OutputFormat::Jsonc).unwrap();
        let back = convert_bytes("config.jsonc", &written[0].bytes, OutputFormat::Json).unwrap();
        let back_value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(back_value, value);
    }

    #[test]
    fn converts_jsonl_and_ini() {
        let jsonl = b"{\"name\":\"Ada\"}\n\n{\"name\":\"Lin\"}\n";
        let json = convert_bytes("people.jsonl", jsonl, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 2);
        assert_eq!(value[1]["name"], "Lin");

        let written = convert_bytes("people.json", &json[0].bytes, OutputFormat::Jsonl).unwrap();
        assert_eq!(
            String::from_utf8(written[0].bytes.clone()).unwrap(),
            "{\"name\":\"Ada\"}\n{\"name\":\"Lin\"}\n"
        );
        let back = convert_bytes("people.jsonl", &written[0].bytes, OutputFormat::Json).unwrap();
        let back_value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(back_value, value);

        let ini = b"; comment\nname = Ada\nenabled = true\nempty =\nlist[] = one\nlist[] = two\n[server]\nhost = localhost\nport = 8080\n[server.tls]\nenabled = false\n";
        let json = convert_bytes("config.ini", ini, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value["name"], "Ada");
        assert_eq!(value["enabled"], true);
        assert_eq!(value["empty"], "");
        assert_eq!(value["list"][0], "one");
        assert_eq!(value["list"][1], "two");
        assert_eq!(value["server"]["host"], "localhost");
        assert_eq!(value["server"]["port"], "8080");
        assert_eq!(value["server"]["tls"]["enabled"], false);

        let written = convert_bytes("config.json", &json[0].bytes, OutputFormat::Ini).unwrap();
        let written_text = String::from_utf8(written[0].bytes.clone()).unwrap();
        assert!(written_text.contains("name = Ada"), "{written_text}");
        assert!(written_text.contains("[server]"), "{written_text}");
        assert!(written_text.contains("[server.tls]"), "{written_text}");
        let back = convert_bytes("config.ini", &written[0].bytes, OutputFormat::Json).unwrap();
        let back_value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(back_value, value);
    }

    #[test]
    fn converts_bson_and_toon() {
        let json = br#"{"hello":"world","count":3,"ok":true,"nothing":null,"items":[1,2]}"#;
        let bson = convert_bytes("data.json", json, OutputFormat::Bson).unwrap();
        assert_eq!(bson[0].name, std::path::PathBuf::from("data.bson"));
        let back = convert_bytes("data.bson", &bson[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        let original: serde_json::Value = serde_json::from_slice(json).unwrap();
        assert_eq!(value, original);

        let hello =
            convert_bytes("hello.json", br#"{"hello":"world"}"#, OutputFormat::Bson).unwrap();
        assert_eq!(
            hello[0].bytes,
            b"\x16\x00\x00\x00\x02hello\x00\x06\x00\x00\x00world\x00\x00"
        );

        let array =
            convert_bytes("list.json", br#"[{"id":1},{"id":2}]"#, OutputFormat::Bson).unwrap();
        let back = convert_bytes("list.bson", &array[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(value, serde_json::json!([{"id": 1}, {"id": 2}]));

        let toon = convert_bytes(
            "users.json",
            br#"{"users":[{"id":1,"name":"Alice"},{"id":2,"name":"Bob"}]}"#,
            OutputFormat::Toon,
        )
        .unwrap();
        let toon_text = String::from_utf8(toon[0].bytes.clone()).unwrap();
        assert_eq!(toon_text, "users[2]{id,name}:\n  1,Alice\n  2,Bob");
        let back = convert_bytes("users.toon", &toon[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"users":[{"id":1,"name":"Alice"},{"id":2,"name":"Bob"}]})
        );
    }

    #[test]
    fn converts_har_as_json_data() {
        let har = br#"{"log":{"version":"1.2","entries":[{"request":{"url":"https://example.com/a"},"response":{"content":{"text":"hello"}}}]}}"#;
        let json = convert_bytes("capture.har", har, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(
            value["log"]["entries"][0]["response"]["content"]["text"],
            "hello"
        );
        let text = convert_bytes("capture.har", har, OutputFormat::Text).unwrap();
        let text_value: serde_json::Value = serde_json::from_slice(&text[0].bytes).unwrap();
        assert_eq!(text_value, value);
    }

    #[test]
    fn converts_pbf_and_minecraft_lang() {
        let pbf = convert_bytes("message.json", br#"{"1":"150"}"#, OutputFormat::Pbf).unwrap();
        assert_eq!(pbf[0].bytes, vec![0x08, 0x96, 0x01]);
        let back = convert_bytes("message.pbf", &pbf[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(value, serde_json::json!({"1": "150"}));

        let pbf = convert_bytes("message.json", br#"{"1":"hello"}"#, OutputFormat::Pbf).unwrap();
        assert_eq!(pbf[0].bytes, b"\x0a\x05hello");
        let back = convert_bytes("message.pbf", &pbf[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(value, serde_json::json!({"1": "aGVsbG8="}));

        let pbf = convert_bytes(
            "message.json",
            br#"{"1":["1","2"],"name":"x"}"#,
            OutputFormat::Pbf,
        )
        .unwrap();
        let back = convert_bytes("message.pbf", &pbf[0].bytes, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(value["1"], serde_json::json!(["1", "2"]));
        assert_eq!(value["2"], "eA==");

        let lang = b"# comment\nitem.name=Iron Sword\nitem.count=3\n\nempty=\n";
        let json = convert_bytes("en_us.lang", lang, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value["item.name"], "Iron Sword");
        assert_eq!(value["item.count"], "3");
        assert_eq!(value["empty"], "");

        let written = convert_bytes("en_us.json", &json[0].bytes, OutputFormat::Lang).unwrap();
        let written_text = String::from_utf8(written[0].bytes.clone()).unwrap();
        assert!(
            written_text.contains("item.name=Iron Sword"),
            "{written_text}"
        );
        let back = convert_bytes("en_us.lang", &written[0].bytes, OutputFormat::Json).unwrap();
        let back_value: serde_json::Value = serde_json::from_slice(&back[0].bytes).unwrap();
        assert_eq!(back_value, value);
    }
}

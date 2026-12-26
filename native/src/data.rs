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
        "json" => Ok(serde_json::from_str(text)?),
        "yaml" | "yml" => Ok(serde_yaml_ng::from_str(text)?),
        "toml" => {
            let value: toml::Value = toml::from_str(text)?;
            Ok(toml_to_json(value))
        }
        "csv" => csv_to_json(text),
        "tsv" => csv_to_json_with_delimiter(text, b'\t'),
        "xml" => xml_to_json(text),
        _ => Ok(serde_json::Value::String(text.to_owned())),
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
}

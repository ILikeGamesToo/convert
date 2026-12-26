// SPDX-License-Identifier: GPL-2.0-or-later

//! Minimal XLSX workbook writer.
//!
//! The website has no native XLSX writer; this module fills the tabular
//! targets the demand data asks for (CSV, TSV, JSON, XML, text, HTML/Markdown
//! tables and office tables) with a small Office Open XML package built from
//! `zip` and inline strings. Nothing here needs an office suite.

use crate::convert::ConvertedFile;
use crate::data::{parse_data_to_json, xml_to_json, xml_to_rows};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::office::{self, OfficeKind};
use crate::shared::{
    is_data_extension, is_html_extension, is_markdown_extension, output_name, unsupported,
};
use crate::text::decode_text;
use calamine::Data;
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::io::{Cursor, Write};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cell {
    Text(String),
    Number(f64),
    Bool(bool),
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<Cell>>,
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            character if (character as u32) < 0x20 && !matches!(character, '\t' | '\n' | '\r') => {}
            character => out.push(character),
        }
    }
    out
}

fn column_name(mut index: usize) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, (b'A' + (index % 26) as u8) as char);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name
}

fn sheet_name(name: &str, used: &mut Vec<String>) -> String {
    let mut cleaned: String = name
        .chars()
        .map(|character| {
            if matches!(character, '[' | ']' | ':' | '*' | '?' | '/' | '\\') {
                '_'
            } else {
                character
            }
        })
        .collect();
    cleaned = cleaned.trim().trim_matches('\'').to_owned();
    if cleaned.is_empty() {
        cleaned = "Sheet".to_owned();
    }
    cleaned = cleaned.chars().take(31).collect();
    let base = cleaned.clone();
    let mut index = 2;
    while used
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&cleaned))
    {
        let suffix = format!("_{index}");
        let keep = 31usize.saturating_sub(suffix.len());
        cleaned = format!("{}{}", base.chars().take(keep).collect::<String>(), suffix);
        index += 1;
    }
    used.push(cleaned.clone());
    cleaned
}

fn sheet_xml(rows: &[Vec<Cell>]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    for (row_index, row) in rows.iter().enumerate() {
        let row_number = row_index + 1;
        xml.push_str(&format!("<row r=\"{row_number}\">"));
        for (column_index, cell) in row.iter().enumerate() {
            let reference = format!("{}{row_number}", column_name(column_index));
            match cell {
                Cell::Empty => {}
                Cell::Text(text) => {
                    xml.push_str(&format!(
                        "<c r=\"{reference}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                        escape_xml(text)
                    ));
                }
                Cell::Number(value) => {
                    if value.is_finite() {
                        xml.push_str(&format!("<c r=\"{reference}\"><v>{value}</v></c>"));
                    } else {
                        xml.push_str(&format!(
                            "<c r=\"{reference}\" t=\"inlineStr\"><is><t></t></is></c>"
                        ));
                    }
                }
                Cell::Bool(value) => {
                    xml.push_str(&format!(
                        "<c r=\"{reference}\" t=\"b\"><v>{}</v></c>",
                        if *value { 1 } else { 0 }
                    ));
                }
            }
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

fn content_types(sheet_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    );
    for index in 1..=sheet_count {
        xml.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{index}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
    }
    xml.push_str("</Types>");
    xml
}

fn root_relationships() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
     <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
     <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/>\
     </Relationships>"
}

fn workbook_xml(names: &[String]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    for (index, name) in names.iter().enumerate() {
        xml.push_str(&format!(
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
            escape_xml(name),
            index + 1,
            index + 1
        ));
    }
    xml.push_str("</sheets></workbook>");
    xml
}

fn workbook_relationships(sheet_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for index in 1..=sheet_count {
        xml.push_str(&format!(
            "<Relationship Id=\"rId{index}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{index}.xml\"/>"
        ));
    }
    xml.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
        sheet_count + 1
    ));
    xml.push_str("</Relationships>");
    xml
}

fn styles_xml() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
     <styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
     <fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
     <fills count=\"1\"><fill><patternFill patternType=\"none\"/></fill></fills>\
     <borders count=\"1\"><border/></borders>\
     <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
     <cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs>\
     </styleSheet>"
}

pub(crate) fn write_workbook(sheets: &[Sheet]) -> Result<Vec<u8>, ConvertError> {
    let sheets = if sheets.is_empty() {
        vec![Sheet {
            name: "Sheet1".to_owned(),
            rows: Vec::new(),
        }]
    } else {
        sheets.to_vec()
    };
    let mut used = Vec::new();
    let names: Vec<String> = sheets
        .iter()
        .map(|sheet| sheet_name(&sheet.name, &mut used))
        .collect();
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("[Content_Types].xml", options)?;
    archive.write_all(content_types(sheets.len()).as_bytes())?;
    archive.start_file("_rels/.rels", options)?;
    archive.write_all(root_relationships().as_bytes())?;
    archive.start_file("xl/workbook.xml", options)?;
    archive.write_all(workbook_xml(&names).as_bytes())?;
    archive.start_file("xl/_rels/workbook.xml.rels", options)?;
    archive.write_all(workbook_relationships(sheets.len()).as_bytes())?;
    archive.start_file("xl/styles.xml", options)?;
    archive.write_all(styles_xml().as_bytes())?;
    for (index, sheet) in sheets.iter().enumerate() {
        archive.start_file(format!("xl/worksheets/sheet{}.xml", index + 1), options)?;
        archive.write_all(sheet_xml(&sheet.rows).as_bytes())?;
    }
    Ok(archive.finish()?.into_inner())
}

fn cell_from_string(value: String) -> Cell {
    if value.is_empty() {
        Cell::Empty
    } else {
        Cell::Text(value)
    }
}

fn cell_from_json(value: &serde_json::Value) -> Cell {
    match value {
        serde_json::Value::Null => Cell::Empty,
        serde_json::Value::Bool(value) => Cell::Bool(*value),
        serde_json::Value::Number(value) => value
            .as_f64()
            .map(Cell::Number)
            .unwrap_or_else(|| Cell::Text(value.to_string())),
        serde_json::Value::String(value) => cell_from_string(value.clone()),
        other => Cell::Text(other.to_string()),
    }
}

fn rows_from_json(value: &serde_json::Value) -> Vec<Vec<Cell>> {
    match value {
        serde_json::Value::Array(items) => {
            if items.iter().all(|item| item.is_object()) && !items.is_empty() {
                let mut headers: Vec<String> = Vec::new();
                for item in items {
                    if let Some(object) = item.as_object() {
                        for key in object.keys() {
                            if !headers.contains(key) {
                                headers.push(key.clone());
                            }
                        }
                    }
                }
                let mut rows = Vec::with_capacity(items.len() + 1);
                rows.push(headers.iter().cloned().map(Cell::Text).collect());
                for item in items {
                    let object = item.as_object().expect("checked above");
                    rows.push(
                        headers
                            .iter()
                            .map(|header| {
                                object
                                    .get(header)
                                    .map(cell_from_json)
                                    .unwrap_or(Cell::Empty)
                            })
                            .collect(),
                    );
                }
                rows
            } else if items.iter().all(|item| item.is_array()) {
                items
                    .iter()
                    .map(|item| {
                        item.as_array()
                            .expect("checked above")
                            .iter()
                            .map(cell_from_json)
                            .collect()
                    })
                    .collect()
            } else {
                items
                    .iter()
                    .map(|item| vec![cell_from_json(item)])
                    .collect()
            }
        }
        serde_json::Value::Object(object) => {
            let mut rows = vec![vec![
                Cell::Text("key".to_owned()),
                Cell::Text("value".to_owned()),
            ]];
            for (key, value) in object {
                rows.push(vec![Cell::Text(key.clone()), cell_from_json(value)]);
            }
            rows
        }
        other => vec![vec![cell_from_json(other)]],
    }
}

fn rows_from_csv(text: &str, delimiter: u8) -> Result<Vec<Vec<Cell>>, ConvertError> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record?;
        rows.push(
            record
                .iter()
                .map(|value| cell_from_string(value.to_owned()))
                .collect(),
        );
    }
    Ok(rows)
}

fn rows_from_text(text: &str) -> Vec<Vec<Cell>> {
    let mut rows = vec![vec![Cell::Text("text".to_owned())]];
    for line in text.lines() {
        rows.push(vec![cell_from_string(line.to_owned())]);
    }
    rows
}

fn node_text(node: &Handle) -> String {
    match &node.data {
        NodeData::Text { contents } => contents.borrow().to_string(),
        _ => node
            .children
            .borrow()
            .iter()
            .map(node_text)
            .collect::<Vec<_>>()
            .join(""),
    }
}

fn collect_tables(node: &Handle, tables: &mut Vec<Vec<Vec<Cell>>>) {
    if let NodeData::Element { name, .. } = &node.data {
        if name.local.to_string().eq_ignore_ascii_case("table") {
            let mut rows = Vec::new();
            collect_rows(node, &mut rows);
            if !rows.is_empty() {
                tables.push(rows);
            }
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_tables(child, tables);
    }
}

fn collect_rows(node: &Handle, rows: &mut Vec<Vec<Cell>>) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if local == "tr" {
            let mut row = Vec::new();
            collect_cells(node, &mut row);
            if !row.is_empty() {
                rows.push(row);
            }
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_rows(child, rows);
    }
}

fn collect_cells(node: &Handle, row: &mut Vec<Cell>) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if matches!(local.as_str(), "td" | "th") {
            let text = node_text(node)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            row.push(cell_from_string(text));
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_cells(child, row);
    }
}

fn tables_from_html(html: &str) -> Vec<Vec<Vec<Cell>>> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut tables = Vec::new();
    collect_tables(&dom.document, &mut tables);
    tables
}

fn markdown_to_html(markdown: &str) -> String {
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_TASKLISTS;
    let parser = pulldown_cmark::Parser::new_ext(markdown, options);
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, parser);
    html
}

fn sheets_from_tables(tables: Vec<Vec<Vec<Cell>>>) -> Vec<Sheet> {
    if tables.is_empty() {
        return Vec::new();
    }
    tables
        .into_iter()
        .enumerate()
        .map(|(index, rows)| Sheet {
            name: format!("Table{}", index + 1),
            rows,
        })
        .collect()
}

fn cell_from_data(data: &Data) -> Cell {
    match data {
        Data::Empty => Cell::Empty,
        Data::Int(value) => Cell::Number(*value as f64),
        Data::Float(value) => Cell::Number(*value),
        Data::Bool(value) => Cell::Bool(*value),
        other => cell_from_string(office::cell_text(other)),
    }
}

fn sheets_from_office(kind: OfficeKind, input: &[u8]) -> Result<Vec<Sheet>, ConvertError> {
    match kind {
        OfficeKind::Xlsx | OfficeKind::Xls | OfficeKind::Ods => {
            let workbook = office::read_workbook(kind, input)?;
            Ok(workbook
                .into_iter()
                .map(|sheet| Sheet {
                    name: sheet.name,
                    rows: sheet
                        .rows
                        .iter()
                        .map(|row| row.iter().map(cell_from_data).collect())
                        .collect(),
                })
                .collect())
        }
        OfficeKind::Docx | OfficeKind::Odt => {
            let tables = office::document_tables(kind, input)?;
            Ok(sheets_from_tables(
                tables
                    .into_iter()
                    .map(|table| {
                        table
                            .into_iter()
                            .map(|row| row.into_iter().map(cell_from_string).collect())
                            .collect()
                    })
                    .collect(),
            ))
        }
        OfficeKind::Pptx => {
            let tables = office::presentation_tables(input)?;
            Ok(sheets_from_tables(
                tables
                    .into_iter()
                    .map(|table| {
                        table
                            .into_iter()
                            .map(|row| row.into_iter().map(cell_from_string).collect())
                            .collect()
                    })
                    .collect(),
            ))
        }
    }
}

fn rows_for_data(extension: &str, input: &[u8]) -> Result<Vec<Vec<Cell>>, ConvertError> {
    let text = if extension == "txt" {
        decode_text(input)?
    } else {
        String::from_utf8(input.to_vec())?
    };
    Ok(match extension {
        "csv" => rows_from_csv(&text, b',')?,
        "tsv" => rows_from_csv(&text, b'\t')?,
        "txt" => rows_from_text(&text),
        "xml" => {
            let value = xml_to_json(&text)?;
            rows_from_json(&xml_to_rows(&value))
        }
        _ => {
            let value = parse_data_to_json(extension, &text)?;
            rows_from_json(&value)
        }
    })
}

/// A self-contained HTML table for a tabular input, used by the HTML and PDF
/// targets.
pub(crate) fn data_html(extension: &str, input: &[u8]) -> Result<String, ConvertError> {
    let rows = rows_for_data(extension, input)?;
    let mut html = String::from(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><style>table{border-collapse:collapse}td,th{border:1px solid #666;padding:3pt}</style></head><body><table>",
    );
    for row in rows {
        html.push_str("<tr>");
        for cell in row {
            match cell {
                Cell::Text(text) => {
                    html.push_str(&format!("<td>{}</td>", crate::html_pdf::escape_xml(&text)));
                }
                Cell::Number(value) => {
                    html.push_str(&format!("<td>{value}</td>"));
                }
                Cell::Bool(value) => {
                    html.push_str(&format!(
                        "<td>{}</td>",
                        if value { "true" } else { "false" }
                    ));
                }
                Cell::Empty => html.push_str("<td></td>"),
            }
        }
        html.push_str("</tr>");
    }
    html.push_str("</table></body></html>");
    Ok(html)
}

fn cell_string(cell: &Cell) -> String {
    match cell {
        Cell::Text(text) => text.clone(),
        Cell::Number(value) => {
            if value.fract() == 0.0 && value.abs() < 1e15 {
                format!("{}", *value as i64)
            } else {
                value.to_string()
            }
        }
        Cell::Bool(value) => value.to_string(),
        Cell::Empty => String::new(),
    }
}

fn cell_json(cell: &Cell) -> serde_json::Value {
    match cell {
        Cell::Text(text) => serde_json::Value::String(text.clone()),
        Cell::Number(value) => serde_json::Number::from_f64(*value)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Cell::Bool(value) => serde_json::Value::Bool(*value),
        Cell::Empty => serde_json::Value::Null,
    }
}

fn rows_to_json(rows: &[Vec<Cell>]) -> serde_json::Value {
    if rows.is_empty() {
        return serde_json::Value::Array(Vec::new());
    }
    let headers: Vec<String> = rows[0].iter().map(cell_string).collect();
    let unique_headers = !headers.is_empty()
        && headers.iter().all(|header| !header.is_empty())
        && headers
            .iter()
            .enumerate()
            .all(|(index, header)| !headers[..index].contains(header));
    if unique_headers && rows.len() > 1 {
        let mut items = Vec::with_capacity(rows.len() - 1);
        for row in &rows[1..] {
            let mut object = serde_json::Map::new();
            for (index, header) in headers.iter().enumerate() {
                object.insert(
                    header.clone(),
                    row.get(index)
                        .map(cell_json)
                        .unwrap_or(serde_json::Value::Null),
                );
            }
            items.push(serde_json::Value::Object(object));
        }
        return serde_json::Value::Array(items);
    }
    serde_json::Value::Array(
        rows.iter()
            .map(|row| serde_json::Value::Array(row.iter().map(cell_json).collect()))
            .collect(),
    )
}

/// Converts the first table of an HTML or Markdown document to JSON, CSV or
/// XML. A first row with non-empty unique cells becomes the object keys for
/// JSON; otherwise rows stay arrays. A document with no table falls back to
/// one text column, matching the XLSX writer's fallback.
pub(crate) fn html_to_data(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let html = if is_markdown_extension(extension) {
        markdown_to_html(&decode_text(input)?)
    } else {
        decode_text(input)?
    };
    let rows = tables_from_html(&html)
        .into_iter()
        .next()
        .unwrap_or_else(|| rows_from_text(&html));
    let bytes = match target {
        OutputFormat::Json => serde_json::to_vec_pretty(&rows_to_json(&rows))?,
        OutputFormat::Csv => {
            let mut writer = csv::Writer::from_writer(Vec::new());
            for row in &rows {
                writer.write_record(row.iter().map(cell_string))?;
            }
            writer.flush()?;
            writer.into_inner().map_err(|error| error.into_error())?
        }
        OutputFormat::Xml => crate::data::json_to_xml(&rows_to_json(&rows)).into_bytes(),
        _ => return Err(unsupported(extension, target)),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let sheets = if let Some(kind) = office::detect(input_name, input)? {
        sheets_from_office(kind, input)?
    } else if is_data_extension(extension) {
        vec![Sheet {
            name: "Sheet1".to_owned(),
            rows: rows_for_data(extension, input)?,
        }]
    } else if is_html_extension(extension) {
        let html = decode_text(input)?;
        let mut sheets = sheets_from_tables(tables_from_html(&html));
        if sheets.is_empty() {
            sheets.push(Sheet {
                name: "Sheet1".to_owned(),
                rows: rows_from_text(&html),
            });
        }
        sheets
    } else if is_markdown_extension(extension) {
        let markdown = decode_text(input)?;
        let html = markdown_to_html(&markdown);
        let mut sheets = sheets_from_tables(tables_from_html(&html));
        if sheets.is_empty() {
            sheets.push(Sheet {
                name: "Sheet1".to_owned(),
                rows: rows_from_text(&markdown),
            });
        }
        sheets
    } else {
        return Err(unsupported(extension, OutputFormat::Xlsx));
    };
    let bytes = write_workbook(&sheets)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Xlsx.extension()),
        bytes,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;

    fn read_workbook(bytes: &[u8]) -> Vec<(String, Vec<Vec<String>>)> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut workbook = String::new();
        std::io::Read::read_to_string(
            &mut archive.by_name("xl/workbook.xml").unwrap(),
            &mut workbook,
        )
        .unwrap();
        let names: Vec<String> = workbook
            .split("<sheet name=\"")
            .skip(1)
            .map(|part| part.split('"').next().unwrap().to_owned())
            .collect();
        let mut sheets = Vec::new();
        for (index, name) in names.into_iter().enumerate() {
            let mut sheet = String::new();
            std::io::Read::read_to_string(
                &mut archive
                    .by_name(&format!("xl/worksheets/sheet{}.xml", index + 1))
                    .unwrap(),
                &mut sheet,
            )
            .unwrap();
            let mut rows = Vec::new();
            for row in sheet.split("<row ").skip(1) {
                let mut cells = Vec::new();
                for cell in row.split("<c ").skip(1) {
                    if let Some(start) = cell.find("<t xml:space=\"preserve\">") {
                        let rest = &cell[start + "<t xml:space=\"preserve\">".len()..];
                        let end = rest.find("</t>").unwrap();
                        cells.push(rest[..end].to_owned());
                    } else if let Some(start) = cell.find("<v>") {
                        let rest = &cell[start + 3..];
                        let end = rest.find("</v>").unwrap();
                        cells.push(rest[..end].to_owned());
                    }
                }
                rows.push(cells);
            }
            sheets.push((name, rows));
        }
        sheets
    }

    #[test]
    fn csv_and_json_become_workbooks() {
        let csv = convert_bytes(
            "people.csv",
            b"name,age\nAda,36\nLin,28\n",
            OutputFormat::Xlsx,
        )
        .unwrap();
        assert_eq!(csv[0].name, std::path::PathBuf::from("people.xlsx"));
        let sheets = read_workbook(&csv[0].bytes);
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].0, "Sheet1");
        assert_eq!(sheets[0].1[0], vec!["name", "age"]);
        assert_eq!(sheets[0].1[1], vec!["Ada", "36"]);

        let json = convert_bytes(
            "people.json",
            br#"[{"name":"Ada","age":36},{"name":"Lin","age":28}]"#,
            OutputFormat::Xlsx,
        )
        .unwrap();
        let sheets = read_workbook(&json[0].bytes);
        assert_eq!(sheets[0].1[0], vec!["age", "name"]);
        assert_eq!(sheets[0].1[2], vec!["28", "Lin"]);
    }

    #[test]
    fn xml_and_tsv_become_workbooks() {
        let xml = convert_bytes(
            "rows.xml",
            br#"<rows><row><name>Ada</name><age>36</age></row><row><name>Lin</name><age>28</age></row></rows>"#,
            OutputFormat::Xlsx,
        )
        .unwrap();
        let sheets = read_workbook(&xml[0].bytes);
        assert_eq!(sheets[0].1[0], vec!["age", "name"]);
        assert_eq!(sheets[0].1[1], vec!["36", "Ada"]);

        let tsv = convert_bytes("people.tsv", b"name\tage\nAda\t36\n", OutputFormat::Xlsx).unwrap();
        let sheets = read_workbook(&tsv[0].bytes);
        assert_eq!(sheets[0].1[1], vec!["Ada", "36"]);
    }

    #[test]
    fn markdown_and_html_tables_become_workbooks() {
        let markdown = convert_bytes(
            "table.md",
            b"| Name | Age |\n| --- | --- |\n| Ada | 36 |\n",
            OutputFormat::Xlsx,
        )
        .unwrap();
        let sheets = read_workbook(&markdown[0].bytes);
        assert_eq!(sheets[0].1[0], vec!["Name", "Age"]);
        assert_eq!(sheets[0].1[1], vec!["Ada", "36"]);

        let html = convert_bytes(
            "table.html",
            b"<table><tr><th>Name</th><th>Age</th></tr><tr><td>Ada</td><td>36</td></tr></table>",
            OutputFormat::Xlsx,
        )
        .unwrap();
        let sheets = read_workbook(&html[0].bytes);
        assert_eq!(sheets[0].1[1], vec!["Ada", "36"]);
    }

    #[test]
    fn html_and_markdown_tables_become_json_csv_and_xml() {
        let html = b"<table><tr><th>Name</th><th>Age</th></tr><tr><td>Ada</td><td>36</td></tr><tr><td>Grace</td><td>40</td></tr></table>";
        let json = convert_bytes("table.html", html, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value[0]["Name"], "Ada");
        assert_eq!(value[1]["Age"], "40");

        let csv = convert_bytes("table.html", html, OutputFormat::Csv).unwrap();
        assert_eq!(
            String::from_utf8(csv[0].bytes.clone()).unwrap(),
            "Name,Age\nAda,36\nGrace,40\n"
        );

        let xml = convert_bytes("table.html", html, OutputFormat::Xml).unwrap();
        let xml = String::from_utf8(xml[0].bytes.clone()).unwrap();
        assert!(xml.contains("<Name>Ada</Name>"), "{xml}");

        let markdown = convert_bytes(
            "table.md",
            b"| Name | Age |\n| --- | --- |\n| Ada | 36 |\n",
            OutputFormat::Json,
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&markdown[0].bytes).unwrap();
        assert_eq!(value[0]["Name"], "Ada");

        let headerless = convert_bytes(
            "table.html",
            b"<table><tr><td>Ada</td><td>36</td></tr></table>",
            OutputFormat::Json,
        )
        .unwrap();
        let value: serde_json::Value = serde_json::from_slice(&headerless[0].bytes).unwrap();
        assert_eq!(value[0][0], "Ada");
    }

    #[test]
    fn tabular_data_becomes_images_and_svg() {
        let png = convert_bytes(
            "people.json",
            b"[{\"name\":\"Ada\",\"age\":36}]",
            OutputFormat::Png,
        )
        .unwrap();
        assert!(png[0].bytes.starts_with(b"\x89PNG"));
        let jpeg = convert_bytes(
            "people.xml",
            b"<people><name>Ada</name></people>",
            OutputFormat::Jpeg,
        )
        .unwrap();
        assert!(jpeg[0].bytes.starts_with(b"\xff\xd8\xff"));
        let svg = convert_bytes("people.csv", b"name,age\nAda,36\n", OutputFormat::Svg).unwrap();
        assert!(svg[0].bytes.starts_with(b"<svg"));
    }

    #[test]
    fn tabular_data_becomes_html_and_pdf() {
        let html = convert_bytes("people.csv", b"name,age\nAda,36\n", OutputFormat::Html).unwrap();
        let html = String::from_utf8(html[0].bytes.clone()).unwrap();
        assert!(html.contains("<table>"), "{html}");
        assert!(html.contains("<td>Ada</td>"), "{html}");

        let pdf = convert_bytes("people.csv", b"name,age\nAda,36\n", OutputFormat::Pdf).unwrap();
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));
        let pdf = convert_bytes(
            "rows.xml",
            b"<rows><row><name>Ada</name></row></rows>",
            OutputFormat::Pdf,
        )
        .unwrap();
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn docx_tables_become_a_workbook() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-office.docx");
        let input = std::fs::read(path).unwrap();
        let files = convert_bytes("report.docx", &input, OutputFormat::Xlsx).unwrap();
        let sheets = read_workbook(&files[0].bytes);
        assert_eq!(sheets.len(), 1);
        assert_eq!(sheets[0].1[0], vec!["Item", "Quantity", "Notes"]);
        assert_eq!(sheets[0].1[1], vec!["Widgets", "3", "new"]);
    }
}

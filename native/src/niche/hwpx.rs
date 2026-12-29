// SPDX-License-Identifier: GPL-2.0-or-later

//! Hancom Office Hangul (`.hwpx`) text extraction.
//!
//! HWPX is an OWPML ZIP package. The document body lives in
//! `Contents/section*.xml`; paragraph text is in `<hp:t>` runs. The website
//! reads HWPX through MuPDF; the native app extracts the same text and feeds it
//! through the normal text and document pipeline.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use quick_xml::events::{BytesRef, Event};
use quick_xml::name::QName;
use quick_xml::Reader as XmlReader;
use std::io::{Cursor, Read};

fn hwpx_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "hwpx",
        message: message.into(),
    }
}

fn local_name<'a>(name: &QName<'a>) -> &'a str {
    name.local_name().into_inner()
}

fn push_ref(text: &mut String, reference: BytesRef<'_>) {
    match reference.resolve_char_ref() {
        Ok(Some(character)) => text.push(character),
        Ok(None) => {
            let name = reference.into_inner();
            let replacement = match name.as_ref() {
                "amp" => "&",
                "lt" => "<",
                "gt" => ">",
                "quot" => "\"",
                "apos" => "'",
                _ => return,
            };
            text.push_str(replacement);
        }
        Err(_) => {}
    }
}

fn section_number(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("Contents/section")?;
    let digits = rest.strip_suffix(".xml")?;
    digits.parse().ok()
}

fn extract_section(xml: &[u8], output: &mut String) -> Result<(), ConvertError> {
    let mut reader = XmlReader::from_reader(xml);
    let mut in_text = false;
    loop {
        match reader
            .read_event()
            .map_err(|error| hwpx_error(format!("could not read the HWPX XML: {error}")))?
        {
            Event::Eof => break,
            Event::Start(element) => match local_name(&element.name()) {
                "t" => in_text = true,
                "tab" => output.push('\t'),
                "lineBreak" => output.push('\n'),
                _ => {}
            },
            Event::Empty(element) => match local_name(&element.name()) {
                "tab" => output.push('\t'),
                "lineBreak" => output.push('\n'),
                _ => {}
            },
            Event::End(element) => match local_name(&element.name()) {
                "t" => in_text = false,
                "p" => output.push('\n'),
                _ => {}
            },
            Event::Text(element) => {
                if in_text {
                    output.push_str(&element.xml10_content());
                }
            }
            Event::CData(element) => {
                if in_text {
                    output.push_str(&element.into_inner());
                }
            }
            Event::GeneralRef(element) if in_text => push_ref(output, element),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn extract_text(input: &[u8]) -> Result<String, ConvertError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input))
        .map_err(|error| hwpx_error(format!("the file is not a ZIP package: {error}")))?;
    let mut sections: Vec<(usize, String)> = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| hwpx_error(format!("could not read the HWPX package: {error}")))?;
        let name = entry.name().to_owned();
        if let Some(number) = section_number(&name) {
            sections.push((number, name));
        }
    }
    if sections.is_empty() {
        return Err(hwpx_error("the HWPX package has no section XML"));
    }
    sections.sort_by_key(|(number, _)| *number);
    let mut output = String::new();
    for (_, name) in sections {
        let mut entry = archive
            .by_name(&name)
            .map_err(|error| hwpx_error(format!("could not read {name}: {error}")))?;
        let mut xml = Vec::new();
        entry
            .read_to_end(&mut xml)
            .map_err(|error| hwpx_error(format!("could not read {name}: {error}")))?;
        extract_section(&xml, &mut output)?;
    }
    Ok(output)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension != "hwpx" {
        return Ok(None);
    }
    let text = extract_text(input)?;
    let stem = std::path::Path::new(input_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("document");
    let synthetic = format!("{stem}.txt");
    let files =
        crate::convert::convert_bytes_with_options(&synthetic, text.as_bytes(), target, options)?;
    Ok(Some(files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn sample_hwpx() -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("mimetype", options).unwrap();
            writer.write_all(b"application/hwp+zip").unwrap();
            writer.start_file("Contents/section0.xml", options).unwrap();
            writer
                .write_all(
                    br#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p><hp:run><hp:t>Hello</hp:t></hp:run></hp:p>
  <hp:p><hp:run><hp:t>World &amp; friends</hp:t><hp:tab/><hp:t>!</hp:t></hp:run></hp:p>
</hs:sec>"#,
                )
                .unwrap();
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn extracts_paragraph_text() {
        let text = extract_text(&sample_hwpx()).unwrap();
        assert_eq!(text, "Hello\nWorld & friends\t!\n");
    }

    #[test]
    fn rejects_non_zip_and_empty_packages() {
        assert!(extract_text(b"not a zip").is_err());
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("mimetype", options).unwrap();
            writer.write_all(b"application/hwp+zip").unwrap();
            writer.finish().unwrap();
        }
        assert!(extract_text(&cursor.into_inner()).is_err());
    }
}

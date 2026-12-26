// SPDX-License-Identifier: GPL-2.0-or-later

//! Rich Text Format reader.
//!
//! Reads the document body of an RTF file into paragraphs, headings, inline
//! bold/italic/underline runs and simple tables. Destinations such as the font
//! table, stylesheet, pictures, fields and headers are skipped. The result is
//! rendered to HTML for the PDF, DOCX, XLSX, EPUB and Markdown targets and to
//! plain text for the text targets.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::{output_name, unsupported};
use crate::text::encode_text;

#[derive(Clone, Debug, Default)]
struct Format {
    bold: bool,
    italic: bool,
    underline: bool,
    outline_level: Option<u8>,
    in_table: bool,
    uc_skip: usize,
}

#[derive(Clone, Debug, Default)]
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
}

#[derive(Clone, Debug)]
enum Block {
    Paragraph { heading: Option<u8>, runs: Vec<Run> },
    Table(Vec<Vec<Vec<Run>>>),
}

#[derive(Default)]
struct Document {
    blocks: Vec<Block>,
    runs: Vec<Run>,
    cell: Vec<Run>,
    row: Vec<Vec<Run>>,
    table: Vec<Vec<Vec<Run>>>,
}

impl Document {
    fn push_text(&mut self, text: &str, format: &Format) {
        if text.is_empty() {
            return;
        }
        let target = if format.in_table {
            &mut self.cell
        } else {
            &mut self.runs
        };
        if let Some(last) = target.last_mut() {
            if last.bold == format.bold
                && last.italic == format.italic
                && last.underline == format.underline
            {
                last.text.push_str(text);
                return;
            }
        }
        target.push(Run {
            text: text.to_owned(),
            bold: format.bold,
            italic: format.italic,
            underline: format.underline,
        });
    }

    fn flush_table(&mut self) {
        if !self.row.is_empty() {
            self.table.push(std::mem::take(&mut self.row));
        }
        if !self.table.is_empty() {
            self.blocks
                .push(Block::Table(std::mem::take(&mut self.table)));
        }
    }

    fn flush_paragraph(&mut self) {
        if !self.runs.is_empty() {
            let runs = std::mem::take(&mut self.runs);
            let heading = None;
            self.blocks.push(Block::Paragraph { heading, runs });
        }
    }

    fn finish(mut self) -> Vec<Block> {
        if !self.cell.is_empty() {
            self.row.push(std::mem::take(&mut self.cell));
        }
        self.flush_table();
        self.flush_paragraph();
        self.blocks
    }
}

fn cp1252(byte: u8) -> char {
    match byte {
        0x80 => '\u{20ac}',
        0x82 => '\u{201a}',
        0x83 => '\u{0192}',
        0x84 => '\u{201e}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02c6}',
        0x89 => '\u{2030}',
        0x8a => '\u{0160}',
        0x8b => '\u{2039}',
        0x8c => '\u{0152}',
        0x8e => '\u{017d}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201c}',
        0x94 => '\u{201d}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02dc}',
        0x99 => '\u{2122}',
        0x9a => '\u{0161}',
        0x9b => '\u{203a}',
        0x9c => '\u{0153}',
        0x9e => '\u{017e}',
        0x9f => '\u{0178}',
        other => char::from(other),
    }
}

fn is_destination(word: &str) -> bool {
    matches!(
        word,
        "fonttbl"
            | "colortbl"
            | "stylesheet"
            | "info"
            | "pict"
            | "object"
            | "header"
            | "headerl"
            | "headerr"
            | "headerf"
            | "footer"
            | "footerl"
            | "footerr"
            | "footerf"
            | "footnote"
            | "annotation"
            | "fldinst"
            | "listtable"
            | "listoverridetable"
            | "rsidtbl"
            | "generator"
            | "themedata"
            | "colorschememapping"
            | "latentstyles"
            | "datastore"
            | "mmathPr"
            | "xmlnstbl"
            | "shp"
            | "shpinst"
            | "sp"
            | "sn"
            | "sv"
            | "nonshppict"
            | "listtext"
            | "pntext"
            | "pn"
            | "pntxta"
            | "pntxtb"
            | "filetbl"
            | "revtbl"
            | "rsid"
            | "pgdsctbl"
            | "pgdsc"
            | "bkmkstart"
            | "bkmkend"
            | "objdata"
            | "atnid"
            | "atnauthor"
            | "atndate"
            | "atnref"
            | "atnparent"
            | "atnicn"
            | "fldpriv"
    )
}

fn parse(input: &[u8]) -> Result<Vec<Block>, ConvertError> {
    let trimmed = input
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(input.len());
    if !input[trimmed..].starts_with(b"{\\rtf") {
        return Err(ConvertError::Rtf(
            "the file does not start with an RTF header".to_owned(),
        ));
    }
    let mut document = Document::default();
    let mut stack: Vec<Format> = vec![Format {
        uc_skip: 1,
        ..Default::default()
    }];
    let mut skip_stack: Vec<bool> = vec![false];
    let mut pending_skip = 0usize;
    let mut index = trimmed;
    while index < input.len() {
        let byte = input[index];
        match byte {
            b'{' => {
                let current = stack.last().cloned().unwrap_or_default();
                stack.push(current);
                skip_stack.push(false);
                index += 1;
            }
            b'}' => {
                if stack.len() > 1 {
                    stack.pop();
                    skip_stack.pop();
                }
                index += 1;
            }
            b'\\' => {
                index += 1;
                if index >= input.len() {
                    break;
                }
                let next = input[index];
                if next.is_ascii_alphabetic() {
                    let start = index;
                    while index < input.len() && input[index].is_ascii_alphabetic() {
                        index += 1;
                    }
                    let word = String::from_utf8_lossy(&input[start..index]).to_ascii_lowercase();
                    let mut negative = false;
                    if index < input.len() && input[index] == b'-' {
                        negative = true;
                        index += 1;
                    }
                    let number_start = index;
                    while index < input.len() && input[index].is_ascii_digit() {
                        index += 1;
                    }
                    let has_parameter = index > number_start;
                    let parameter = if has_parameter {
                        let value: i32 = String::from_utf8_lossy(&input[number_start..index])
                            .parse()
                            .unwrap_or(0);
                        if negative {
                            -value
                        } else {
                            value
                        }
                    } else {
                        0
                    };
                    if index < input.len() && input[index] == b' ' {
                        index += 1;
                    }
                    let skipping = skip_stack.iter().any(|&value| value);
                    if word == "*" {
                        if let Some(last) = skip_stack.last_mut() {
                            *last = true;
                        }
                        continue;
                    }
                    if is_destination(&word) {
                        if let Some(last) = skip_stack.last_mut() {
                            *last = true;
                        }
                        continue;
                    }
                    if skipping {
                        if word == "bin" && parameter > 0 {
                            index = (index + parameter as usize).min(input.len());
                        }
                        continue;
                    }
                    let format = stack.last_mut().expect("the root group is always present");
                    match word.as_str() {
                        "par" | "sect" | "page" => {
                            if format.in_table {
                                // A paragraph mark inside a cell is just text.
                                document.push_text(" ", format);
                            } else {
                                document.flush_table();
                                document.flush_paragraph();
                            }
                        }
                        "line" => document.push_text("\n", format),
                        "tab" => document.push_text("\t", format),
                        "b" => format.bold = if has_parameter { parameter != 0 } else { true },
                        "i" => format.italic = if has_parameter { parameter != 0 } else { true },
                        "ul" => {
                            format.underline = if has_parameter { parameter != 0 } else { true }
                        }
                        "plain" => {
                            format.bold = false;
                            format.italic = false;
                            format.underline = false;
                        }
                        "pard" => {
                            format.in_table = false;
                            format.outline_level = None;
                        }
                        "intbl" => format.in_table = true,
                        "trowd" => format.in_table = true,
                        "cell" => {
                            document.row.push(std::mem::take(&mut document.cell));
                        }
                        "row" => {
                            if !document.cell.is_empty() {
                                document.row.push(std::mem::take(&mut document.cell));
                            }
                            if !document.row.is_empty() {
                                document.table.push(std::mem::take(&mut document.row));
                            }
                        }
                        "outlinelevel" => {
                            format.outline_level =
                                (0..=5).contains(&parameter).then_some(parameter as u8);
                        }
                        "uc" => format.uc_skip = parameter.max(0) as usize,
                        "u" => {
                            let code = if parameter < 0 {
                                (parameter + 65_536) as u32
                            } else {
                                parameter as u32
                            };
                            if let Some(character) = char::from_u32(code) {
                                let mut text = String::new();
                                text.push(character);
                                document.push_text(&text, format);
                            }
                            pending_skip = format.uc_skip;
                        }
                        "emdash" => document.push_text("\u{2014}", format),
                        "endash" => document.push_text("\u{2013}", format),
                        "lquote" => document.push_text("\u{2018}", format),
                        "rquote" => document.push_text("\u{2019}", format),
                        "ldblquote" => document.push_text("\u{201c}", format),
                        "rdblquote" => document.push_text("\u{201d}", format),
                        "bullet" => document.push_text("\u{2022}", format),
                        "bin" if parameter > 0 => {
                            index = (index + parameter as usize).min(input.len());
                        }
                        _ => {}
                    }
                } else if next == b'\'' {
                    if index + 2 < input.len() {
                        let hex = &input[index + 1..index + 3];
                        if let Ok(value) = u8::from_str_radix(&String::from_utf8_lossy(hex), 16) {
                            index += 3;
                            if pending_skip > 0 {
                                pending_skip -= 1;
                            } else if !skip_stack.iter().any(|&value| value) {
                                let format = stack.last().cloned().unwrap_or_default();
                                let mut text = String::new();
                                text.push(cp1252(value));
                                document.push_text(&text, &format);
                            }
                            continue;
                        }
                    }
                    index += 1;
                } else {
                    index += 1;
                    if pending_skip > 0 {
                        pending_skip -= 1;
                        continue;
                    }
                    if skip_stack.iter().any(|&value| value) {
                        continue;
                    }
                    let format = stack.last().cloned().unwrap_or_default();
                    let text = match next {
                        b'\\' => "\\",
                        b'{' => "{",
                        b'}' => "}",
                        b'~' => "\u{00a0}",
                        b'-' => "",
                        b'_' => "\u{2011}",
                        b'\n' | b'\r' => "",
                        _ => "",
                    };
                    if !text.is_empty() {
                        document.push_text(text, &format);
                    }
                }
            }
            b'\r' | b'\n' => index += 1,
            _ => {
                index += 1;
                if pending_skip > 0 {
                    pending_skip -= 1;
                    continue;
                }
                if skip_stack.iter().any(|&value| value) {
                    continue;
                }
                if byte == b'\t' {
                    continue;
                }
                let format = stack.last().cloned().unwrap_or_default();
                let mut text = String::new();
                text.push(cp1252(byte));
                document.push_text(&text, &format);
            }
        }
    }
    Ok(document.finish())
}

fn escape_html(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            '\n' => output.push_str("<br>"),
            character => output.push(character),
        }
    }
    output
}

fn render_runs(runs: &[Run]) -> String {
    let mut output = String::new();
    for run in runs {
        let mut text = escape_html(&run.text);
        if run.underline {
            text = format!("<u>{text}</u>");
        }
        if run.italic {
            text = format!("<em>{text}</em>");
        }
        if run.bold {
            text = format!("<strong>{text}</strong>");
        }
        output.push_str(&text);
    }
    output
}

fn render_html(blocks: &[Block]) -> String {
    let mut body = String::new();
    for block in blocks {
        match block {
            Block::Paragraph { heading, runs } => {
                let content = render_runs(runs);
                if let Some(level) = heading {
                    body.push_str(&format!("<h{level}>{content}</h{level}>"));
                } else {
                    body.push_str(&format!("<p>{content}</p>"));
                }
            }
            Block::Table(rows) => {
                body.push_str("<table>");
                for row in rows {
                    body.push_str("<tr>");
                    for cell in row {
                        body.push_str(&format!("<td>{}</td>", render_runs(cell)));
                    }
                    body.push_str("</tr>");
                }
                body.push_str("</table>");
            }
        }
    }
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>{body}</body></html>"
    )
}

fn render_text(blocks: &[Block]) -> String {
    let mut output = String::new();
    for block in blocks {
        match block {
            Block::Paragraph { runs, .. } => {
                let text: String = runs.iter().map(|run| run.text.as_str()).collect();
                if !text.trim().is_empty() {
                    output.push_str(&text);
                    output.push_str("\n\n");
                }
            }
            Block::Table(rows) => {
                for row in rows {
                    let cells: Vec<String> = row
                        .iter()
                        .map(|cell| cell.iter().map(|run| run.text.as_str()).collect())
                        .collect();
                    output.push_str(&cells.join("\t"));
                    output.push('\n');
                }
                output.push('\n');
            }
        }
    }
    output.trim_end().to_owned() + "\n"
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let blocks = parse(input)?;
    let html = render_html(&blocks);
    let bytes = match target {
        OutputFormat::Text
        | OutputFormat::TextUtf8NoBom
        | OutputFormat::TextUtf8Bom
        | OutputFormat::TextUtf16Le
        | OutputFormat::TextUtf16Be
        | OutputFormat::TextUtf32Le
        | OutputFormat::TextUtf32Be => encode_text(&render_text(&blocks), target)?,
        OutputFormat::Html => html.into_bytes(),
        OutputFormat::Markdown => {
            return crate::ebook::convert_document(input_name, html.as_bytes(), "html", target);
        }
        OutputFormat::Epub => {
            return crate::ebook::convert_to_epub(input_name, html.as_bytes(), "html", options);
        }
        OutputFormat::Pdf => {
            return crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options);
        }
        OutputFormat::Docx => {
            return crate::docx_write::convert(input_name, html.as_bytes(), "html", options);
        }
        OutputFormat::Xlsx => {
            return crate::xlsx_write::convert(input_name, html.as_bytes(), "html");
        }
        OutputFormat::Csv | OutputFormat::Json | OutputFormat::Xml => {
            if html.contains("<table>") {
                return crate::xlsx_write::html_to_data(
                    input_name,
                    html.as_bytes(),
                    "html",
                    target,
                );
            }
            let text = render_text(&blocks);
            let bytes = match target {
                OutputFormat::Csv => crate::data::text_to_csv(&text)?,
                OutputFormat::Json => serde_json::to_vec_pretty(&serde_json::Value::String(text))?,
                OutputFormat::Xml => {
                    crate::data::json_to_xml(&serde_json::json!({ "text": text })).into_bytes()
                }
                _ => unreachable!("only CSV, JSON and XML reach this branch"),
            };
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes,
            }]);
        }
        OutputFormat::Svg | OutputFormat::Svgz => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            return crate::convert::render_pdf_svg_pages(
                input_name,
                &pdf[0].bytes,
                target,
                options,
            );
        }
        OutputFormat::Pptx => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            let bytes = crate::office_write::pdf_to_pptx(&pdf[0].bytes)?;
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes,
            }]);
        }
        _ if target.is_image_target() => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            return crate::convert::render_pdf_pages(input_name, &pdf[0].bytes, target, options);
        }
        _ => return Err(unsupported("rtf", target)),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = b"{\\rtf1\\ansi\\deff0{\\fonttbl{\\f0 Times New Roman;}}\\pard\\b Hello\\b0  world\\par Second paragraph.\\par}";

    #[test]
    fn reads_paragraphs_and_formatting() {
        let blocks = parse(SAMPLE).unwrap();
        assert_eq!(blocks.len(), 2);
        let html = render_html(&blocks);
        assert!(html.contains("<strong>Hello</strong>"), "{html}");
        assert!(html.contains("world"), "{html}");
        assert!(html.contains("Second paragraph."), "{html}");
        assert_eq!(render_text(&blocks), "Hello world\n\nSecond paragraph.\n");
    }

    #[test]
    fn converts_rtf_to_data_images_and_svg() {
        let csv = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Csv).unwrap();
        assert!(String::from_utf8_lossy(&csv[0].bytes).contains("Hello world"));
        let json = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Json).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert!(value.as_str().unwrap().contains("Hello world"), "{value}");
        let png = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Png).unwrap();
        assert!(png[0].bytes.starts_with(b"\x89PNG"));
        let svg = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Svg).unwrap();
        assert!(svg[0].bytes.starts_with(b"<svg"));
    }

    #[test]
    fn skips_destinations_and_reads_tables() {
        let input = b"{\\rtf1{\\fonttbl{\\f0 Arial;}}{\\colortbl;\\red0\\green0\\blue0;}\\trowd\\intbl A\\cell B\\cell\\row\\pard After table.\\par}";
        let blocks = parse(input).unwrap();
        let html = render_html(&blocks);
        assert!(
            html.contains("<table><tr><td>A</td><td>B</td></tr></table>"),
            "{html}"
        );
        assert!(html.contains("After table."), "{html}");
        assert!(!html.contains("Arial"), "{html}");
    }

    #[test]
    fn converts_rtf_to_text_html_pdf_and_docx() {
        let text = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Text).unwrap();
        assert_eq!(text[0].name, std::path::PathBuf::from("note.txt"));
        assert!(String::from_utf8_lossy(&text[0].bytes).contains("Second paragraph."));

        let html = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Html).unwrap();
        assert!(String::from_utf8_lossy(&html[0].bytes).contains("<strong>Hello</strong>"));

        let pdf = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Pdf).unwrap();
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));

        let docx = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Docx).unwrap();
        assert_eq!(docx[0].name, std::path::PathBuf::from("note.docx"));
        assert!(docx[0].bytes.starts_with(b"PK"));

        let markdown =
            crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Markdown).unwrap();
        assert!(String::from_utf8_lossy(&markdown[0].bytes).contains("Second paragraph."));

        let epub = crate::convert::convert_bytes("note.rtf", SAMPLE, OutputFormat::Epub).unwrap();
        assert!(epub[0].bytes.starts_with(b"PK"));

        let table = b"{\\rtf1\\trowd\\intbl A\\cell B\\cell\\row\\pard}";
        let xlsx = crate::convert::convert_bytes("table.rtf", table, OutputFormat::Xlsx).unwrap();
        assert_eq!(xlsx[0].name, std::path::PathBuf::from("table.xlsx"));
        assert!(xlsx[0].bytes.starts_with(b"PK"));
    }

    #[test]
    fn decodes_hex_and_unicode_escapes() {
        let input = b"{\\rtf1 Caf\\'e9 \\u8212? end\\par}";
        let blocks = parse(input).unwrap();
        assert_eq!(render_text(&blocks), "Caf\u{e9} \u{2014} end\n");
    }
}

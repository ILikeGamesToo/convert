// SPDX-License-Identifier: GPL-2.0-or-later

//! Office documents rendered to PDF.
//!
//! The office reader in `office.rs` extracts text and data. This module renders
//! the same containers as HTML and hands the HTML to `printpdf`'s pure-Rust
//! HTML/CSS layout engine (azul-layout), which paginates it into a PDF. The
//! fonts are vendored under `assets/fonts` (Liberation, OFL; Droid Sans
//! Fallback, Apache-2.0), so the output does not depend on the machine's
//! installed fonts and nothing is downloaded at conversion time.
//!
//! The HTML is deliberately simple and well-formed XHTML: headings,
//! paragraphs, lists, tables, inline formatting, images and page breaks. That
//! is the same shape the web app's envelope parser emits for office → HTML,
//! extended with the images and table spans the native reader already knows
//! how to find.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::html_pdf::{
    page_setup, prepare_image, render_html, PageSetup, RenderError, MAX_HTML_BYTES, MAX_IMAGES,
    MAX_IMAGE_BYTES,
};
use crate::office::{self, OfficeKind};
use crate::options::ConversionOptions;
use crate::shared::{file_extension, output_name};
use calamine::Data;
use printpdf::Base64OrRaw;
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader as XmlReader;
use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::path::Path;

/// English Metric Units per CSS pixel: 914400 EMU per inch, 96 CSS px per inch.
const EMU_PER_PX: f64 = 9_525.0;

/// EMU per millimetre: 914400 / 25.4.
const EMU_PER_MM: f64 = 36_000.0;

const PAGE_BREAK: &str = "<div class=\"page-break\"></div>";

const CSS: &str = r#"
body { font-family: "Liberation Sans", "Droid Sans Fallback", sans-serif; font-size: 11pt; line-height: 1.35; color: #000000; }
h1 { font-size: 20pt; margin: 0 0 10pt 0; }
h2 { font-size: 16pt; margin: 12pt 0 6pt 0; }
h3 { font-size: 13pt; margin: 10pt 0 5pt 0; }
h4 { font-size: 11pt; margin: 8pt 0 4pt 0; }
h5 { font-size: 11pt; margin: 8pt 0 4pt 0; }
h6 { font-size: 11pt; margin: 8pt 0 4pt 0; }
p { margin: 0 0 6pt 0; }
table { border-collapse: collapse; width: 100%; margin: 0 0 8pt 0; }
td, th { border: 1px solid #666666; padding: 3pt; vertical-align: top; }
ul { margin: 0 0 6pt 0; padding-left: 18pt; }
li { margin: 0 0 2pt 0; }
img { max-width: 100%; }
.page-break { break-before: page; }
"#;

/// Whether this office kind has a PDF renderer. ODS and the legacy XLS
/// stay on the text/data path.
pub(crate) fn supports_kind(kind: OfficeKind) -> bool {
    matches!(
        kind,
        OfficeKind::Docx | OfficeKind::Pptx | OfficeKind::Xlsx | OfficeKind::Odt | OfficeKind::Odp
    )
}

/// Whether a bare extension names an office format this module renders to PDF.
pub(crate) fn supports_extension(extension: &str) -> bool {
    matches!(extension, "docx" | "pptx" | "xlsx" | "odt" | "odp")
}

struct Rendered {
    body: String,
    images: BTreeMap<String, Base64OrRaw>,
    setup: PageSetup,
}

#[derive(Default)]
struct ImageSink {
    images: BTreeMap<String, Base64OrRaw>,
    count: usize,
}

fn rendered_document(
    input_name: &str,
    input: &[u8],
    kind: OfficeKind,
    options: &ConversionOptions,
) -> Result<(String, Rendered), ConvertError> {
    if !supports_kind(kind) {
        return Err(crate::shared::unsupported(
            &file_extension(input_name),
            OutputFormat::Pdf,
        ));
    }
    let rendered = match kind {
        OfficeKind::Docx => docx_document(input, options)?,
        OfficeKind::Pptx => pptx_document(input)?,
        OfficeKind::Xlsx => xlsx_document(input, options)?,
        OfficeKind::Odt => odt_document(input, options)?,
        OfficeKind::Odp => odp_document(input, options)?,
        _ => unreachable!("checked by supports_kind"),
    };
    let title = Path::new(input_name)
        .file_stem()
        .filter(|stem| !stem.is_empty())
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document".to_owned());
    Ok((title, rendered))
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    kind: OfficeKind,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let (title, rendered) = rendered_document(input_name, input, kind, &options)?;
    let html = document_html(&title, &rendered.body);
    if html.len() > MAX_HTML_BYTES {
        return Err(ConvertError::OfficePdf(
            "the document is too large to render as PDF".to_owned(),
        ));
    }
    let bytes =
        render_html(&html, rendered.images, rendered.setup, &title).map_err(
            |error| match error {
                RenderError::Failed(message) => ConvertError::OfficePdf(message),
                RenderError::TooManyPages { pages, max } => {
                    ConvertError::PdfTooManyPages { pages, max }
                }
            },
        )?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Pdf.extension()),
        bytes,
    }])
}

/// The office document as one self-contained HTML file. Images are inlined as
/// data URLs, so the result has no external references.
pub(crate) fn html_document(
    input_name: &str,
    input: &[u8],
    kind: OfficeKind,
    options: ConversionOptions,
) -> Result<String, ConvertError> {
    let (title, rendered) = rendered_document(input_name, input, kind, &options)?;
    let mut html = document_html(&title, &rendered.body);
    for (key, image) in rendered.images {
        let raw = match image {
            Base64OrRaw::Raw(bytes) => bytes,
            Base64OrRaw::B64(text) => text.into_bytes(),
        };
        let (bytes, _) = prepare_image(&raw).unwrap_or((raw, None));
        let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            "image/jpeg"
        } else {
            "application/octet-stream"
        };
        let data_url = format!("data:{mime};base64,{}", base64_encode(&bytes));
        html = html.replace(&format!("src=\"{key}\""), &format!("src=\"{data_url}\""));
    }
    Ok(html)
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(first >> 2) as usize] as char);
        out.push(ALPHABET[(((first & 0x03) << 4) | (second >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(third & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn document_html(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" lang=\"en\"><head><title>{}</title><style>{}</style></head><body>{}</body></html>",
        escape_xml(title),
        CSS,
        body
    )
}

// ---- Shared XML and image helpers -----------------------------------------

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#160;&#160;&#160;&#160;"),
            '\n' | '\r' => out.push(' '),
            character if (character as u32) < 0x20 => {}
            character if matches!(character as u32, 0xFFFE | 0xFFFF) => {}
            character => out.push(character),
        }
    }
    out
}

fn on_off(element: &BytesStart<'_>, default: bool) -> bool {
    match office::attribute(element, "val") {
        Some(value) => !matches!(
            value.to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "none"
        ),
        None => default,
    }
}

fn parse_hex_color(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches('#');
    if value.len() == 6 && value.chars().all(|character| character.is_ascii_hexdigit()) {
        Some(format!("#{value}"))
    } else {
        None
    }
}

fn highlight_color(value: &str) -> Option<String> {
    let color = match value.to_ascii_lowercase().as_str() {
        "yellow" => "#FFFF00",
        "green" => "#00FF00",
        "cyan" => "#00FFFF",
        "magenta" => "#FF00FF",
        "blue" => "#0000FF",
        "red" => "#FF0000",
        "darkblue" => "#000080",
        "darkcyan" => "#008080",
        "darkgreen" => "#008000",
        "darkmagenta" => "#800080",
        "darkred" => "#800000",
        "darkyellow" => "#808000",
        "darkgray" | "darkgrey" => "#808080",
        "lightgray" | "lightgrey" => "#D3D3D3",
        "black" => "#000000",
        "white" => "#FFFFFF",
        _ => return None,
    };
    Some(color.to_owned())
}

fn scheme_color(value: &str) -> Option<String> {
    let color = match value {
        "tx1" | "dk1" => "#000000",
        "bg1" | "lt1" => "#FFFFFF",
        "tx2" | "dk2" => "#44546A",
        "bg2" | "lt2" => "#E7E6E6",
        "accent1" => "#4472C4",
        "accent2" => "#ED7D31",
        "accent3" => "#A5A5A5",
        "accent4" => "#FFC000",
        "accent5" => "#5B9BD5",
        "accent6" => "#70AD47",
        "hlink" => "#0563C1",
        "folHlink" => "#954F72",
        _ => return None,
    };
    Some(color.to_owned())
}

fn map_font_family(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.contains("mono")
        || lower.contains("courier")
        || lower.contains("consolas")
        || lower.contains("menlo")
    {
        "Liberation Mono"
    } else if (lower.contains("serif") && !lower.contains("sans-serif"))
        || lower.contains("times")
        || lower.contains("cambria")
        || lower.contains("georgia")
        || lower.contains("garamond")
        || lower.contains("palatino")
        || lower.contains("minion")
        || lower.contains("book")
        || lower.contains("roman")
    {
        "Liberation Serif"
    } else {
        "Liberation Sans"
    }
}

fn alignment(value: &Option<String>) -> Option<&'static str> {
    match value.as_deref() {
        Some("center") => Some("center"),
        Some("right") | Some("end") => Some("right"),
        Some("both") | Some("distribute") => Some("justify"),
        _ => None,
    }
}

fn slide_alignment(value: &Option<String>) -> Option<&'static str> {
    match value.as_deref() {
        Some("ctr") => Some("center"),
        Some("r") => Some("right"),
        Some("just") | Some("dist") => Some("justify"),
        _ => None,
    }
}

fn rels_path_for(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((directory, file)) => format!("{directory}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

fn resolve_part_path(base_dir: &str, target: &str) -> String {
    let target = target.replace('\\', "/");
    let joined = if let Some(stripped) = target.strip_prefix('/') {
        stripped.to_owned()
    } else if base_dir.is_empty() {
        target
    } else {
        format!("{base_dir}/{target}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn read_relationships(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    path: &str,
    format: &'static str,
) -> Result<HashMap<String, String>, ConvertError> {
    let Some(bytes) = office::read_part(archive, path, format)? else {
        return Ok(HashMap::new());
    };
    let xml = office::decode_part(&bytes, format)?;
    let mut targets = HashMap::new();
    let mut reader = XmlReader::from_str(&xml);
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error(format, error))?
        {
            Event::Eof => break,
            Event::Start(element) | Event::Empty(element) => {
                if office::local_name(&element.name()) != "Relationship" {
                    continue;
                }
                let external = office::attribute(&element, "TargetMode")
                    .is_some_and(|mode| mode.eq_ignore_ascii_case("external"));
                if external {
                    continue;
                }
                if let (Some(id), Some(target)) = (
                    office::attribute(&element, "Id"),
                    office::attribute(&element, "Target"),
                ) {
                    targets.insert(id, target);
                }
            }
            _ => {}
        }
    }
    Ok(targets)
}

#[allow(clippy::too_many_arguments)]
fn add_image(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    base_dir: &str,
    rels: &HashMap<String, String>,
    rel_id: &str,
    extent_px: Option<(f64, f64)>,
    alt: &str,
    sink: &mut ImageSink,
    format: &'static str,
) -> Result<Option<String>, ConvertError> {
    if sink.count >= MAX_IMAGES {
        return Ok(None);
    }
    let Some(target) = rels.get(rel_id) else {
        return Ok(None);
    };
    let path = resolve_part_path(base_dir, target);
    let Some(bytes) = office::read_part_limited(archive, &path, format, MAX_IMAGE_BYTES)? else {
        return Ok(None);
    };
    let Some((data, natural)) = prepare_image(&bytes) else {
        return Ok(None);
    };
    let (width, height) = extent_px.or(natural).unwrap_or((120.0, 90.0));
    if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
        return Ok(None);
    }
    let key = format!("img{}", sink.count);
    sink.count += 1;
    sink.images.insert(key.clone(), Base64OrRaw::Raw(data));
    // azul reads the `width`/`height` attributes as whole CSS pixels and gives
    // an image with an unparsable value a zero-sized box, which printpdf then
    // skips. Keep the attributes integral and carry the exact size in CSS.
    let attr_width = width.round().max(1.0) as u64;
    let attr_height = height.round().max(1.0) as u64;
    Ok(Some(format!(
        "<img src=\"{key}\" width=\"{attr_width}\" height=\"{attr_height}\" style=\"width:{width:.2}px;height:{height:.2}px\" alt=\"{}\"/>",
        escape_xml(alt)
    )))
}

fn parse_vml_style(style: &str) -> Option<(f64, f64)> {
    let mut width = None;
    let mut height = None;
    for declaration in style.split(';') {
        let Some((name, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let parsed = match value.strip_suffix("pt") {
            Some(number) => number.parse::<f64>().ok().map(|v| v * 96.0 / 72.0),
            None => match value.strip_suffix("in") {
                Some(number) => number.parse::<f64>().ok().map(|v| v * 96.0),
                None => match value.strip_suffix("cm") {
                    Some(number) => number.parse::<f64>().ok().map(|v| v * 96.0 / 2.54),
                    None => match value.strip_suffix("mm") {
                        Some(number) => number.parse::<f64>().ok().map(|v| v * 96.0 / 25.4),
                        None => value
                            .strip_suffix("px")
                            .unwrap_or(value)
                            .parse::<f64>()
                            .ok(),
                    },
                },
            },
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "width" => width = parsed,
            "height" => height = parsed,
            _ => {}
        }
    }
    Some((width?, height?))
}

// ---- Lists ----------------------------------------------------------------

/// Tracks the open `<ul>`/`<li>` chain so consecutive list paragraphs become
/// one nested list instead of a run of unrelated bullets.
#[derive(Default)]
struct ListState {
    levels: Vec<u8>,
}

impl ListState {
    fn item(&mut self, out: &mut String, level: u8, content: &str) {
        let level = level.clamp(1, 9);
        let current = self.levels.last().copied().unwrap_or(0);
        if self.levels.is_empty() {
            for next in 1..=level {
                out.push_str("<ul><li>");
                self.levels.push(next);
            }
        } else if level > current {
            for next in (current + 1)..=level {
                out.push_str("<ul><li>");
                self.levels.push(next);
            }
        } else if level == current {
            out.push_str("</li><li>");
        } else {
            while self.levels.last().copied().unwrap_or(0) > level {
                out.push_str("</li></ul>");
                self.levels.pop();
            }
            out.push_str("</li><li>");
        }
        if content.is_empty() {
            out.push_str("&#160;");
        } else {
            out.push_str(content);
        }
    }

    fn close(&mut self, out: &mut String) {
        while !self.levels.is_empty() {
            out.push_str("</li></ul>");
            self.levels.pop();
        }
    }
}

// ---- DOCX -----------------------------------------------------------------

#[derive(Default)]
struct ParagraphProps {
    heading: Option<u8>,
    alignment: Option<&'static str>,
    list_level: Option<u8>,
    page_break_before: bool,
}

#[derive(Default)]
struct RunProps {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    color: Option<String>,
    background: Option<String>,
    size_pt: Option<f32>,
    font: Option<&'static str>,
}

enum ParagraphBlock {
    Html {
        html: String,
        list_level: Option<u8>,
    },
    PageBreak,
}

fn docx_document(input: &[u8], options: &ConversionOptions) -> Result<Rendered, ConvertError> {
    let mut archive = office::package_of(input, "DOCX")?;
    let part = office::read_required_part(&mut archive, "word/document.xml", "DOCX")?;
    let document = office::decode_part(&part, "DOCX")?;
    let rels = read_relationships(&mut archive, "word/_rels/document.xml.rels", "DOCX")?;
    let mut sink = ImageSink::default();
    let mut body = String::new();
    let mut reader = XmlReader::from_str(&document);
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Start(element) if office::local_name(&element.name()) == "body" => break,
            Event::Eof => {
                return Err(ConvertError::OfficeCorrupt {
                    format: "DOCX",
                    message: "the document part has no body".to_owned(),
                })
            }
            _ => {}
        }
    }
    let mut lists = ListState::default();
    docx_blocks(
        &mut reader,
        "body",
        &mut archive,
        &rels,
        "word",
        &mut sink,
        &mut body,
        &mut lists,
    )?;
    lists.close(&mut body);
    if body.trim().is_empty() {
        return Err(ConvertError::OfficeEmptyBody { format: "DOCX" });
    }
    Ok(Rendered {
        body,
        images: sink.images,
        setup: page_setup(options),
    })
}

#[allow(clippy::too_many_arguments)]
fn docx_blocks(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    out: &mut String,
    lists: &mut ListState,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "p" => {
                        let blocks = docx_paragraph(reader, archive, rels, base_dir, sink)?;
                        for block in blocks {
                            match block {
                                ParagraphBlock::Html { html, list_level } => {
                                    if let Some(level) = list_level {
                                        lists.item(out, level, &html);
                                    } else {
                                        lists.close(out);
                                        out.push_str(&html);
                                    }
                                }
                                ParagraphBlock::PageBreak => {
                                    lists.close(out);
                                    out.push_str(PAGE_BREAK);
                                }
                            }
                        }
                    }
                    "tbl" => {
                        lists.close(out);
                        out.push_str(&docx_table(reader, archive, rels, base_dir, sink)?);
                    }
                    "del" | "moveFrom" => office::skip_element(reader, "DOCX")?,
                    "sdt" | "sdtContent" | "ins" | "customXml" | "smartTag" => {
                        docx_blocks(reader, &name, archive, rels, base_dir, sink, out, lists)?;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn docx_paragraph(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
) -> Result<Vec<ParagraphBlock>, ConvertError> {
    let mut props = ParagraphProps::default();
    let mut segments: Vec<String> = vec![String::new()];
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "p" => break,
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "pPr" => docx_paragraph_properties(reader, &mut props)?,
                    "r" => docx_run(reader, archive, rels, base_dir, sink, &mut segments)?,
                    "hyperlink" | "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple"
                    | "customXml" => {
                        docx_inline_container(
                            reader,
                            &name,
                            archive,
                            rels,
                            base_dir,
                            sink,
                            &mut segments,
                        )?;
                    }
                    "del" | "moveFrom" => office::skip_element(reader, "DOCX")?,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let mut blocks = Vec::new();
    if props.page_break_before {
        blocks.push(ParagraphBlock::PageBreak);
    }
    let total = segments.len();
    for (index, segment) in segments.into_iter().enumerate() {
        if index > 0 {
            blocks.push(ParagraphBlock::PageBreak);
        }
        if segment.is_empty() && total > 1 {
            continue;
        }
        if let Some(level) = props.heading {
            let level = level.clamp(1, 6);
            let style = props
                .alignment
                .map(|alignment| format!(" style=\"text-align:{alignment}\""))
                .unwrap_or_default();
            let content = if segment.is_empty() {
                "&#160;".to_owned()
            } else {
                segment
            };
            blocks.push(ParagraphBlock::Html {
                html: format!("<h{level}{style}>{content}</h{level}>"),
                list_level: None,
            });
        } else if let Some(level) = props.list_level {
            blocks.push(ParagraphBlock::Html {
                html: segment,
                list_level: Some(level),
            });
        } else {
            let style = props
                .alignment
                .map(|alignment| format!(" style=\"text-align:{alignment}\""))
                .unwrap_or_default();
            let content = if segment.is_empty() {
                "&#160;".to_owned()
            } else {
                segment
            };
            blocks.push(ParagraphBlock::Html {
                html: format!("<p{style}>{content}</p>"),
                list_level: None,
            });
        }
    }
    if blocks.is_empty() {
        blocks.push(ParagraphBlock::Html {
            html: "<p>&#160;</p>".to_owned(),
            list_level: None,
        });
    }
    Ok(blocks)
}

fn docx_paragraph_properties(
    reader: &mut XmlReader<&[u8]>,
    props: &mut ParagraphProps,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "pPr" => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "pStyle" => {
                        props.heading = office::heading_level(&office::attribute(&element, "val"));
                        office::skip_element(reader, "DOCX")?;
                    }
                    "jc" => {
                        props.alignment = alignment(&office::attribute(&element, "val"));
                        office::skip_element(reader, "DOCX")?;
                    }
                    "numPr" => props.list_level = docx_numbering(reader)?,
                    "pageBreakBefore" => {
                        props.page_break_before = on_off(&element, true);
                        office::skip_element(reader, "DOCX")?;
                    }
                    "outlineLvl" => {
                        if props.heading.is_none() {
                            props.heading = office::attribute(&element, "val")
                                .and_then(|value| value.parse::<u8>().ok())
                                .map(|level| level.saturating_add(1).min(9));
                        }
                        office::skip_element(reader, "DOCX")?;
                    }
                    _ => office::skip_element(reader, "DOCX")?,
                }
            }
            Event::Empty(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "pStyle" => {
                        props.heading = office::heading_level(&office::attribute(&element, "val"))
                    }
                    "jc" => props.alignment = alignment(&office::attribute(&element, "val")),
                    "numPr" => props.list_level = Some(1),
                    "pageBreakBefore" => props.page_break_before = on_off(&element, true),
                    "outlineLvl" if props.heading.is_none() => {
                        props.heading = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<u8>().ok())
                            .map(|level| level.saturating_add(1).min(9));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn docx_numbering(reader: &mut XmlReader<&[u8]>) -> Result<Option<u8>, ConvertError> {
    let mut level = 1_u8;
    let mut num_id: Option<String> = None;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "numPr" => break,
            Event::Start(element) | Event::Empty(element) => {
                match office::local_name(&element.name()) {
                    "ilvl" => {
                        if let Some(value) = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<u8>().ok())
                        {
                            level = value.saturating_add(1);
                        }
                    }
                    "numId" => num_id = office::attribute(&element, "val"),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if num_id.as_deref() == Some("0") {
        Ok(None)
    } else {
        Ok(Some(level))
    }
}

#[allow(clippy::too_many_arguments)]
fn docx_inline_container(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    segments: &mut Vec<String>,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "r" => docx_run(reader, archive, rels, base_dir, sink, segments)?,
                    "hyperlink" | "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple"
                    | "customXml" => {
                        docx_inline_container(
                            reader, &name, archive, rels, base_dir, sink, segments,
                        )?;
                    }
                    "del" | "moveFrom" => office::skip_element(reader, "DOCX")?,
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn docx_run(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    segments: &mut Vec<String>,
) -> Result<(), ConvertError> {
    let mut props = RunProps::default();
    let mut content = String::new();
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "r" => break,
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "rPr" => docx_run_properties(reader, &mut props)?,
                    "t" => {
                        let text = office::element_text(reader, "t", "DOCX")?;
                        content.push_str(&escape_xml(&text));
                    }
                    "drawing" => {
                        if let Some(html) = docx_drawing(reader, archive, rels, base_dir, sink)? {
                            content.push_str(&html);
                        }
                    }
                    "pict" => {
                        if let Some(html) = docx_pict(reader, archive, rels, base_dir, sink)? {
                            content.push_str(&html);
                        }
                    }
                    _ => office::skip_element(reader, "DOCX")?,
                }
            }
            Event::Empty(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "tab" => content.push_str("&#160;&#160;&#160;&#160;"),
                    "br" => {
                        if office::attribute(&element, "type").as_deref() == Some("page") {
                            flush_run(&mut content, &props, segments);
                            segments.push(String::new());
                        } else {
                            content.push_str("<br/>");
                        }
                    }
                    "cr" => content.push_str("<br/>"),
                    "noBreakHyphen" => content.push('-'),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    flush_run(&mut content, &props, segments);
    Ok(())
}

fn flush_run(content: &mut String, props: &RunProps, segments: &mut [String]) {
    if content.is_empty() {
        return;
    }
    let wrapped = wrap_run(content, props);
    if let Some(last) = segments.last_mut() {
        last.push_str(&wrapped);
    }
    content.clear();
}

fn wrap_run(content: &str, props: &RunProps) -> String {
    let mut html = content.to_owned();
    if props.strike {
        html = format!("<s>{html}</s>");
    }
    if props.underline {
        html = format!("<u>{html}</u>");
    }
    if props.italic {
        html = format!("<i>{html}</i>");
    }
    if props.bold {
        html = format!("<b>{html}</b>");
    }
    let mut style = String::new();
    if let Some(color) = &props.color {
        style.push_str(&format!("color:{color};"));
    }
    if let Some(background) = &props.background {
        style.push_str(&format!("background:{background};"));
    }
    if let Some(size) = props.size_pt {
        style.push_str(&format!("font-size:{size}pt;"));
    }
    if let Some(font) = props.font {
        style.push_str(&format!("font-family:'{font}','Droid Sans Fallback';"));
    }
    if !style.is_empty() {
        html = format!("<span style=\"{style}\">{html}</span>");
    }
    html
}

fn docx_run_properties(
    reader: &mut XmlReader<&[u8]>,
    props: &mut RunProps,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "rPr" => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "b" => props.bold = on_off(&element, true),
                    "i" => props.italic = on_off(&element, true),
                    "u" => props.underline = on_off(&element, true),
                    "strike" | "dstrike" => props.strike = on_off(&element, true),
                    "color" => {
                        props.color = office::attribute(&element, "val")
                            .as_deref()
                            .and_then(parse_hex_color)
                    }
                    "shd" => {
                        props.background = office::attribute(&element, "fill")
                            .as_deref()
                            .and_then(parse_hex_color)
                    }
                    "sz" => {
                        props.size_pt = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<f32>().ok())
                            .map(|value| value / 2.0)
                    }
                    "rFonts" => {
                        props.font = office::attribute(&element, "ascii")
                            .or_else(|| office::attribute(&element, "hAnsi"))
                            .map(|name| map_font_family(&name))
                    }
                    "highlight" => {
                        props.background = office::attribute(&element, "val")
                            .as_deref()
                            .and_then(highlight_color)
                    }
                    _ => {}
                }
                office::skip_element(reader, "DOCX")?;
            }
            Event::Empty(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "b" => props.bold = on_off(&element, true),
                    "i" => props.italic = on_off(&element, true),
                    "u" => props.underline = on_off(&element, true),
                    "strike" | "dstrike" => props.strike = on_off(&element, true),
                    "color" => {
                        props.color = office::attribute(&element, "val")
                            .as_deref()
                            .and_then(parse_hex_color)
                    }
                    "shd" => {
                        props.background = office::attribute(&element, "fill")
                            .as_deref()
                            .and_then(parse_hex_color)
                    }
                    "sz" => {
                        props.size_pt = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<f32>().ok())
                            .map(|value| value / 2.0)
                    }
                    "rFonts" => {
                        props.font = office::attribute(&element, "ascii")
                            .or_else(|| office::attribute(&element, "hAnsi"))
                            .map(|name| map_font_family(&name))
                    }
                    "highlight" => {
                        props.background = office::attribute(&element, "val")
                            .as_deref()
                            .and_then(highlight_color)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn inspect_drawing_element(
    element: &BytesStart<'_>,
    extent: &mut Option<(f64, f64)>,
    embed: &mut Option<String>,
    alt: &mut String,
) {
    match office::local_name(&element.name()) {
        "extent" => {
            if let (Some(cx), Some(cy)) = (
                office::attribute(element, "cx"),
                office::attribute(element, "cy"),
            ) {
                if let (Ok(cx), Ok(cy)) = (cx.parse::<f64>(), cy.parse::<f64>()) {
                    *extent = Some((cx / EMU_PER_PX, cy / EMU_PER_PX));
                }
            }
        }
        "docPr" => {
            if let Some(value) =
                office::attribute(element, "descr").or_else(|| office::attribute(element, "name"))
            {
                if !value.is_empty() {
                    *alt = value;
                }
            }
        }
        "blip" => {
            if let Some(id) = office::attribute(element, "embed") {
                *embed = Some(id);
            }
        }
        _ => {}
    }
}

fn docx_drawing(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
) -> Result<Option<String>, ConvertError> {
    let mut extent = None;
    let mut embed = None;
    let mut alt = String::new();
    let mut depth = 1_usize;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => break,
            Event::Start(element) => {
                depth += 1;
                inspect_drawing_element(&element, &mut extent, &mut embed, &mut alt);
            }
            Event::Empty(element) => {
                inspect_drawing_element(&element, &mut extent, &mut embed, &mut alt)
            }
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(rel_id) = embed else {
        return Ok(None);
    };
    add_image(archive, base_dir, rels, &rel_id, extent, &alt, sink, "DOCX")
}

fn docx_pict(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
) -> Result<Option<String>, ConvertError> {
    let mut extent = None;
    let mut embed = None;
    let mut depth = 1_usize;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => break,
            Event::Start(element) => {
                depth += 1;
                inspect_pict_element(&element, &mut extent, &mut embed);
            }
            Event::Empty(element) => inspect_pict_element(&element, &mut extent, &mut embed),
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(rel_id) = embed else {
        return Ok(None);
    };
    add_image(archive, base_dir, rels, &rel_id, extent, "", sink, "DOCX")
}

fn inspect_pict_element(
    element: &BytesStart<'_>,
    extent: &mut Option<(f64, f64)>,
    embed: &mut Option<String>,
) {
    match office::local_name(&element.name()) {
        "imagedata" => {
            if let Some(id) = office::relationship_id(element) {
                *embed = Some(id);
            }
        }
        "shape" => {
            if let Some(style) = office::attribute(element, "style") {
                *extent = parse_vml_style(&style);
            }
        }
        _ => {}
    }
}

fn docx_table(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
) -> Result<String, ConvertError> {
    let mut html = String::from("<table>");
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "tbl" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "tr" => {
                    html.push_str("<tr>");
                    docx_row(reader, archive, rels, base_dir, sink, &mut html)?;
                    html.push_str("</tr>");
                }
                "tblPr" | "tblGrid" | "tblPrEx" => office::skip_element(reader, "DOCX")?,
                _ => {}
            },
            _ => {}
        }
    }
    html.push_str("</table>");
    Ok(html)
}

fn docx_row(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    html: &mut String,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "tr" => return Ok(()),
            Event::Start(element) => match office::local_name(&element.name()) {
                "tc" => {
                    let (cell, colspan) = docx_cell(reader, archive, rels, base_dir, sink)?;
                    if colspan > 1 {
                        html.push_str(&format!("<td colspan=\"{colspan}\">{cell}</td>"));
                    } else {
                        html.push_str(&format!("<td>{cell}</td>"));
                    }
                }
                "trPr" | "tblPrEx" => office::skip_element(reader, "DOCX")?,
                _ => {}
            },
            _ => {}
        }
    }
}

fn docx_cell(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
) -> Result<(String, u32), ConvertError> {
    let mut html = String::new();
    let mut colspan = 1_u32;
    let mut vertical_continue = false;
    let mut lists = ListState::default();
    docx_cell_blocks(
        reader,
        "tc",
        archive,
        rels,
        base_dir,
        sink,
        &mut html,
        &mut lists,
        &mut colspan,
        &mut vertical_continue,
    )?;
    lists.close(&mut html);
    if vertical_continue {
        return Ok((String::new(), colspan));
    }
    Ok((html, colspan))
}

#[allow(clippy::too_many_arguments)]
fn docx_cell_blocks(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    html: &mut String,
    lists: &mut ListState,
    colspan: &mut u32,
    vertical_continue: &mut bool,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "tcPr" => docx_cell_properties(reader, colspan, vertical_continue)?,
                    "p" => {
                        let blocks = docx_paragraph(reader, archive, rels, base_dir, sink)?;
                        for block in blocks {
                            match block {
                                ParagraphBlock::Html {
                                    html: block_html,
                                    list_level,
                                } => {
                                    if let Some(level) = list_level {
                                        lists.item(html, level, &block_html);
                                    } else {
                                        lists.close(html);
                                        html.push_str(&block_html);
                                    }
                                }
                                ParagraphBlock::PageBreak => {
                                    lists.close(html);
                                    html.push_str(PAGE_BREAK);
                                }
                            }
                        }
                    }
                    "tbl" => {
                        lists.close(html);
                        html.push_str(&docx_table(reader, archive, rels, base_dir, sink)?);
                    }
                    "del" | "moveFrom" => office::skip_element(reader, "DOCX")?,
                    "sdt" | "sdtContent" | "ins" | "customXml" | "smartTag" => {
                        docx_cell_blocks(
                            reader,
                            &name,
                            archive,
                            rels,
                            base_dir,
                            sink,
                            html,
                            lists,
                            colspan,
                            vertical_continue,
                        )?;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn docx_cell_properties(
    reader: &mut XmlReader<&[u8]>,
    colspan: &mut u32,
    vertical_continue: &mut bool,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("DOCX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "tcPr" => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "gridSpan" => {
                        *colspan = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<u32>().ok())
                            .unwrap_or(1)
                            .max(1);
                    }
                    "vMerge" => {
                        let value = office::attribute(&element, "val");
                        *vertical_continue = value.as_deref() != Some("restart");
                    }
                    _ => {}
                }
                office::skip_element(reader, "DOCX")?;
            }
            Event::Empty(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "gridSpan" => {
                        *colspan = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<u32>().ok())
                            .unwrap_or(1)
                            .max(1);
                    }
                    "vMerge" => {
                        let value = office::attribute(&element, "val");
                        *vertical_continue = value.as_deref() != Some("restart");
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

// ---- PPTX -----------------------------------------------------------------

#[derive(Default)]
struct SlideParagraphProps {
    alignment: Option<&'static str>,
    level: u8,
    bullet: bool,
}

struct SlideItem {
    html: String,
    position: Option<(f64, f64, f64, f64)>,
}

/// The coordinate mapping of a `p:grpSp` group: child shapes are placed in
/// the group's child coordinate space and mapped onto the slide by `off`/`ext`
/// relative to `chOff`/`chExt`.
#[derive(Clone, Copy)]
struct GroupTransform {
    off_x: f64,
    off_y: f64,
    ch_off_x: f64,
    ch_off_y: f64,
    scale_x: f64,
    scale_y: f64,
}

impl GroupTransform {
    fn apply(self, (x, y, width, height): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        (
            self.off_x + (x - self.ch_off_x) * self.scale_x,
            self.off_y + (y - self.ch_off_y) * self.scale_y,
            width * self.scale_x,
            height * self.scale_y,
        )
    }
}

fn odt_document(input: &[u8], options: &ConversionOptions) -> Result<Rendered, ConvertError> {
    let blocks = office::odt_blocks_of(input)?;
    let mut body = String::new();
    let mut lists = ListState::default();
    render_office_blocks(&blocks, &mut body, &mut lists);
    lists.close(&mut body);
    if body.trim().is_empty() {
        return Err(ConvertError::OfficeEmptyBody { format: "ODT" });
    }
    Ok(Rendered {
        body,
        images: BTreeMap::new(),
        setup: page_setup(options),
    })
}

fn odp_document(input: &[u8], options: &ConversionOptions) -> Result<Rendered, ConvertError> {
    let pages = office::odp_pages_of(input)?;
    let mut body = String::new();
    let mut rendered_pages = 0_usize;
    for blocks in &pages {
        if blocks.is_empty() {
            continue;
        }
        if rendered_pages > 0 {
            body.push_str(PAGE_BREAK);
        }
        let mut lists = ListState::default();
        render_office_blocks(blocks, &mut body, &mut lists);
        lists.close(&mut body);
        rendered_pages += 1;
    }
    if rendered_pages == 0 {
        return Err(ConvertError::OfficeEmptyBody { format: "ODP" });
    }
    Ok(Rendered {
        body,
        images: BTreeMap::new(),
        setup: page_setup(options),
    })
}

fn render_office_blocks(blocks: &[office::Block], out: &mut String, lists: &mut ListState) {
    for block in blocks {
        match block {
            office::Block::Heading { level, text } => {
                lists.close(out);
                let level = (*level).clamp(1, 6);
                out.push_str(&format!("<h{level}>{}</h{level}>", escape_xml(text)));
            }
            office::Block::Paragraph(text) => {
                lists.close(out);
                out.push_str(&format!("<p>{}</p>", escape_xml(text)));
            }
            office::Block::ListItem { level, text } => {
                lists.item(out, *level, &escape_xml(text));
            }
            office::Block::Table(rows) => {
                lists.close(out);
                out.push_str(&office_table_html(rows));
            }
        }
    }
}

fn office_table_html(rows: &[Vec<String>]) -> String {
    let mut html = String::from("<table>");
    for (index, row) in rows.iter().enumerate() {
        html.push_str("<tr>");
        for cell in row {
            let tag = if index == 0 && rows.len() > 1 {
                "th"
            } else {
                "td"
            };
            html.push_str(&format!("<{tag}>{}</{tag}>", escape_xml(cell)));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table>");
    html
}

fn pptx_document(input: &[u8]) -> Result<Rendered, ConvertError> {
    let mut archive = office::package_of(input, "PPTX")?;
    let presentation = office::read_required_part(&mut archive, "ppt/presentation.xml", "PPTX")?;
    let presentation = office::decode_part(&presentation, "PPTX")?;
    let relationships = office::read_part(&mut archive, "ppt/_rels/presentation.xml.rels", "PPTX")?
        .map(|bytes| office::decode_part(&bytes, "PPTX"))
        .transpose()?;
    let order = office::slide_order(&presentation, relationships.as_deref())?;
    let (slide_width_mm, slide_height_mm) = slide_dimensions(&presentation);
    let slide_width_px = slide_width_mm as f64 * 96.0 / 25.4;
    let slide_height_px = slide_height_mm as f64 * 96.0 / 25.4;
    let mut sink = ImageSink::default();
    let mut body = String::new();
    let mut rendered_slides = 0_usize;
    for part in &order {
        let Some(bytes) = office::read_part(&mut archive, part, "PPTX")? else {
            continue;
        };
        let slide = office::decode_part(&bytes, "PPTX")?;
        let base_dir = part
            .rsplit_once('/')
            .map(|(directory, _)| directory)
            .unwrap_or("ppt/slides");
        let rels = read_relationships(&mut archive, &rels_path_for(part), "PPTX")?;
        let slide_html = pptx_slide(
            &slide,
            &mut archive,
            &rels,
            base_dir,
            &mut sink,
            slide_width_px,
            slide_height_px,
        )?;
        if rendered_slides > 0 {
            body.push_str(PAGE_BREAK);
        }
        body.push_str(&slide_html);
        rendered_slides += 1;
    }
    if rendered_slides == 0 {
        return Err(ConvertError::OfficeEmptyBody { format: "PPTX" });
    }
    Ok(Rendered {
        body,
        images: sink.images,
        setup: PageSetup {
            width_mm: slide_width_mm,
            height_mm: slide_height_mm,
            margin_mm: 0.0,
        },
    })
}

fn slide_dimensions(presentation: &str) -> (f32, f32) {
    let mut reader = XmlReader::from_str(presentation);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) | Ok(Event::Empty(element))
                if office::local_name(&element.name()) == "sldSz" =>
            {
                let cx =
                    office::attribute(&element, "cx").and_then(|value| value.parse::<f64>().ok());
                let cy =
                    office::attribute(&element, "cy").and_then(|value| value.parse::<f64>().ok());
                if let (Some(cx), Some(cy)) = (cx, cy) {
                    if cx > 0.0 && cy > 0.0 {
                        return ((cx / EMU_PER_MM) as f32, (cy / EMU_PER_MM) as f32);
                    }
                }
                break;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    (254.0, 190.5)
}

fn pptx_slide(
    slide: &str,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    slide_width_px: f64,
    slide_height_px: f64,
) -> Result<String, ConvertError> {
    let mut reader = XmlReader::from_str(slide);
    let mut items = Vec::new();
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::Start(element) if office::local_name(&element.name()) == "spTree" => {
                pptx_shapes(
                    &mut reader,
                    "spTree",
                    archive,
                    rels,
                    base_dir,
                    sink,
                    &mut items,
                )?;
            }
            _ => {}
        }
    }
    if items.is_empty() {
        return Ok("<div style=\"padding:45px;\"><p>&#160;</p></div>".to_owned());
    }
    if items.iter().any(|item| item.position.is_some()) {
        // A placeholder without its own `a:xfrm` inherits its box from the
        // slide layout; without reading the layout, fold it into the nearest
        // positioned box so the slide still lays out on one page.
        let mut merged: Vec<SlideItem> = Vec::new();
        let mut pending = String::new();
        for mut item in items {
            if item.position.is_some() {
                if !pending.is_empty() {
                    let mut html = std::mem::take(&mut pending);
                    html.push_str(&item.html);
                    item.html = html;
                }
                merged.push(item);
            } else if let Some(last) = merged.last_mut() {
                last.html.push_str(&item.html);
            } else {
                pending.push_str(&item.html);
            }
        }
        let mut html = format!(
            "<div style=\"position:relative;width:{slide_width_px:.2}px;height:{slide_height_px:.2}px;\">"
        );
        for item in merged {
            let (x, y, width, height) = item.position.expect("merged items are positioned");
            html.push_str(&format!(
                "<div style=\"position:absolute;left:{x:.2}px;top:{y:.2}px;width:{width:.2}px;height:{height:.2}px;\">{}</div>",
                item.html
            ));
        }
        html.push_str("</div>");
        Ok(html)
    } else {
        let mut html = String::from("<div style=\"padding:45px;\">");
        for item in items {
            html.push_str(&item.html);
        }
        html.push_str("</div>");
        Ok(html)
    }
}

#[allow(clippy::too_many_arguments)]
fn pptx_shapes(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    items: &mut Vec<SlideItem>,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "sp" => {
                        if let Some(item) = pptx_shape(reader)? {
                            items.push(item);
                        }
                    }
                    "graphicFrame" => {
                        if let Some(item) = pptx_graphic_frame(reader)? {
                            items.push(item);
                        }
                    }
                    "pic" => {
                        if let Some(item) = pptx_picture(reader, archive, rels, base_dir, sink)? {
                            items.push(item);
                        }
                    }
                    "grpSp" => pptx_group(reader, archive, rels, base_dir, sink, items)?,
                    "cxnSp" | "nvGrpSpPr" | "grpSpPr" | "extLst" | "AlternateContent" => {
                        office::skip_element(reader, "PPTX")?
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn pptx_group(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
    items: &mut Vec<SlideItem>,
) -> Result<(), ConvertError> {
    let mut transform = None;
    let mut children = Vec::new();
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "grpSp" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "grpSpPr" => transform = pptx_group_xfrm(reader)?,
                "sp" => {
                    if let Some(item) = pptx_shape(reader)? {
                        children.push(item);
                    }
                }
                "graphicFrame" => {
                    if let Some(item) = pptx_graphic_frame(reader)? {
                        children.push(item);
                    }
                }
                "pic" => {
                    if let Some(item) = pptx_picture(reader, archive, rels, base_dir, sink)? {
                        children.push(item);
                    }
                }
                "grpSp" => pptx_group(reader, archive, rels, base_dir, sink, &mut children)?,
                _ => office::skip_element(reader, "PPTX")?,
            },
            Event::Empty(_) => {}
            _ => {}
        }
    }
    if let Some(transform) = transform {
        for child in &mut children {
            if let Some(position) = child.position {
                child.position = Some(transform.apply(position));
            }
        }
    }
    items.extend(children);
    Ok(())
}

fn pptx_group_xfrm(reader: &mut XmlReader<&[u8]>) -> Result<Option<GroupTransform>, ConvertError> {
    let mut off = None;
    let mut ext = None;
    let mut ch_off = None;
    let mut ch_ext = None;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "grpSpPr" => break,
            Event::Start(element) | Event::Empty(element) => {
                let pair = |element: &BytesStart<'_>, first: &str, second: &str| {
                    let a = office::attribute(element, first)?;
                    let b = office::attribute(element, second)?;
                    let a = a.parse::<f64>().ok()?;
                    let b = b.parse::<f64>().ok()?;
                    Some((a / EMU_PER_PX, b / EMU_PER_PX))
                };
                match office::local_name(&element.name()) {
                    "off" => off = pair(&element, "x", "y"),
                    "ext" => ext = pair(&element, "cx", "cy"),
                    "chOff" => ch_off = pair(&element, "x", "y"),
                    "chExt" => ch_ext = pair(&element, "cx", "cy"),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(match (off, ext, ch_off, ch_ext) {
        (
            Some((off_x, off_y)),
            Some((ext_x, ext_y)),
            Some((ch_off_x, ch_off_y)),
            Some((ch_ext_x, ch_ext_y)),
        ) => {
            let scale_x = if ch_ext_x > 0.0 {
                ext_x / ch_ext_x
            } else {
                1.0
            };
            let scale_y = if ch_ext_y > 0.0 {
                ext_y / ch_ext_y
            } else {
                1.0
            };
            Some(GroupTransform {
                off_x,
                off_y,
                ch_off_x,
                ch_off_y,
                scale_x,
                scale_y,
            })
        }
        _ => None,
    })
}

fn pptx_shape(reader: &mut XmlReader<&[u8]>) -> Result<Option<SlideItem>, ConvertError> {
    let mut html = String::new();
    let mut position = None;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "sp" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "spPr" => position = pptx_xfrm(reader, "spPr")?,
                "txBody" => pptx_text_body(reader, &mut html)?,
                _ => office::skip_element(reader, "PPTX")?,
            },
            _ => {}
        }
    }
    if html.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(SlideItem { html, position }))
    }
}

/// Reads `a:off` and `a:ext` out of an `a:xfrm` (or a `p:spPr` that contains
/// one) and returns the box in CSS pixels.
fn pptx_xfrm(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
) -> Result<Option<(f64, f64, f64, f64)>, ConvertError> {
    let mut offset: Option<(f64, f64)> = None;
    let mut extent: Option<(f64, f64)> = None;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == end => break,
            Event::Start(element) | Event::Empty(element) => {
                match office::local_name(&element.name()) {
                    "off" => {
                        if let (Some(x), Some(y)) = (
                            office::attribute(&element, "x"),
                            office::attribute(&element, "y"),
                        ) {
                            if let (Ok(x), Ok(y)) = (x.parse::<f64>(), y.parse::<f64>()) {
                                offset = Some((x / EMU_PER_PX, y / EMU_PER_PX));
                            }
                        }
                    }
                    "ext" => {
                        if let (Some(cx), Some(cy)) = (
                            office::attribute(&element, "cx"),
                            office::attribute(&element, "cy"),
                        ) {
                            if let (Ok(cx), Ok(cy)) = (cx.parse::<f64>(), cy.parse::<f64>()) {
                                extent = Some((cx / EMU_PER_PX, cy / EMU_PER_PX));
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(match (offset, extent) {
        (Some((x, y)), Some((width, height))) => Some((x, y, width, height)),
        _ => None,
    })
}

fn pptx_text_body(reader: &mut XmlReader<&[u8]>, out: &mut String) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "txBody" => return Ok(()),
            Event::Start(element) => match office::local_name(&element.name()) {
                "p" => out.push_str(&pptx_paragraph(reader)?),
                "bodyPr" | "lstStyle" => office::skip_element(reader, "PPTX")?,
                _ => {}
            },
            _ => {}
        }
    }
}

fn pptx_paragraph(reader: &mut XmlReader<&[u8]>) -> Result<String, ConvertError> {
    let mut props = SlideParagraphProps::default();
    let mut content = String::new();
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "p" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "pPr" => pptx_paragraph_properties(reader, &mut props)?,
                "r" => pptx_run(reader, &mut content)?,
                "fld" => pptx_field(reader, &mut content)?,
                "br" => content.push_str("<br/>"),
                "endParaRPr" => office::skip_element(reader, "PPTX")?,
                _ => office::skip_element(reader, "PPTX")?,
            },
            Event::Empty(element) if office::local_name(&element.name()) == "br" => {
                content.push_str("<br/>");
            }
            _ => {}
        }
    }
    let mut style = String::new();
    if let Some(alignment) = props.alignment {
        style.push_str(&format!("text-align:{alignment};"));
    }
    if props.level > 0 || props.bullet {
        let indent = 18 + u32::from(props.level) * 18;
        style.push_str(&format!("margin-left:{indent}pt;"));
        if content.is_empty() {
            content.push_str("&#160;");
        } else {
            content.insert_str(0, "•&#160;");
        }
    }
    if content.is_empty() {
        content.push_str("&#160;");
    }
    if style.is_empty() {
        Ok(format!("<p>{content}</p>"))
    } else {
        Ok(format!("<p style=\"{style}\">{content}</p>"))
    }
}

fn pptx_paragraph_properties(
    reader: &mut XmlReader<&[u8]>,
    props: &mut SlideParagraphProps,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "pPr" => return Ok(()),
            Event::Start(element) => {
                apply_slide_paragraph_property(&element, props);
                office::skip_element(reader, "PPTX")?;
            }
            Event::Empty(element) => apply_slide_paragraph_property(&element, props),
            _ => {}
        }
    }
}

fn apply_slide_paragraph_property(element: &BytesStart<'_>, props: &mut SlideParagraphProps) {
    match office::local_name(&element.name()) {
        "algn" => props.alignment = slide_alignment(&office::attribute(element, "val")),
        "lvl" => {
            props.level = office::attribute(element, "val")
                .and_then(|value| value.parse::<u8>().ok())
                .unwrap_or(0)
        }
        "buChar" | "buAutoNum" => props.bullet = true,
        "buNone" => props.bullet = false,
        _ => {}
    }
}

fn pptx_run(reader: &mut XmlReader<&[u8]>, content: &mut String) -> Result<(), ConvertError> {
    let mut props = RunProps::default();
    let mut text = String::new();
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "r" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "rPr" => pptx_run_properties(reader, &mut props)?,
                "t" => {
                    let value = office::element_text(reader, "t", "PPTX")?;
                    text.push_str(&escape_xml(&value));
                }
                _ => office::skip_element(reader, "PPTX")?,
            },
            Event::Empty(element) if office::local_name(&element.name()) == "br" => {
                text.push_str("<br/>");
            }
            _ => {}
        }
    }
    if !text.is_empty() {
        content.push_str(&wrap_run(&text, &props));
    }
    Ok(())
}

fn pptx_field(reader: &mut XmlReader<&[u8]>, content: &mut String) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "fld" => return Ok(()),
            Event::Start(element) => {
                if office::local_name(&element.name()) == "t" {
                    let value = office::element_text(reader, "t", "PPTX")?;
                    content.push_str(&escape_xml(&value));
                } else {
                    office::skip_element(reader, "PPTX")?;
                }
            }
            _ => {}
        }
    }
}

fn pptx_run_properties(
    reader: &mut XmlReader<&[u8]>,
    props: &mut RunProps,
) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "rPr" => return Ok(()),
            Event::Start(element) => {
                let name = office::local_name(&element.name()).to_owned();
                if name == "solidFill" {
                    props.color = pptx_solid_fill(reader)?;
                    continue;
                }
                match name.as_str() {
                    "b" => props.bold = on_off(&element, true),
                    "i" => props.italic = on_off(&element, true),
                    "u" => props.underline = on_off(&element, true),
                    "strike" => props.strike = on_off(&element, true),
                    "sz" => {
                        props.size_pt = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<f32>().ok())
                            .map(|value| value / 100.0)
                    }
                    "latin" => {
                        props.font = office::attribute(&element, "typeface")
                            .map(|name| map_font_family(&name))
                    }
                    _ => {}
                }
                office::skip_element(reader, "PPTX")?;
            }
            Event::Empty(element) => {
                let name = office::local_name(&element.name()).to_owned();
                match name.as_str() {
                    "b" => props.bold = on_off(&element, true),
                    "i" => props.italic = on_off(&element, true),
                    "u" => props.underline = on_off(&element, true),
                    "strike" => props.strike = on_off(&element, true),
                    "sz" => {
                        props.size_pt = office::attribute(&element, "val")
                            .and_then(|value| value.parse::<f32>().ok())
                            .map(|value| value / 100.0)
                    }
                    "latin" => {
                        props.font = office::attribute(&element, "typeface")
                            .map(|name| map_font_family(&name))
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

fn pptx_solid_fill(reader: &mut XmlReader<&[u8]>) -> Result<Option<String>, ConvertError> {
    let mut color = None;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "solidFill" => break,
            Event::Start(element) | Event::Empty(element) => {
                match office::local_name(&element.name()) {
                    "srgbClr" => {
                        color = office::attribute(&element, "val")
                            .as_deref()
                            .and_then(parse_hex_color)
                    }
                    "schemeClr" => {
                        color = office::attribute(&element, "val")
                            .as_deref()
                            .and_then(scheme_color)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(color)
}

fn pptx_graphic_frame(reader: &mut XmlReader<&[u8]>) -> Result<Option<SlideItem>, ConvertError> {
    let mut html = String::new();
    let mut position = None;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "graphicFrame" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "xfrm" => position = pptx_xfrm(reader, "xfrm")?,
                "tbl" => html.push_str(&pptx_table(reader)?),
                "graphic" | "graphicData" => {}
                _ => office::skip_element(reader, "PPTX")?,
            },
            _ => {}
        }
    }
    if html.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(SlideItem { html, position }))
    }
}

fn pptx_table(reader: &mut XmlReader<&[u8]>) -> Result<String, ConvertError> {
    let mut html = String::from("<table>");
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::End(element) if office::local_name(&element.name()) == "tbl" => break,
            Event::Start(element) => match office::local_name(&element.name()) {
                "tr" => {
                    html.push_str("<tr>");
                    pptx_row(reader, &mut html)?;
                    html.push_str("</tr>");
                }
                "tblPr" | "tblGrid" => office::skip_element(reader, "PPTX")?,
                _ => {}
            },
            _ => {}
        }
    }
    html.push_str("</table>");
    Ok(html)
}

fn pptx_row(reader: &mut XmlReader<&[u8]>, html: &mut String) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "tr" => return Ok(()),
            Event::Start(element) => match office::local_name(&element.name()) {
                "tc" => {
                    html.push_str("<td>");
                    pptx_cell(reader, html)?;
                    html.push_str("</td>");
                }
                "tcPr" => office::skip_element(reader, "PPTX")?,
                _ => {}
            },
            _ => {}
        }
    }
}

fn pptx_cell(reader: &mut XmlReader<&[u8]>, html: &mut String) -> Result<(), ConvertError> {
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => return Ok(()),
            Event::End(element) if office::local_name(&element.name()) == "tc" => return Ok(()),
            Event::Start(element) => match office::local_name(&element.name()) {
                "txBody" => pptx_text_body(reader, html)?,
                "tcPr" => office::skip_element(reader, "PPTX")?,
                _ => {}
            },
            _ => {}
        }
    }
}

fn pptx_picture(
    reader: &mut XmlReader<&[u8]>,
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    rels: &HashMap<String, String>,
    base_dir: &str,
    sink: &mut ImageSink,
) -> Result<Option<SlideItem>, ConvertError> {
    let mut offset: Option<(f64, f64)> = None;
    let mut extent: Option<(f64, f64)> = None;
    let mut embed = None;
    let mut alt = String::new();
    let mut depth = 1_usize;
    loop {
        match reader
            .read_event()
            .map_err(|error| office::xml_error("PPTX", error))?
        {
            Event::Eof => break,
            Event::Start(element) => {
                depth += 1;
                inspect_picture_element(&element, &mut offset, &mut extent, &mut embed, &mut alt);
            }
            Event::Empty(element) => {
                inspect_picture_element(&element, &mut offset, &mut extent, &mut embed, &mut alt)
            }
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(rel_id) = embed else {
        return Ok(None);
    };
    let position = match (offset, extent) {
        (Some((x, y)), Some((width, height))) => Some((x, y, width, height)),
        _ => None,
    };
    let Some(html) = add_image(archive, base_dir, rels, &rel_id, extent, &alt, sink, "PPTX")?
    else {
        return Ok(None);
    };
    Ok(Some(SlideItem { html, position }))
}

fn inspect_picture_element(
    element: &BytesStart<'_>,
    offset: &mut Option<(f64, f64)>,
    extent: &mut Option<(f64, f64)>,
    embed: &mut Option<String>,
    alt: &mut String,
) {
    match office::local_name(&element.name()) {
        "blip" => {
            if let Some(id) = office::attribute(element, "embed") {
                *embed = Some(id);
            }
        }
        "off" => {
            if let (Some(x), Some(y)) = (
                office::attribute(element, "x"),
                office::attribute(element, "y"),
            ) {
                if let (Ok(x), Ok(y)) = (x.parse::<f64>(), y.parse::<f64>()) {
                    *offset = Some((x / EMU_PER_PX, y / EMU_PER_PX));
                }
            }
        }
        "ext" => {
            if let (Some(cx), Some(cy)) = (
                office::attribute(element, "cx"),
                office::attribute(element, "cy"),
            ) {
                if let (Ok(cx), Ok(cy)) = (cx.parse::<f64>(), cy.parse::<f64>()) {
                    *extent = Some((cx / EMU_PER_PX, cy / EMU_PER_PX));
                }
            }
        }
        "cNvPr" => {
            if let Some(value) =
                office::attribute(element, "descr").or_else(|| office::attribute(element, "name"))
            {
                if !value.is_empty() {
                    *alt = value;
                }
            }
        }
        _ => {}
    }
}

// ---- XLSX -----------------------------------------------------------------

fn xlsx_document(input: &[u8], options: &ConversionOptions) -> Result<Rendered, ConvertError> {
    let sheets = office::read_workbook(OfficeKind::Xlsx, input)?;
    let mut body = String::new();
    for (index, sheet) in sheets.iter().enumerate() {
        if index > 0 {
            body.push_str(PAGE_BREAK);
        }
        body.push_str(&format!("<h2>{}</h2>", escape_xml(&sheet.name)));
        body.push_str("<table>");
        for row in &sheet.rows {
            let mut end = row.len();
            while end > 0 && matches!(row[end - 1], Data::Empty) {
                end -= 1;
            }
            if end == 0 {
                continue;
            }
            body.push_str("<tr>");
            for cell in &row[..end] {
                let text = office::cell_text(cell);
                let align = match cell {
                    Data::Int(_) | Data::Float(_) => " style=\"text-align:right\"",
                    _ => "",
                };
                body.push_str(&format!("<td{align}>{}</td>", escape_xml(&text)));
            }
            body.push_str("</tr>");
        }
        body.push_str("</table>");
    }
    Ok(Rendered {
        body,
        images: BTreeMap::new(),
        setup: page_setup(options),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::document::extract_pdf_text;
    use crate::pdf::page_count;

    fn fixture(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join(name);
        std::fs::read(path).unwrap()
    }

    fn site_fixture(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("test")
            .join("resources")
            .join(name);
        std::fs::read(path).unwrap()
    }

    fn convert_to_pdf(name: &str, bytes: &[u8]) -> Vec<u8> {
        let files = convert_bytes(name, bytes, OutputFormat::Pdf).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].name,
            Path::new(name)
                .with_extension("pdf")
                .file_name()
                .map(Path::new)
                .unwrap()
        );
        assert!(files[0].bytes.starts_with(b"%PDF-"));
        files[0].bytes.clone()
    }

    fn decompressed_streams(pdf: &[u8]) -> Vec<Vec<u8>> {
        use std::io::Read;

        let mut streams = Vec::new();
        let mut rest = pdf;
        while let Some(pos) = rest.windows(7).position(|window| window == b"stream\n") {
            let after = &rest[pos + 7..];
            let Some(end) = after
                .windows(10)
                .position(|window| window == b"\nendstream")
            else {
                break;
            };
            let data = &after[..end];
            let mut decoded = Vec::new();
            if flate2::read::ZlibDecoder::new(data)
                .read_to_end(&mut decoded)
                .is_ok()
            {
                streams.push(decoded);
            } else {
                streams.push(data.to_vec());
            }
            rest = &after[end + 10..];
        }
        streams
    }

    fn draws_image(pdf: &[u8], key: &str) -> bool {
        let needle = format!("/HtmlImg_{key} Do");
        decompressed_streams(pdf).iter().any(|stream| {
            stream
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        })
    }

    #[test]
    fn office_html_and_text_render_to_images_and_svg() {
        let docx = fixture("sample-office.docx");
        let jpeg = convert_bytes("report.docx", &docx, OutputFormat::Jpeg).unwrap();
        assert_eq!(jpeg.len(), 1);
        assert_eq!(jpeg[0].name.to_string_lossy(), "report_0.jpg");
        assert!(jpeg[0].bytes.starts_with(&[0xff, 0xd8, 0xff]));

        let svg = convert_bytes("report.docx", &docx, OutputFormat::Svg).unwrap();
        assert_eq!(svg.len(), 1);
        assert!(String::from_utf8_lossy(&svg[0].bytes).contains("<svg"));

        let html = b"<html><body><h1>Hello</h1></body></html>";
        let png = convert_bytes("page.html", html, OutputFormat::Png).unwrap();
        assert!(png[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let html_svg = convert_bytes("page.html", html, OutputFormat::Svg).unwrap();
        assert!(String::from_utf8_lossy(&html_svg[0].bytes).contains("<svg"));

        let text = convert_bytes("note.txt", b"hello", OutputFormat::Png).unwrap();
        assert!(text[0].bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let text_svg = convert_bytes("note.txt", b"hello", OutputFormat::Svg).unwrap();
        assert!(String::from_utf8_lossy(&text_svg[0].bytes).contains("<svg"));
    }

    #[test]
    fn renders_docx_to_pdf_with_headings_lists_and_tables() {
        let pdf = convert_to_pdf("sample-office.docx", &fixture("sample-office.docx"));
        assert_eq!(page_count(&pdf).unwrap(), 1);
        let text = extract_pdf_text(&pdf).unwrap();
        assert!(text.contains("Quarterly report"), "{text}");
        assert!(text.contains("Details"), "{text}");
        assert!(text.contains("Widgets"), "{text}");
        assert!(text.contains("Spanned"), "{text}");
        assert!(
            text.contains("A closing paragraph with an & in it."),
            "{text}"
        );
        assert!(!text.contains("TEXT BOX TEXT"), "{text}");
    }

    #[test]
    fn renders_pptx_to_pdf_in_slide_order() {
        let pdf = convert_to_pdf("sample-office.pptx", &fixture("sample-office.pptx"));
        assert_eq!(page_count(&pdf).unwrap(), 2);
        let text = extract_pdf_text(&pdf).unwrap();
        let first = text.find("Second slide part, first in the deck").unwrap();
        let second = text.find("First slide part, second in the deck").unwrap();
        assert!(first < second, "{text}");
    }

    #[test]
    fn renders_xlsx_to_pdf_with_one_table_per_sheet() {
        let pdf = convert_to_pdf("sample-office.xlsx", &fixture("sample-office.xlsx"));
        assert_eq!(page_count(&pdf).unwrap(), 2);
        let text = extract_pdf_text(&pdf).unwrap();
        assert!(text.contains("Inventory"), "{text}");
        assert!(text.contains("Widgets"), "{text}");
        assert!(text.contains("Notes"), "{text}");
        assert!(text.contains("A note in the second sheet"), "{text}");
    }

    #[test]
    fn renders_the_site_docx_fixture_with_formatting_and_an_image() {
        let pdf = convert_to_pdf("word.docx", &site_fixture("word.docx"));
        let text = extract_pdf_text(&pdf).unwrap();
        assert!(text.contains("This is a heading."), "{text}");
        assert!(text.contains("bold"), "{text}");
        assert!(text.contains("italics"), "{text}");
        assert!(text.contains("strike-through"), "{text}");
        assert!(text.contains("List item 2.1"), "{text}");
        assert!(
            text.contains("less-than (<) and greater-than (>)"),
            "{text}"
        );
        assert!(
            pdf.windows(8).any(|window| window == b"/Subtype"),
            "the embedded image should become an XObject"
        );
        assert!(
            draws_image(&pdf, "img0"),
            "the embedded image should be drawn on a page"
        );
    }

    #[test]
    fn renders_the_site_pptx_fixture_with_its_slide_size() {
        let pdf = convert_to_pdf(
            "chart-and-complex.pptx",
            &site_fixture("chart-and-complex.pptx"),
        );
        assert_eq!(page_count(&pdf).unwrap(), 1);
        let text = extract_pdf_text(&pdf).unwrap();
        assert!(text.contains("This is a title"), "{text}");
        assert!(text.contains("This is key message"), "{text}");
        assert!(text.contains("Key Message"), "{text}");
        assert!(text.contains("Timeline"), "{text}");
        assert!(text.contains("易用性"), "{text}");
    }

    #[test]
    fn pptx_group_transform_maps_child_coordinates() {
        let transform = GroupTransform {
            off_x: 100.0,
            off_y: 50.0,
            ch_off_x: 200.0,
            ch_off_y: 100.0,
            scale_x: 0.5,
            scale_y: 2.0,
        };
        assert_eq!(
            transform.apply((300.0, 150.0, 40.0, 20.0)),
            (150.0, 150.0, 20.0, 40.0)
        );
    }

    #[test]
    fn office_pdf_errors_stay_typed() {
        let encrypted = convert_bytes(
            "secret.docx",
            &fixture("sample-office-encrypted.docx"),
            OutputFormat::Pdf,
        )
        .unwrap_err();
        assert!(
            matches!(encrypted, ConvertError::OfficeEncrypted),
            "{encrypted}"
        );

        let corrupt = convert_bytes(
            "broken.docx",
            &fixture("sample-office-corrupt.docx"),
            OutputFormat::Pdf,
        )
        .unwrap_err();
        assert!(
            matches!(corrupt, ConvertError::OfficeCorrupt { .. }),
            "{corrupt}"
        );
    }

    #[test]
    fn renders_odt_and_odp_to_pdf() {
        let pdf = convert_to_pdf("sample-office.odt", &fixture("sample-office.odt"));
        assert_eq!(page_count(&pdf).unwrap(), 1);
        let text = extract_pdf_text(&pdf).unwrap();
        assert!(text.contains("OpenDocument heading"), "{text}");
        assert!(text.contains("Alpha"), "{text}");
        assert!(text.contains("one"), "{text}");

        let content = r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0">
  <office:body>
    <office:presentation>
      <draw:page draw:name="page1">
        <draw:frame><draw:text-box><text:p>First slide</text:p></draw:text-box></draw:frame>
      </draw:page>
      <draw:page draw:name="page2">
        <draw:frame><draw:text-box><text:p>Second slide</text:p></draw:text-box></draw:frame>
      </draw:page>
    </office:presentation>
  </office:body>
</office:document-content>"#;
        let odp = crate::test_support::zip_with_entries(&[
            (
                "mimetype".to_owned(),
                b"application/vnd.oasis.opendocument.presentation".to_vec(),
            ),
            ("content.xml".to_owned(), content.as_bytes().to_vec()),
        ]);
        let deck = convert_to_pdf("deck.odp", &odp);
        assert_eq!(page_count(&deck).unwrap(), 2);
        let text = extract_pdf_text(&deck).unwrap();
        assert!(text.contains("First slide"), "{text}");
        assert!(text.contains("Second slide"), "{text}");

        let slide = convert_bytes("deck.odp", &odp, OutputFormat::Pptx).unwrap();
        assert_eq!(slide[0].name, Path::new("deck.pptx"));
        assert!(slide[0].bytes.starts_with(b"PK"));
    }

    #[test]
    fn only_rendered_office_formats_claim_the_pdf_target() {
        assert!(supports_extension("docx"));
        assert!(supports_extension("pptx"));
        assert!(supports_extension("xlsx"));
        assert!(supports_extension("odt"));
        assert!(supports_extension("odp"));
        assert!(!supports_extension("ods"));
        assert!(!supports_extension("xls"));
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! HTML and Markdown documents rendered to PDF.
//!
//! Markdown is parsed as CommonMark with the tables, footnotes, strikethrough
//! and task-list extensions GitHub-flavoured Markdown adds, then both inputs
//! go through the same path: `html5ever` reads the markup into a DOM, the DOM
//! is written back out as well-formed XHTML, and `printpdf`'s pure-Rust
//! HTML/CSS layout engine paginates it. Inline styles and `<style>` blocks are
//! kept; scripts, external stylesheets and other resources are dropped, and only
//! data-URL images are embedded because conversion is handed bytes, not a
//! folder, and nothing is fetched at conversion time.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::html_pdf::{
    page_setup, prepare_image, render_html, RenderError, MAX_HTML_BYTES, MAX_IMAGES,
    MAX_IMAGE_BYTES,
};
use crate::options::ConversionOptions;
use crate::shared::{is_html_extension, is_markdown_extension, output_name};
use crate::text::decode_text;
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use printpdf::Base64OrRaw;
use std::collections::BTreeMap;
use std::path::Path;

const CSS_TEMPLATE: &str = r#"
body { margin: 0; font-family: "Liberation Sans", "Droid Sans Fallback", sans-serif; font-size: __BASE__pt; line-height: 1.35; color: #000000; }
h1 { font-size: __H1__pt; margin: 0 0 10pt 0; }
h2 { font-size: __H2__pt; margin: 12pt 0 6pt 0; }
h3 { font-size: __H3__pt; margin: 10pt 0 5pt 0; }
h4 { font-size: __BASE__pt; margin: 8pt 0 4pt 0; }
h5 { font-size: __BASE__pt; margin: 8pt 0 4pt 0; }
h6 { font-size: __BASE__pt; margin: 8pt 0 4pt 0; }
h1, h2, h3, h4, h5, h6 { break-after: avoid; }
p { margin: 0 0 6pt 0; }
center { text-align: center; }
strong, b { font-weight: bold; }
em, i, cite, dfn, var { font-style: italic; }
u { text-decoration: underline; }
s, strike, del { text-decoration: line-through; }
code, kbd, samp, pre { font-family: "Liberation Mono", "Droid Sans Fallback", monospace; }
code, kbd, samp { font-size: __CODE__pt; }
pre { font-size: __CODE__pt; background-color: #f5f5f5; border: 1px solid #dddddd; padding: 6pt; margin: 0 0 8pt 0; white-space: pre-wrap; }
pre code { font-size: __CODE__pt; }
blockquote { margin: 0 0 8pt 0; padding-left: 12pt; border-left: 3pt solid #cccccc; color: #333333; }
a { color: #0563c1; text-decoration: underline; }
table { border-collapse: collapse; width: 100%; margin: 0 0 8pt 0; }
caption { font-weight: bold; margin-bottom: 4pt; }
th, td { border: 1px solid #666666; padding: 3pt; vertical-align: top; }
th { font-weight: bold; background-color: #f0f0f0; }
ul { margin: 0 0 6pt 0; padding-left: 18pt; }
ol { margin: 0 0 6pt 0; padding-left: 18pt; }
li { margin: 0 0 2pt 0; }
dl { margin: 0 0 6pt 0; }
dt { font-weight: bold; }
dd { margin: 0 0 4pt 18pt; }
img { max-width: 100%; }
hr { border: 0; border-top: 1px solid #999999; margin: 8pt 0; }
small { font-size: 0.85em; }
big { font-size: 1.2em; }
sup { font-size: 0.75em; vertical-align: super; }
sub { font-size: 0.75em; vertical-align: sub; }
mark { background-color: #ffff00; }
.page-break, .__page, .epub-section { break-before: page; }
.footnote-definition { font-size: 0.9em; }
"#;

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if !is_html_extension(extension) && !is_markdown_extension(extension) {
        return Err(crate::shared::unsupported(extension, OutputFormat::Pdf));
    }
    if input.len() > MAX_HTML_BYTES {
        return Err(ConvertError::MarkupPdf(
            "the document is too large to render as PDF".to_owned(),
        ));
    }
    let text = decode_text(input)?;
    let markup = if is_markdown_extension(extension) {
        markdown_to_html(&text)
    } else {
        text
    };
    let dom = parse_html(&markup);
    let setup = page_setup(&options);
    let title = document_title(&dom)
        .or_else(|| first_heading(&dom))
        .unwrap_or_else(|| title_from_name(input_name));
    let language = document_language(&dom).unwrap_or_else(|| "en".to_owned());
    let styles = collect_styles(&dom);
    let body_nodes = body_nodes(&dom);
    let mut images = BTreeMap::new();
    let body = {
        let mut context = ImageContext {
            images: &mut images,
            count: 0,
            max_width_px: setup.content_width_px(),
            max_height_px: setup.content_height_px(),
        };
        let mut body = String::new();
        write_nodes(&body_nodes, &mut body, &mut context);
        body
    };
    let font_size = options.pdf_font_size.clamp(
        ConversionOptions::MIN_PDF_FONT_SIZE,
        ConversionOptions::MAX_PDF_FONT_SIZE,
    );
    let html = document_html(&title, &language, font_size, &styles, &body);
    if html.len() > MAX_HTML_BYTES {
        return Err(ConvertError::MarkupPdf(
            "the document is too large to render as PDF".to_owned(),
        ));
    }
    let bytes = render_html(&html, images, setup, &title).map_err(|error| match error {
        RenderError::Failed(message) => ConvertError::MarkupPdf(message),
        RenderError::TooManyPages { pages, max } => ConvertError::PdfTooManyPages { pages, max },
    })?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Pdf.extension()),
        bytes,
    }])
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

fn parse_html(input: &str) -> RcDom {
    parse_document(RcDom::default(), ParseOpts::default()).one(input)
}

fn document_html(
    title: &str,
    language: &str,
    font_size: u32,
    styles: &[String],
    body: &str,
) -> String {
    let mut html = String::with_capacity(body.len() + 4096);
    html.push_str("<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" lang=\"");
    escape_xml_attribute_into(language, &mut html);
    html.push_str("\"><head><title>");
    escape_xml_text_into(title, &mut html);
    html.push_str("</title><style>");
    html.push_str(&default_css(font_size));
    html.push_str("</style>");
    for style in styles {
        html.push_str("<style>");
        escape_xml_text_into(style, &mut html);
        html.push_str("</style>");
    }
    html.push_str("</head><body>");
    html.push_str(body);
    html.push_str("</body></html>");
    html
}

fn default_css(font_size: u32) -> String {
    let base = font_size as f32;
    CSS_TEMPLATE
        .replace("__BASE__", &format!("{base:.1}"))
        .replace("__H1__", &format!("{:.1}", base * 20.0 / 11.0))
        .replace("__H2__", &format!("{:.1}", base * 16.0 / 11.0))
        .replace("__H3__", &format!("{:.1}", base * 13.0 / 11.0))
        .replace("__CODE__", &format!("{:.1}", (base * 0.85).max(7.0)))
}

fn title_from_name(input_name: &str) -> String {
    Path::new(input_name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().trim().to_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "document".to_owned())
}

fn element_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string().to_ascii_lowercase()),
        _ => None,
    }
}

fn attribute(node: &Handle, name: &str) -> Option<String> {
    match &node.data {
        NodeData::Element { attrs, .. } => attrs
            .borrow()
            .iter()
            .find(|attribute| attribute.name.local.to_string().eq_ignore_ascii_case(name))
            .map(|attribute| attribute.value.to_string()),
        _ => None,
    }
}

fn raw_text(node: &Handle) -> String {
    let mut text = String::new();
    for child in node.children.borrow().iter() {
        match &child.data {
            NodeData::Text { contents } => text.push_str(&contents.borrow()),
            _ => text.push_str(&raw_text(child)),
        }
    }
    text
}

fn html_element(dom: &RcDom) -> Option<Handle> {
    dom.document
        .children
        .borrow()
        .iter()
        .find(|node| element_name(node).as_deref() == Some("html"))
        .cloned()
}

fn body_nodes(dom: &RcDom) -> Vec<Handle> {
    let document_children = dom.document.children.borrow();
    let Some(html) = html_element(dom) else {
        return document_children.clone();
    };
    let html_children = html.children.borrow();
    let body = html_children
        .iter()
        .find(|node| element_name(node).as_deref() == Some("body"));
    match body {
        Some(body) => body.children.borrow().clone(),
        None => html_children.clone(),
    }
}

fn document_title(dom: &RcDom) -> Option<String> {
    let html = html_element(dom)?;
    let head = html
        .children
        .borrow()
        .iter()
        .find(|node| element_name(node).as_deref() == Some("head"))
        .cloned()?;
    for child in head.children.borrow().iter() {
        if element_name(child).as_deref() == Some("title") {
            let title = raw_text(child).trim().to_owned();
            if !title.is_empty() {
                return Some(title);
            }
        }
    }
    None
}

fn document_language(dom: &RcDom) -> Option<String> {
    let html = html_element(dom)?;
    let language = attribute(&html, "lang")?;
    let language = language.trim();
    if language.is_empty() {
        None
    } else {
        Some(language.to_owned())
    }
}

fn first_heading(dom: &RcDom) -> Option<String> {
    let nodes = body_nodes(dom);
    for heading in ["h1", "h2", "h3", "h4", "h5", "h6"] {
        if let Some(text) = find_heading(&nodes, heading) {
            return Some(text);
        }
    }
    None
}

fn find_heading(nodes: &[Handle], heading: &str) -> Option<String> {
    for node in nodes {
        if element_name(node).as_deref() == Some(heading) {
            let text = raw_text(node).trim().to_owned();
            if !text.is_empty() {
                return Some(text);
            }
        }
        if let Some(found) = find_heading(&node.children.borrow(), heading) {
            return Some(found);
        }
    }
    None
}

fn collect_styles(dom: &RcDom) -> Vec<String> {
    let mut styles = Vec::new();
    collect_styles_into(&dom.document, &mut styles);
    styles
}

fn collect_styles_into(node: &Handle, styles: &mut Vec<String>) {
    if let Some(name) = element_name(node) {
        if matches!(name.as_str(), "svg" | "math" | "template" | "noscript") {
            return;
        }
        if name == "style" {
            let text = raw_text(node);
            if !text.trim().is_empty() {
                styles.push(text);
            }
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_styles_into(child, styles);
    }
}

struct ImageContext<'a> {
    images: &'a mut BTreeMap<String, Base64OrRaw>,
    count: usize,
    max_width_px: f64,
    max_height_px: f64,
}

fn write_nodes(nodes: &[Handle], out: &mut String, context: &mut ImageContext<'_>) {
    for node in nodes {
        write_node(node, out, context);
    }
}

fn write_children(node: &Handle, out: &mut String, context: &mut ImageContext<'_>) {
    for child in node.children.borrow().iter() {
        write_node(child, out, context);
    }
}

fn write_node(node: &Handle, out: &mut String, context: &mut ImageContext<'_>) {
    match &node.data {
        NodeData::Text { contents } => escape_xml_text_into(&contents.borrow(), out),
        NodeData::Element { .. } => {
            let Some(name) = element_name(node) else {
                return;
            };
            if attribute(node, "hidden").is_some() {
                return;
            }
            match name.as_str() {
                "script" | "style" | "head" | "title" | "template" | "noscript" | "iframe"
                | "canvas" | "audio" | "video" | "object" | "embed" | "source" | "track"
                | "param" | "link" | "meta" | "base" | "button" | "select" | "textarea" | "map"
                | "area" | "svg" | "math" => return,
                "form" | "picture" => {
                    write_children(node, out, context);
                    return;
                }
                "input" => {
                    write_input(node, out);
                    return;
                }
                "img" => {
                    write_image(node, out, context);
                    return;
                }
                "br" | "hr" | "wbr" | "col" => {
                    out.push('<');
                    out.push_str(&name);
                    write_attributes(node, out, &name);
                    out.push_str("/>");
                    return;
                }
                _ => {}
            }
            out.push('<');
            out.push_str(&name);
            write_attributes(node, out, &name);
            out.push('>');
            write_children(node, out, context);
            out.push_str("</");
            out.push_str(&name);
            out.push('>');
        }
        _ => {}
    }
}

fn write_input(node: &Handle, out: &mut String) {
    let input_type = attribute(node, "type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if input_type == "checkbox" {
        let checked = attribute(node, "checked").is_some();
        out.push_str(if checked { "[x] " } else { "[ ] " });
    }
}

fn write_attributes(node: &Handle, out: &mut String, element: &str) {
    let NodeData::Element { attrs, .. } = &node.data else {
        return;
    };
    for attribute in attrs.borrow().iter() {
        let local = attribute.name.local.to_string().to_ascii_lowercase();
        if should_skip_attribute(&local) {
            continue;
        }
        let mut value = attribute.value.to_string();
        if local == "href" && element == "a" {
            let Some(safe) = safe_href(&value) else {
                continue;
            };
            value = safe;
        }
        if local == "style" && value.trim().is_empty() {
            continue;
        }
        write_attribute(out, &local, &value);
    }
}

fn write_attribute(out: &mut String, name: &str, value: &str) {
    out.push(' ');
    out.push_str(name);
    out.push_str("=\"");
    escape_xml_attribute_into(value, out);
    out.push('"');
}

fn should_skip_attribute(name: &str) -> bool {
    name.starts_with("on")
        || matches!(
            name,
            "xmlns"
                | "srcset"
                | "poster"
                | "loading"
                | "decoding"
                | "integrity"
                | "crossorigin"
                | "referrerpolicy"
                | "ping"
                | "download"
                | "target"
                | "rel"
                | "media"
                | "sizes"
                | "nonce"
        )
}

fn safe_href(value: &str) -> Option<String> {
    let cleaned: String = value
        .trim()
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("file:")
    {
        return None;
    }
    Some(cleaned)
}

fn write_image(node: &Handle, out: &mut String, context: &mut ImageContext<'_>) {
    if context.count >= MAX_IMAGES {
        return;
    }
    let Some(src) = attribute(node, "src") else {
        return;
    };
    let src = src.trim();
    if !src
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return;
    }
    let Some(bytes) = decode_data_url(src) else {
        return;
    };
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return;
    }
    let Some((data, natural)) = prepare_image(&bytes) else {
        return;
    };
    let style = attribute(node, "style").unwrap_or_default();
    let attr_width = attribute(node, "width")
        .as_deref()
        .and_then(parse_length_value);
    let attr_height = attribute(node, "height")
        .as_deref()
        .and_then(parse_length_value);
    let style_width = style_length(&style, "width");
    let style_height = style_length(&style, "height");
    let width = style_width.or(attr_width);
    let height = style_height.or(attr_height);
    let (natural_width, natural_height) = natural.unwrap_or((120.0, 90.0));
    if !(natural_width.is_finite() && natural_height.is_finite())
        || natural_width <= 0.0
        || natural_height <= 0.0
    {
        return;
    }
    let (mut width, mut height) = match (width, height) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (width, width * natural_height / natural_width),
        (None, Some(height)) => (height * natural_width / natural_height, height),
        (None, None) => (natural_width, natural_height),
    };
    if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
        return;
    }
    if context.max_width_px > 0.0 && context.max_height_px > 0.0 {
        let scale = (context.max_width_px / width)
            .min(context.max_height_px / height)
            .min(1.0);
        if scale < 1.0 {
            width *= scale;
            height *= scale;
        }
    }
    let key = format!("img{}", context.count);
    context.count += 1;
    context.images.insert(key.clone(), Base64OrRaw::Raw(data));
    let attr_width = width.round().max(1.0) as u64;
    let attr_height = height.round().max(1.0) as u64;
    out.push_str("<img src=\"");
    out.push_str(&key);
    out.push_str("\" width=\"");
    out.push_str(&attr_width.to_string());
    out.push_str("\" height=\"");
    out.push_str(&attr_height.to_string());
    out.push('"');
    if let NodeData::Element { attrs, .. } = &node.data {
        for attribute in attrs.borrow().iter() {
            let local = attribute.name.local.to_string().to_ascii_lowercase();
            if matches!(local.as_str(), "src" | "width" | "height" | "style")
                || should_skip_attribute(&local)
            {
                continue;
            }
            write_attribute(out, &local, attribute.value.as_ref());
        }
    }
    let mut merged_style = style.trim().to_owned();
    if !merged_style.is_empty() && !merged_style.ends_with(';') {
        merged_style.push(';');
    }
    merged_style.push_str(&format!("width:{width:.2}px;height:{height:.2}px;"));
    out.push_str(" style=\"");
    escape_xml_attribute_into(&merged_style, out);
    out.push_str("\"/>");
}

fn decode_data_url(src: &str) -> Option<Vec<u8>> {
    let rest = src
        .get(..5)
        .filter(|prefix| prefix.eq_ignore_ascii_case("data:"))
        .map(|_| &src[5..])?;
    let (metadata, payload) = rest.split_once(',')?;
    if metadata.to_ascii_lowercase().contains(";base64") {
        let payload: String = payload
            .chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect();
        return Base64OrRaw::B64(payload).decode_bytes().ok();
    }
    Some(percent_decode(payload))
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push((high << 4) | low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    out
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn style_length(style: &str, property: &str) -> Option<f64> {
    let mut result = None;
    for declaration in style.split(';') {
        let Some((name, value)) = declaration.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(property) {
            result = parse_length_value(value);
        }
    }
    result
}

fn parse_length_value(value: &str) -> Option<f64> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let lower = value.to_ascii_lowercase();
    let (number, factor) = if let Some(number) = lower.strip_suffix("px") {
        (number, 1.0)
    } else if let Some(number) = lower.strip_suffix("pt") {
        (number, 96.0 / 72.0)
    } else if let Some(number) = lower.strip_suffix("in") {
        (number, 96.0)
    } else if let Some(number) = lower.strip_suffix("cm") {
        (number, 96.0 / 2.54)
    } else if let Some(number) = lower.strip_suffix("mm") {
        (number, 96.0 / 25.4)
    } else if lower.ends_with('%')
        || lower.ends_with("em")
        || lower.ends_with("rem")
        || lower.ends_with("vw")
        || lower.ends_with("vh")
    {
        return None;
    } else {
        (lower.as_str(), 1.0)
    };
    let parsed = number.trim().parse::<f64>().ok()? * factor;
    if parsed.is_finite() && parsed > 0.0 {
        Some(parsed)
    } else {
        None
    }
}

fn escape_xml_text_into(text: &str, out: &mut String) {
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(character),
            character if character.is_control() => {}
            character if matches!(character as u32, 0xFFFE | 0xFFFF) => {}
            character => out.push(character),
        }
    }
}

fn escape_xml_attribute_into(text: &str, out: &mut String) {
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            character if character.is_control() => {}
            character if matches!(character as u32, 0xFFFE | 0xFFFF) => {}
            character => out.push(character),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::document::extract_pdf_text;
    use crate::pdf::page_count;
    use std::io::Read;
    use std::path::Path;

    const PNG_DATA_URL: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAADIAAAAyCAYAAAAeP4ixAAAACXBIWXMAAC4jAAAuIwF4pT92AAAAaklEQVRo3u3YwQkAMQgEQD3Sf8ueJQj5SJglBWRIYNGsiD57kzW73hePBAQEBAQE5CYny4uAgICAgIA8A8ke2Xd3e/laICAgICAg82bvXt+9jQ/beBAQEBAQkHFObF/Hm9lBQEBAQEDm+QF1/A5cLul0BAAAAABJRU5ErkJggg==";

    fn fixture(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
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
    fn renders_markdown_to_pdf_with_headings_lists_tables_links_code_and_images() {
        let pdf = convert_to_pdf("sample-markup.md", &fixture("sample-markup.md"));
        assert!(page_count(&pdf).unwrap() >= 1);
        let text = extract_pdf_text(&pdf).unwrap();
        for needle in [
            "Quarterly report",
            "bold",
            "italic",
            "strikethrough",
            "inline code",
            "link",
            "First item",
            "Nested item",
            "Alpha",
            "Beta",
            "key",
            "value",
            "A quoted paragraph.",
            "closing paragraph",
            "& in it",
            "Done task",
            "Open task",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in\n{text}");
        }
        assert!(text.contains("[x]"), "{text}");
        assert!(text.contains("[ ]"), "{text}");
        assert!(
            pdf.windows(8).any(|window| window == b"/Subtype"),
            "the embedded image should become an XObject"
        );
        assert!(
            draws_image(&pdf, "img0"),
            "the data-URL image should be drawn on a page"
        );
        assert!(
            pdf.windows(4).any(|window| window == b"/URI"),
            "the link should become a PDF link annotation"
        );
    }

    #[test]
    fn renders_html_to_pdf_with_styles_page_break_and_image() {
        let pdf = convert_to_pdf("sample-markup.html", &fixture("sample-markup.html"));
        assert_eq!(page_count(&pdf).unwrap(), 2);
        let text = extract_pdf_text(&pdf).unwrap();
        for needle in [
            "HTML markup sample",
            "bold",
            "italic",
            "underline",
            "strike",
            "inline code",
            "link",
            "First item",
            "Nested item",
            "Alpha",
            "Beta",
            "key",
            "value",
            "A quoted paragraph.",
            "Inline style and class styling.",
            "closing paragraph",
            "Second page after a break.",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in\n{text}");
        }
        assert!(
            draws_image(&pdf, "img0"),
            "the data-URL image should be drawn on a page"
        );
        assert!(
            pdf.windows(4).any(|window| window == b"/URI"),
            "the link should become a PDF link annotation"
        );
    }

    #[test]
    fn normalizes_malformed_html_and_drops_scripts_and_remote_images() {
        let html = format!(
            r#"<html><body><h1>Broken <b>markup<p>Still here<script>alert(1)</script><img src="https://example.com/x.png" alt="remote"><img src="{PNG_DATA_URL}" alt="inline"><p>Unclosed"#
        );
        let pdf = convert_to_pdf("broken.html", html.as_bytes());
        let text = extract_pdf_text(&pdf).unwrap();
        assert!(text.contains("Broken markup"), "{text}");
        assert!(text.contains("Still here"), "{text}");
        assert!(!text.contains("alert(1)"), "{text}");
        assert!(
            draws_image(&pdf, "img0"),
            "the data-URL image should be drawn on a page"
        );
        assert!(
            !draws_image(&pdf, "img1"),
            "the remote image must not be drawn"
        );
    }

    #[test]
    fn keeps_inline_styles_and_style_blocks_in_generated_html() {
        let dom = parse_html(
            "<html><head><title>T</title><style>.x { color: red; }</style></head><body><p class=\"x\" style=\"font-weight:bold\">Hi</p></body></html>",
        );
        assert_eq!(collect_styles(&dom), vec![".x { color: red; }".to_owned()]);
        let body_nodes = body_nodes(&dom);
        let mut images = BTreeMap::new();
        let mut context = ImageContext {
            images: &mut images,
            count: 0,
            max_width_px: 500.0,
            max_height_px: 700.0,
        };
        let mut body = String::new();
        write_nodes(&body_nodes, &mut body, &mut context);
        assert!(body.contains("class=\"x\""), "{body}");
        assert!(body.contains("style=\"font-weight:bold\""), "{body}");
    }

    #[test]
    fn parses_lengths_and_data_urls() {
        assert_eq!(parse_length_value("96px"), Some(96.0));
        assert_eq!(parse_length_value("72pt"), Some(96.0));
        assert_eq!(parse_length_value("1in"), Some(96.0));
        assert_eq!(parse_length_value("25.4mm"), Some(96.0));
        assert_eq!(parse_length_value("50%"), None);
        assert_eq!(parse_length_value("2em"), None);
        assert_eq!(parse_length_value("auto"), None);
        assert_eq!(
            decode_data_url("data:image/png;base64,iVBORw0KGgo=").unwrap(),
            b"\x89PNG\r\n\x1a\n"
        );
        assert_eq!(
            decode_data_url("data:text/plain,hello%20world").unwrap(),
            b"hello world"
        );
        assert!(decode_data_url("https://example.com/x.png").is_none());
        assert_eq!(
            safe_href(" https://example.com/ "),
            Some("https://example.com/".to_owned())
        );
        assert_eq!(safe_href("javascript:alert(1)"), None);
    }

    #[test]
    fn markup_pdf_rejects_other_extensions() {
        let error =
            convert("notes.txt", b"hello", "txt", ConversionOptions::default()).unwrap_err();
        assert!(matches!(error, ConvertError::Unsupported { .. }), "{error}");
    }
}

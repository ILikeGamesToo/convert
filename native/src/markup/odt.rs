// SPDX-License-Identifier: GPL-2.0-or-later

//! Flat OpenDocument Text reader and OpenDocument Text / flat ODT writers.

use super::{escape_html, escape_xml, html_document};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;
use crate::text::decode_text;
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::QName;
use quick_xml::{Reader as XmlReader, XmlVersion};
use std::collections::HashMap;
use std::io::{Cursor, Write};

fn xml_error(error: quick_xml::Error) -> ConvertError {
    ConvertError::Xml(error.to_string())
}

fn local_name<'a>(name: &QName<'a>) -> &'a str {
    name.local_name().into_inner()
}

fn attr(element: &BytesStart<'_>, local: &str) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attribute| attribute.key.local_name().into_inner() == local)
        .and_then(|attribute| attribute.normalized_value(XmlVersion::Implicit1_0).ok())
        .map(|value| value.into_owned())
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

fn skip_element(reader: &mut XmlReader<&[u8]>) -> Result<(), ConvertError> {
    let mut depth = 1_usize;
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            }
            Event::Eof => return Ok(()),
            _ => {}
        }
    }
}

#[derive(Clone, Copy, Default)]
struct TextStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
}

pub(crate) fn read_fodt(input: &[u8]) -> Result<String, ConvertError> {
    let text = decode_text(input)?;
    let mut reader = XmlReader::from_str(&text);
    let mut styles: HashMap<String, TextStyle> = HashMap::new();
    let mut body = String::new();
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "automatic-styles" | "styles" => {
                        fodt_styles(&mut reader, &name, &mut styles)?;
                    }
                    "body" => fodt_body(&mut reader, &mut body, &styles)?,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(html_document(&body))
}

fn fodt_styles(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    styles: &mut HashMap<String, TextStyle>,
) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                if name == "style" {
                    let style_name = attr(&element, "name").unwrap_or_default();
                    let family = attr(&element, "family").unwrap_or_default();
                    let mut style = TextStyle::default();
                    let mut depth = 1_usize;
                    loop {
                        match reader.read_event().map_err(xml_error)? {
                            Event::Eof => break,
                            Event::Start(child) => {
                                depth += 1;
                                if local_name(&child.name()) == "text-properties" {
                                    apply_text_properties(&child, &mut style);
                                }
                            }
                            Event::Empty(child) => {
                                if local_name(&child.name()) == "text-properties" {
                                    apply_text_properties(&child, &mut style);
                                }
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
                    if !style_name.is_empty() && (family == "text" || family == "paragraph") {
                        styles.insert(style_name, style);
                    }
                }
            }
            Event::Empty(element) => {
                let name = local_name(&element.name()).to_owned();
                if name == "style" {
                    let style_name = attr(&element, "name").unwrap_or_default();
                    if !style_name.is_empty() {
                        styles.insert(style_name, TextStyle::default());
                    }
                }
            }
            _ => {}
        }
    }
}

fn apply_text_properties(element: &BytesStart<'_>, style: &mut TextStyle) {
    if let Some(weight) = attr(element, "font-weight") {
        if weight == "bold" || weight == "700" || weight == "800" || weight == "900" {
            style.bold = true;
        }
    }
    if let Some(style_value) = attr(element, "font-style") {
        if style_value == "italic" || style_value == "oblique" {
            style.italic = true;
        }
    }
    if let Some(underline) = attr(element, "text-underline-style") {
        if underline != "none" && !underline.is_empty() {
            style.underline = true;
        }
    }
    if let Some(strike) = attr(element, "text-line-through-style") {
        if strike != "none" && !strike.is_empty() {
            style.strike = true;
        }
    }
    if let Some(font) = attr(element, "font-name") {
        if font.to_ascii_lowercase().contains("mono")
            || font.to_ascii_lowercase().contains("courier")
        {
            style.code = true;
        }
    }
}

fn fodt_body(
    reader: &mut XmlReader<&[u8]>,
    out: &mut String,
    styles: &HashMap<String, TextStyle>,
) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == "body" => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                if name == "text" {
                    fodt_children(reader, "text", out, styles)?;
                }
            }
            _ => {}
        }
    }
}

fn fodt_children(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    out: &mut String,
    styles: &HashMap<String, TextStyle>,
) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                fodt_start(reader, &element, &name, out, styles)?;
            }
            Event::Empty(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "line-break" => out.push_str("<br>"),
                    "s" => out.push(' '),
                    "tab" => out.push('\t'),
                    _ => {}
                }
            }
            Event::Text(element) => out.push_str(&escape_html(&element.xml10_content())),
            Event::CData(element) => out.push_str(&escape_html(&element.into_inner())),
            Event::GeneralRef(element) => {
                let mut text = String::new();
                push_ref(&mut text, element);
                out.push_str(&escape_html(&text));
            }
            _ => {}
        }
    }
}

fn fodt_start(
    reader: &mut XmlReader<&[u8]>,
    element: &BytesStart<'_>,
    name: &str,
    out: &mut String,
    styles: &HashMap<String, TextStyle>,
) -> Result<(), ConvertError> {
    match name {
        "h" => {
            let level = attr(element, "outline-level")
                .and_then(|value| value.parse::<u8>().ok())
                .unwrap_or(1)
                .clamp(1, 6);
            let mut inner = String::new();
            fodt_children(reader, "h", &mut inner, styles)?;
            out.push_str(&format!("<h{level}>{inner}</h{level}>"));
        }
        "p" => {
            let mut inner = String::new();
            fodt_children(reader, "p", &mut inner, styles)?;
            out.push_str(&format!("<p>{inner}</p>"));
        }
        "list" => {
            let mut inner = String::new();
            fodt_children(reader, "list", &mut inner, styles)?;
            out.push_str(&format!("<ul>{inner}</ul>"));
        }
        "list-item" => {
            let mut inner = String::new();
            fodt_children(reader, "list-item", &mut inner, styles)?;
            out.push_str(&format!("<li>{inner}</li>"));
        }
        "table" => {
            let mut inner = String::new();
            fodt_children(reader, "table", &mut inner, styles)?;
            out.push_str(&format!("<table>{inner}</table>"));
        }
        "table-row" => {
            let mut inner = String::new();
            fodt_children(reader, "table-row", &mut inner, styles)?;
            out.push_str(&format!("<tr>{inner}</tr>"));
        }
        "table-cell" | "covered-table-cell" => {
            let mut inner = String::new();
            fodt_children(reader, name, &mut inner, styles)?;
            out.push_str(&format!("<td>{inner}</td>"));
        }
        "span" => {
            let style_name = attr(element, "style-name").unwrap_or_default();
            let style = styles.get(&style_name).copied().unwrap_or_default();
            let mut inner = String::new();
            fodt_children(reader, "span", &mut inner, styles)?;
            let mut rendered = inner;
            if style.code {
                rendered = format!("<code>{rendered}</code>");
            }
            if style.strike {
                rendered = format!("<s>{rendered}</s>");
            }
            if style.underline {
                rendered = format!("<u>{rendered}</u>");
            }
            if style.italic {
                rendered = format!("<em>{rendered}</em>");
            }
            if style.bold {
                rendered = format!("<strong>{rendered}</strong>");
            }
            out.push_str(&rendered);
        }
        "a" => {
            let href = attr(element, "href").unwrap_or_default();
            let mut inner = String::new();
            fodt_children(reader, "a", &mut inner, styles)?;
            out.push_str(&format!("<a href=\"{}\">{inner}</a>", escape_html(&href)));
        }
        "note" | "annotation" | "frame" | "image" | "tracked-changes" | "change-start"
        | "change-end" | "bookmark" | "bookmark-ref" | "soft-page-break" | "sequence-decl"
        | "sequence" => {
            skip_element(reader)?;
        }
        _ => fodt_children(reader, name, out, styles)?,
    }
    Ok(())
}

// ---- ODT / FODT writer ----------------------------------------------------

#[derive(Clone, Default)]
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    href: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
}

struct ListItem {
    runs: Vec<Run>,
    children: Vec<ListItem>,
}

enum Block {
    Heading(u8, Vec<Run>),
    Paragraph(Vec<Run>),
    List { ordered: bool, items: Vec<ListItem> },
    Code(String),
    Table(Vec<Vec<Vec<Run>>>),
    Rule,
}

fn collect_runs(node: &Handle, style: RunStyle, href: Option<String>, runs: &mut Vec<Run>) {
    match &node.data {
        NodeData::Text { contents } => {
            let text = contents.borrow().to_string();
            if !text.is_empty() {
                runs.push(Run {
                    text,
                    bold: style.bold,
                    italic: style.italic,
                    underline: style.underline,
                    strike: style.strike,
                    code: style.code,
                    href,
                });
            }
        }
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => runs.push(Run {
                    text: "\n".to_owned(),
                    ..Run::default()
                }),
                "strong" | "b" => {
                    let mut next = style;
                    next.bold = true;
                    for child in node.children.borrow().iter() {
                        collect_runs(child, next, href.clone(), runs);
                    }
                }
                "em" | "i" => {
                    let mut next = style;
                    next.italic = true;
                    for child in node.children.borrow().iter() {
                        collect_runs(child, next, href.clone(), runs);
                    }
                }
                "u" => {
                    let mut next = style;
                    next.underline = true;
                    for child in node.children.borrow().iter() {
                        collect_runs(child, next, href.clone(), runs);
                    }
                }
                "s" | "del" | "strike" => {
                    let mut next = style;
                    next.strike = true;
                    for child in node.children.borrow().iter() {
                        collect_runs(child, next, href.clone(), runs);
                    }
                }
                "code" | "tt" | "kbd" | "samp" => {
                    let mut next = style;
                    next.code = true;
                    for child in node.children.borrow().iter() {
                        collect_runs(child, next, href.clone(), runs);
                    }
                }
                "a" => {
                    let next_href = attribute(node, "href").or(href);
                    for child in node.children.borrow().iter() {
                        collect_runs(child, style, next_href.clone(), runs);
                    }
                }
                "img" => {
                    let alt = attribute(node, "alt").unwrap_or_default();
                    if !alt.is_empty() {
                        runs.push(Run {
                            text: alt,
                            ..Run::default()
                        });
                    }
                }
                _ => {
                    for child in node.children.borrow().iter() {
                        collect_runs(child, style, href.clone(), runs);
                    }
                }
            }
        }
        _ => {}
    }
}

fn attribute(node: &Handle, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attr in attrs.borrow().iter() {
            if attr.name.local.to_string().eq_ignore_ascii_case(name) {
                return Some(attr.value.to_string());
            }
        }
    }
    None
}

fn node_text(node: &Handle) -> String {
    match &node.data {
        NodeData::Text { contents } => contents.borrow().to_string(),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            if matches!(local.as_str(), "script" | "style" | "head") {
                return String::new();
            }
            let mut text = String::new();
            for child in node.children.borrow().iter() {
                text.push_str(&node_text(child));
            }
            text
        }
        _ => String::new(),
    }
}

fn collect_list_items(node: &Handle) -> Vec<ListItem> {
    let mut items = Vec::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Element { name, .. } = &child.data {
            if name.local.to_string().eq_ignore_ascii_case("li") {
                let mut runs = Vec::new();
                let mut children = Vec::new();
                for item_child in child.children.borrow().iter() {
                    let nested = match &item_child.data {
                        NodeData::Element { name, .. } => {
                            let local = name.local.to_string().to_ascii_lowercase();
                            if matches!(local.as_str(), "ul" | "ol") {
                                Some(local)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    if let Some(local) = nested {
                        let _ = local;
                        children.extend(collect_list_items(item_child));
                    } else {
                        collect_runs(item_child, RunStyle::default(), None, &mut runs);
                    }
                }
                items.push(ListItem { runs, children });
            }
        }
    }
    items
}

fn collect_table_rows(node: &Handle) -> Vec<Vec<Vec<Run>>> {
    let mut rows = Vec::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Element { name, .. } = &child.data {
            let local = name.local.to_string().to_ascii_lowercase();
            if local == "tr" {
                let mut row = Vec::new();
                for cell in child.children.borrow().iter() {
                    if let NodeData::Element { name, .. } = &cell.data {
                        if matches!(
                            name.local.to_string().to_ascii_lowercase().as_str(),
                            "td" | "th"
                        ) {
                            let mut runs = Vec::new();
                            collect_runs(cell, RunStyle::default(), None, &mut runs);
                            row.push(runs);
                        }
                    }
                }
                if !row.is_empty() {
                    rows.push(row);
                }
            }
        }
    }
    rows
}

fn is_block(local: &str) -> bool {
    matches!(
        local,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "div"
            | "section"
            | "article"
            | "blockquote"
            | "ul"
            | "ol"
            | "table"
            | "pre"
            | "hr"
            | "html"
            | "body"
    )
}

fn collect_blocks(node: &Handle, blocks: &mut Vec<Block>) {
    let mut inline_runs = Vec::new();
    for child in node.children.borrow().iter() {
        let block = match &child.data {
            NodeData::Element { name, .. } => {
                let local = name.local.to_string().to_ascii_lowercase();
                if is_block(&local) {
                    Some(local)
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some(local) = block {
            if !inline_runs.is_empty() {
                blocks.push(Block::Paragraph(std::mem::take(&mut inline_runs)));
            }
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = local[1..].parse::<u8>().unwrap_or(1);
                    let mut runs = Vec::new();
                    collect_runs(child, RunStyle::default(), None, &mut runs);
                    blocks.push(Block::Heading(level, runs));
                }
                "p" => {
                    let mut runs = Vec::new();
                    collect_runs(child, RunStyle::default(), None, &mut runs);
                    blocks.push(Block::Paragraph(runs));
                }
                "ul" | "ol" => {
                    blocks.push(Block::List {
                        ordered: local == "ol",
                        items: collect_list_items(child),
                    });
                }
                "blockquote" => collect_blocks(child, blocks),
                "pre" => blocks.push(Block::Code(node_text(child))),
                "table" => blocks.push(Block::Table(collect_table_rows(child))),
                "hr" => blocks.push(Block::Rule),
                _ => collect_blocks(child, blocks),
            }
        } else {
            collect_runs(child, RunStyle::default(), None, &mut inline_runs);
        }
    }
    if !inline_runs.is_empty() {
        blocks.push(Block::Paragraph(inline_runs));
    }
}

fn escape_attr(text: &str) -> String {
    let mut out = String::new();
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            character => out.push(character),
        }
    }
    out
}

fn render_run(run: &Run) -> String {
    let mut text = escape_xml(&run.text).replace('\n', "<text:line-break/>");
    if run.code {
        text = format!("<text:span text:style-name=\"T_code\">{text}</text:span>");
    }
    if run.strike {
        text = format!("<text:span text:style-name=\"T_strike\">{text}</text:span>");
    }
    if run.underline {
        text = format!("<text:span text:style-name=\"T_underline\">{text}</text:span>");
    }
    if run.italic {
        text = format!("<text:span text:style-name=\"T_italic\">{text}</text:span>");
    }
    if run.bold {
        text = format!("<text:span text:style-name=\"T_bold\">{text}</text:span>");
    }
    if let Some(href) = &run.href {
        text = format!(
            "<text:a xlink:type=\"simple\" xlink:href=\"{}\">{text}</text:a>",
            escape_attr(href)
        );
    }
    text
}

fn render_runs(runs: &[Run]) -> String {
    runs.iter().map(render_run).collect::<Vec<_>>().join("")
}

fn render_list_items(items: &[ListItem], ordered: bool, out: &mut String) {
    let style = if ordered {
        "List_Numbered"
    } else {
        "List_Bullet"
    };
    out.push_str(&format!("<text:list text:style-name=\"{style}\">"));
    for item in items {
        out.push_str("<text:list-item><text:p text:style-name=\"Standard\">");
        out.push_str(&render_runs(&item.runs));
        out.push_str("</text:p>");
        if !item.children.is_empty() {
            render_list_items(&item.children, ordered, out);
        }
        out.push_str("</text:list-item>");
    }
    out.push_str("</text:list>");
}

fn render_blocks(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut table_index = 0;
    for block in blocks {
        match block {
            Block::Heading(level, runs) => {
                out.push_str(&format!(
                    "<text:h text:outline-level=\"{level}\" text:style-name=\"Heading_{level}\">{}</text:h>",
                    render_runs(runs)
                ));
            }
            Block::Paragraph(runs) => {
                out.push_str(&format!(
                    "<text:p text:style-name=\"Standard\">{}</text:p>",
                    render_runs(runs)
                ));
            }
            Block::List { ordered, items } => {
                render_list_items(items, *ordered, &mut out);
            }
            Block::Code(code) => {
                out.push_str(&format!(
                    "<text:p text:style-name=\"Preformatted\">{}</text:p>",
                    escape_xml(code).replace('\n', "<text:line-break/>")
                ));
            }
            Block::Table(rows) => {
                table_index += 1;
                let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                out.push_str(&format!(
                    "<table:table table:name=\"Table{table_index}\"><table:table-column table:number-columns-repeated=\"{columns}\"/>"
                ));
                for row in rows {
                    out.push_str("<table:table-row>");
                    for cell in row {
                        out.push_str(
                            "<table:table-cell office:value-type=\"string\"><text:p text:style-name=\"Standard\">",
                        );
                        out.push_str(&render_runs(cell));
                        out.push_str("</text:p></table:table-cell>");
                    }
                    out.push_str("</table:table-row>");
                }
                out.push_str("</table:table>");
            }
            Block::Rule => {
                out.push_str("<text:p text:style-name=\"Horizontal_20_Line\"/>");
            }
        }
    }
    out
}

const AUTOMATIC_STYLES: &str = r#"<office:automatic-styles>
<style:style style:name="T_bold" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style>
<style:style style:name="T_italic" style:family="text"><style:text-properties fo:font-style="italic"/></style:style>
<style:style style:name="T_underline" style:family="text"><style:text-properties style:text-underline-style="solid" style:text-underline-width="auto" style:text-underline-color="font-color"/></style:style>
<style:style style:name="T_strike" style:family="text"><style:text-properties style:text-line-through-style="solid"/></style:style>
<style:style style:name="T_code" style:family="text"><style:text-properties style:font-name="Liberation Mono"/></style:style>
<style:style style:name="Standard" style:family="paragraph"/>
<style:style style:name="Preformatted" style:family="paragraph"><style:paragraph-properties fo:margin-left="0.5in"/></style:style>
<style:style style:name="Heading_1" style:family="paragraph"><style:text-properties fo:font-size="18pt" fo:font-weight="bold"/></style:style>
<style:style style:name="Heading_2" style:family="paragraph"><style:text-properties fo:font-size="16pt" fo:font-weight="bold"/></style:style>
<style:style style:name="Heading_3" style:family="paragraph"><style:text-properties fo:font-size="14pt" fo:font-weight="bold"/></style:style>
<style:style style:name="Heading_4" style:family="paragraph"><style:text-properties fo:font-size="12pt" fo:font-weight="bold"/></style:style>
<style:style style:name="Heading_5" style:family="paragraph"><style:text-properties fo:font-size="11pt" fo:font-weight="bold"/></style:style>
<style:style style:name="Heading_6" style:family="paragraph"><style:text-properties fo:font-size="10pt" fo:font-weight="bold"/></style:style>
<style:style style:name="Horizontal_20_Line" style:family="paragraph"><style:paragraph-properties fo:border-bottom="0.06pt solid #000000"/></style:style>
<style:style style:name="List_Bullet" style:family="list"><style:list-level-properties/></style:style>
<style:style style:name="List_Numbered" style:family="list"><style:list-level-properties/></style:style>
</office:automatic-styles>"#;

const NAMESPACES: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:meta="urn:oasis:names:tc:opendocument:xmlns:meta:1.0" xmlns:dc="http://purl.org/dc/elements/1.1/" office:version="1.2""#;

fn blocks_from_html(html: &str) -> Vec<Block> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut blocks = Vec::new();
    collect_blocks(&dom.document, &mut blocks);
    blocks
}

pub(crate) fn write_fodt(input_name: &str, html: &str) -> Result<Vec<ConvertedFile>, ConvertError> {
    let blocks = blocks_from_html(html);
    let content = render_blocks(&blocks);
    let document = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document {NAMESPACES} office:mimetype=\"application/vnd.oasis.opendocument.text\">{AUTOMATIC_STYLES}<office:body><office:text>{content}</office:text></office:body></office:document>"
    );
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Fodt.extension()),
        bytes: document.into_bytes(),
    }])
}

pub(crate) fn write_odt(input_name: &str, html: &str) -> Result<Vec<ConvertedFile>, ConvertError> {
    let blocks = blocks_from_html(html);
    let content = render_blocks(&blocks);
    let content_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content {NAMESPACES}>{AUTOMATIC_STYLES}<office:body><office:text>{content}</office:text></office:body></office:document-content>"
    );
    let styles_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles {NAMESPACES}><office:styles/></office:document-styles>"
    );
    let meta_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-meta {NAMESPACES}><office:meta><meta:generator>Convert2it</meta:generator></office:meta></office:document-meta>"
    );
    let manifest = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
<manifest:file-entry manifest:full-path="/" manifest:version="1.2" manifest:media-type="application/vnd.oasis.opendocument.text"/>
<manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
<manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>
<manifest:file-entry manifest:full-path="meta.xml" manifest:media-type="text/xml"/>
</manifest:manifest>"#;
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("mimetype", stored)?;
    archive.write_all(b"application/vnd.oasis.opendocument.text")?;
    archive.start_file("META-INF/manifest.xml", deflated)?;
    archive.write_all(manifest.as_bytes())?;
    archive.start_file("content.xml", deflated)?;
    archive.write_all(content_xml.as_bytes())?;
    archive.start_file("styles.xml", deflated)?;
    archive.write_all(styles_xml.as_bytes())?;
    archive.start_file("meta.xml", deflated)?;
    archive.write_all(meta_xml.as_bytes())?;
    let bytes = archive.finish()?.into_inner();
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Odt.extension()),
        bytes,
    }])
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Readers for the structured pandoc markup formats.

use super::wiki::{self, WikiKind};
use super::{escape_html, html_document};
use crate::error::ConvertError;
use crate::text::decode_text;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::QName;
use quick_xml::{Reader as XmlReader, XmlVersion};

pub(crate) fn to_html(extension: &str, input: &[u8]) -> Result<String, ConvertError> {
    match extension {
        "fb2" => read_fb2(input),
        "opml" => read_opml(input),
        "ipynb" => read_ipynb(input),
        "bib" => Ok(read_bibtex(&decode_text(input)?)),
        "endnotexml" => read_endnote(input),
        "ris" => Ok(read_ris(&decode_text(input)?)),
        "bits" => read_jats(input),
        "org" => Ok(read_org(&decode_text(input)?)),
        "dj" => Ok(read_djot(&decode_text(input)?)),
        "rst" => Ok(super::rst::to_html(&decode_text(input)?)),
        "adoc" => Ok(super::asciidoc::to_html(&decode_text(input)?)),
        "pod" => Ok(super::pod::to_html(&decode_text(input)?)),
        "1" => Ok(super::roff::read_man(&decode_text(input)?)),
        "mdoc" => Ok(super::roff::read_mdoc(&decode_text(input)?)),
        "fodt" => super::odt::read_fodt(input),
        "wiki" => Ok(wiki::to_html(WikiKind::MediaWiki, &decode_text(input)?)),
        "creole" => Ok(wiki::to_html(WikiKind::Creole, &decode_text(input)?)),
        "dokuwiki" => Ok(wiki::to_html(WikiKind::DokuWiki, &decode_text(input)?)),
        "jira" => Ok(wiki::to_html(WikiKind::Jira, &decode_text(input)?)),
        "tikiwiki" => Ok(wiki::to_html(WikiKind::TikiWiki, &decode_text(input)?)),
        "twiki" => Ok(wiki::to_html(WikiKind::TWiki, &decode_text(input)?)),
        "vimwiki" => Ok(wiki::to_html(WikiKind::Vimwiki, &decode_text(input)?)),
        "haddock" => Ok(wiki::to_html(WikiKind::Haddock, &decode_text(input)?)),
        "muse" => Ok(wiki::to_html(WikiKind::Muse, &decode_text(input)?)),
        "t2t" => Ok(wiki::to_html(WikiKind::T2t, &decode_text(input)?)),
        "textile" => Ok(wiki::to_html(WikiKind::Textile, &decode_text(input)?)),
        "typ" => Ok(super::typst::to_html(&decode_text(input)?)),
        _ => Err(ConvertError::Unsupported {
            input_extension: extension.to_owned(),
            target: "markup",
        }),
    }
}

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

fn plain_text(reader: &mut XmlReader<&[u8]>, end: &str) -> Result<String, ConvertError> {
    let mut text = String::new();
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::End(element) if local_name(&element.name()) == end => break,
            Event::Text(element) => text.push_str(&element.xml10_content()),
            Event::CData(element) => text.push_str(&element.into_inner()),
            Event::GeneralRef(element) => push_ref(&mut text, element),
            _ => {}
        }
    }
    Ok(text)
}

// ---- FictionBook 2 --------------------------------------------------------

fn read_fb2(input: &[u8]) -> Result<String, ConvertError> {
    let text = decode_text(input)?;
    let mut reader = XmlReader::from_str(&text);
    let mut body = String::new();
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "description" => fb2_description(&mut reader, "description", &mut body)?,
                    "body" => fb2_children(&mut reader, "body", &mut body)?,
                    "binary" => skip_element(&mut reader)?,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(html_document(&body))
}

fn fb2_description(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    out: &mut String,
) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "title-info" => fb2_description(reader, "title-info", out)?,
                    "book-title" => {
                        let title = plain_text(reader, "book-title")?;
                        if !title.trim().is_empty() {
                            out.push_str(&format!("<h1>{}</h1>", escape_html(title.trim())));
                        }
                    }
                    "author" => {
                        let mut parts = Vec::new();
                        loop {
                            match reader.read_event().map_err(xml_error)? {
                                Event::Eof => break,
                                Event::End(element) if local_name(&element.name()) == "author" => {
                                    break
                                }
                                Event::Start(element) => {
                                    let field = local_name(&element.name()).to_owned();
                                    if matches!(
                                        field.as_str(),
                                        "first-name" | "middle-name" | "last-name" | "nickname"
                                    ) {
                                        let value = plain_text(reader, &field)?;
                                        if !value.trim().is_empty() {
                                            parts.push(value.trim().to_owned());
                                        }
                                    } else {
                                        skip_element(reader)?;
                                    }
                                }
                                _ => {}
                            }
                        }
                        if !parts.is_empty() {
                            out.push_str(&format!(
                                "<p class=\"author\">{}</p>",
                                escape_html(&parts.join(" "))
                            ));
                        }
                    }
                    "annotation" => {
                        let mut inner = String::new();
                        fb2_children(reader, "annotation", &mut inner)?;
                        out.push_str(&format!("<blockquote>{inner}</blockquote>"));
                    }
                    _ => skip_element(reader)?,
                }
            }
            _ => {}
        }
    }
}

fn fb2_children(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    out: &mut String,
) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                fb2_start(reader, &element, &name, out)?;
            }
            Event::Empty(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "empty-line" => out.push_str("<br>"),
                    "image" => {
                        if let Some(href) = attr(&element, "href") {
                            out.push_str(&format!("<img src=\"{}\" alt=\"\">", escape_attr(&href)));
                        }
                    }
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

fn fb2_start(
    reader: &mut XmlReader<&[u8]>,
    element: &BytesStart<'_>,
    name: &str,
    out: &mut String,
) -> Result<(), ConvertError> {
    match name {
        "book-title" => {
            let title = plain_text(reader, "book-title")?;
            if !title.trim().is_empty() {
                out.push_str(&format!("<h1>{}</h1>", escape_html(title.trim())));
            }
        }
        "title" => {
            let title = plain_text(reader, "title")?;
            if !title.trim().is_empty() {
                out.push_str(&format!("<h2>{}</h2>", escape_html(title.trim())));
            }
        }
        "p" => {
            let mut inner = String::new();
            fb2_children(reader, "p", &mut inner)?;
            out.push_str(&format!("<p>{inner}</p>"));
        }
        "emphasis" => {
            let mut inner = String::new();
            fb2_children(reader, "emphasis", &mut inner)?;
            out.push_str(&format!("<em>{inner}</em>"));
        }
        "strong" => {
            let mut inner = String::new();
            fb2_children(reader, "strong", &mut inner)?;
            out.push_str(&format!("<strong>{inner}</strong>"));
        }
        "strikethrough" => {
            let mut inner = String::new();
            fb2_children(reader, "strikethrough", &mut inner)?;
            out.push_str(&format!("<s>{inner}</s>"));
        }
        "sub" => {
            let mut inner = String::new();
            fb2_children(reader, "sub", &mut inner)?;
            out.push_str(&format!("<sub>{inner}</sub>"));
        }
        "sup" => {
            let mut inner = String::new();
            fb2_children(reader, "sup", &mut inner)?;
            out.push_str(&format!("<sup>{inner}</sup>"));
        }
        "code" => {
            let mut inner = String::new();
            fb2_children(reader, "code", &mut inner)?;
            out.push_str(&format!("<code>{inner}</code>"));
        }
        "a" => {
            let href = attr(element, "href").unwrap_or_default();
            let mut inner = String::new();
            fb2_children(reader, "a", &mut inner)?;
            out.push_str(&format!("<a href=\"{}\">{inner}</a>", escape_attr(&href)));
        }
        "image" => {
            let href = attr(element, "href").unwrap_or_default();
            out.push_str(&format!("<img src=\"{}\" alt=\"\">", escape_attr(&href)));
        }
        "poem" => {
            let mut inner = String::new();
            fb2_children(reader, "poem", &mut inner)?;
            out.push_str(&format!("<div class=\"poem\">{inner}</div>"));
        }
        "stanza" => {
            let mut inner = String::new();
            fb2_children(reader, "stanza", &mut inner)?;
            out.push_str(&format!("<div class=\"stanza\">{inner}</div>"));
        }
        "v" => {
            let mut inner = String::new();
            fb2_children(reader, "v", &mut inner)?;
            out.push_str(&format!("<p>{inner}</p>"));
        }
        "epigraph" | "cite" => {
            let mut inner = String::new();
            fb2_children(reader, name, &mut inner)?;
            out.push_str(&format!("<blockquote>{inner}</blockquote>"));
        }
        "table" => {
            let mut inner = String::new();
            fb2_children(reader, "table", &mut inner)?;
            out.push_str(&format!("<table>{inner}</table>"));
        }
        "tr" => {
            let mut inner = String::new();
            fb2_children(reader, "tr", &mut inner)?;
            out.push_str(&format!("<tr>{inner}</tr>"));
        }
        "td" => {
            let mut inner = String::new();
            fb2_children(reader, "td", &mut inner)?;
            out.push_str(&format!("<td>{inner}</td>"));
        }
        "th" => {
            let mut inner = String::new();
            fb2_children(reader, "th", &mut inner)?;
            out.push_str(&format!("<th>{inner}</th>"));
        }
        "section" => {
            let mut inner = String::new();
            fb2_children(reader, "section", &mut inner)?;
            out.push_str(&format!("<section>{inner}</section>"));
        }
        "binary" => skip_element(reader)?,
        _ => fb2_children(reader, name, out)?,
    }
    Ok(())
}

// ---- OPML -----------------------------------------------------------------

fn read_opml(input: &[u8]) -> Result<String, ConvertError> {
    let text = decode_text(input)?;
    let mut reader = XmlReader::from_str(&text);
    let mut body = String::new();
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "title" => {
                        let title = plain_text(&mut reader, "title")?;
                        if !title.trim().is_empty() {
                            body.push_str(&format!("<h1>{}</h1>", escape_html(title.trim())));
                        }
                    }
                    "body" => {
                        body.push_str("<ul>");
                        opml_children(&mut reader, &mut body)?;
                        body.push_str("</ul>");
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(html_document(&body))
}

fn opml_children(reader: &mut XmlReader<&[u8]>, out: &mut String) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == "body" => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                if name == "outline" {
                    let text = attr(&element, "text")
                        .or_else(|| attr(&element, "title"))
                        .unwrap_or_default();
                    out.push_str(&format!("<li>{}", escape_html(&text)));
                    if let Some(note) = attr(&element, "_note") {
                        out.push_str(&format!("<p>{}</p>", escape_html(&note)));
                    }
                    let mut has_children = false;
                    loop {
                        match reader.read_event().map_err(xml_error)? {
                            Event::Eof => break,
                            Event::End(element) if local_name(&element.name()) == "outline" => {
                                break
                            }
                            Event::Start(element) if local_name(&element.name()) == "outline" => {
                                if !has_children {
                                    out.push_str("<ul>");
                                    has_children = true;
                                }
                                let text = attr(&element, "text")
                                    .or_else(|| attr(&element, "title"))
                                    .unwrap_or_default();
                                out.push_str(&format!("<li>{}", escape_html(&text)));
                                opml_outline_children(reader, out)?;
                                out.push_str("</li>");
                            }
                            Event::Empty(element) if local_name(&element.name()) == "outline" => {
                                if !has_children {
                                    out.push_str("<ul>");
                                    has_children = true;
                                }
                                let text = attr(&element, "text")
                                    .or_else(|| attr(&element, "title"))
                                    .unwrap_or_default();
                                out.push_str(&format!("<li>{}</li>", escape_html(&text)));
                            }
                            _ => {}
                        }
                    }
                    if has_children {
                        out.push_str("</ul>");
                    }
                    out.push_str("</li>");
                } else {
                    skip_element(reader)?;
                }
            }
            Event::Empty(element) if local_name(&element.name()) == "outline" => {
                let text = attr(&element, "text")
                    .or_else(|| attr(&element, "title"))
                    .unwrap_or_default();
                out.push_str(&format!("<li>{}</li>", escape_html(&text)));
            }
            _ => {}
        }
    }
}

fn opml_outline_children(
    reader: &mut XmlReader<&[u8]>,
    out: &mut String,
) -> Result<(), ConvertError> {
    let mut has_children = false;
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::End(element) if local_name(&element.name()) == "outline" => break,
            Event::Start(element) if local_name(&element.name()) == "outline" => {
                if !has_children {
                    out.push_str("<ul>");
                    has_children = true;
                }
                let text = attr(&element, "text")
                    .or_else(|| attr(&element, "title"))
                    .unwrap_or_default();
                out.push_str(&format!("<li>{}", escape_html(&text)));
                opml_outline_children(reader, out)?;
                out.push_str("</li>");
            }
            Event::Empty(element) if local_name(&element.name()) == "outline" => {
                if !has_children {
                    out.push_str("<ul>");
                    has_children = true;
                }
                let text = attr(&element, "text")
                    .or_else(|| attr(&element, "title"))
                    .unwrap_or_default();
                out.push_str(&format!("<li>{}</li>", escape_html(&text)));
            }
            _ => {}
        }
    }
    if has_children {
        out.push_str("</ul>");
    }
    Ok(())
}

// ---- Jupyter notebook -----------------------------------------------------

fn read_ipynb(input: &[u8]) -> Result<String, ConvertError> {
    let value: serde_json::Value = serde_json::from_slice(input)?;
    let mut body = String::new();
    if let Some(cells) = value.get("cells").and_then(|cells| cells.as_array()) {
        for cell in cells {
            let kind = cell
                .get("cell_type")
                .and_then(|kind| kind.as_str())
                .unwrap_or("markdown");
            let source = json_source(cell.get("source"));
            match kind {
                "markdown" => {
                    let mut html = String::new();
                    let parser = pulldown_cmark::Parser::new(&source);
                    pulldown_cmark::html::push_html(&mut html, parser);
                    body.push_str(&html);
                }
                "code" => {
                    body.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&source)));
                    if let Some(outputs) = cell.get("outputs").and_then(|o| o.as_array()) {
                        for output in outputs {
                            if let Some(text) = output.get("text") {
                                let text = json_source(Some(text));
                                if !text.trim().is_empty() {
                                    body.push_str(&format!("<pre>{}</pre>", escape_html(&text)));
                                }
                            }
                            if let Some(plain) =
                                output.get("data").and_then(|data| data.get("text/plain"))
                            {
                                let text = json_source(Some(plain));
                                if !text.trim().is_empty() {
                                    body.push_str(&format!("<pre>{}</pre>", escape_html(&text)));
                                }
                            }
                        }
                    }
                }
                _ => {
                    body.push_str(&format!("<pre>{}</pre>", escape_html(&source)));
                }
            }
        }
    }
    Ok(html_document(&body))
}

fn json_source(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Array(lines)) => lines
            .iter()
            .filter_map(|line| line.as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

// ---- BibTeX ---------------------------------------------------------------

#[derive(Default)]
struct BibEntry {
    key: String,
    fields: Vec<(String, String)>,
}

impl BibEntry {
    fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn read_bibtex(input: &str) -> String {
    let entries = parse_bibtex(input);
    let mut body = String::new();
    if entries.is_empty() {
        let text = input.trim();
        if !text.is_empty() {
            body.push_str(&format!("<pre>{}</pre>", escape_html(text)));
        }
        return html_document(&body);
    }
    body.push_str("<h2>References</h2>");
    for entry in &entries {
        let title = entry
            .field("title")
            .map(strip_braces)
            .unwrap_or_else(|| entry.key.clone());
        let author = entry
            .field("author")
            .or_else(|| entry.field("editor"))
            .map(|authors| {
                authors
                    .split(" and ")
                    .map(|author| strip_braces(author.trim()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let year = entry
            .field("year")
            .or_else(|| entry.field("date"))
            .map(strip_braces)
            .unwrap_or_default();
        let venue = entry
            .field("journal")
            .or_else(|| entry.field("booktitle"))
            .or_else(|| entry.field("publisher"))
            .map(strip_braces)
            .unwrap_or_default();
        let mut line = format!("<p><strong>{}</strong>", escape_html(&title));
        if !author.is_empty() {
            line.push_str(&format!(" — {}", escape_html(&author)));
        }
        if !year.is_empty() {
            line.push_str(&format!(" ({})", escape_html(&year)));
        }
        if !venue.is_empty() {
            line.push_str(&format!(". <em>{}</em>", escape_html(&venue)));
        }
        if let Some(pages) = entry.field("pages") {
            line.push_str(&format!(". pp. {}", escape_html(&strip_braces(pages))));
        }
        if let Some(doi) = entry.field("doi") {
            line.push_str(&format!(". doi:{}", escape_html(&strip_braces(doi))));
        }
        if let Some(url) = entry.field("url") {
            line.push_str(&format!(
                ". <a href=\"{}\">{}</a>",
                escape_attr(&strip_braces(url)),
                escape_html(&strip_braces(url))
            ));
        }
        line.push_str("</p>");
        body.push_str(&line);
    }
    html_document(&body)
}

fn strip_braces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character != '{' && character != '}' {
            out.push(character);
        }
    }
    out.trim().to_owned()
}

fn parse_bibtex(input: &str) -> Vec<BibEntry> {
    let chars: Vec<char> = input.chars().collect();
    let mut entries = Vec::new();
    let mut macros: Vec<(String, String)> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        if chars[at] != '@' {
            at += 1;
            continue;
        }
        at += 1;
        while at < chars.len() && chars[at].is_whitespace() {
            at += 1;
        }
        let kind_start = at;
        while at < chars.len() && (chars[at].is_alphanumeric() || chars[at] == '_') {
            at += 1;
        }
        let kind: String = chars[kind_start..at].iter().collect();
        while at < chars.len() && chars[at].is_whitespace() {
            at += 1;
        }
        let open = match chars.get(at) {
            Some('{') => '{',
            Some('(') => '(',
            _ => continue,
        };
        let close = if open == '{' { '}' } else { ')' };
        at += 1;
        if kind.eq_ignore_ascii_case("comment") || kind.eq_ignore_ascii_case("preamble") {
            skip_balanced(&chars, &mut at, open, close);
            continue;
        }
        if kind.eq_ignore_ascii_case("string") {
            let (name, value) = parse_bib_field(&chars, &mut at, close, &macros);
            if !name.is_empty() {
                macros.push((name.to_ascii_lowercase(), value));
            }
            while at < chars.len() && chars[at] != close {
                at += 1;
            }
            if at < chars.len() {
                at += 1;
            }
            continue;
        }
        let key_start = at;
        while at < chars.len() && chars[at] != ',' && chars[at] != close {
            at += 1;
        }
        let key: String = chars[key_start..at].iter().collect();
        if chars.get(at) == Some(&',') {
            at += 1;
        }
        let mut entry = BibEntry {
            key: key.trim().to_owned(),
            fields: Vec::new(),
        };
        loop {
            while at < chars.len() && (chars[at].is_whitespace() || chars[at] == ',') {
                at += 1;
            }
            if at >= chars.len() || chars[at] == close {
                if at < chars.len() {
                    at += 1;
                }
                break;
            }
            let (name, value) = parse_bib_field(&chars, &mut at, close, &macros);
            if !name.is_empty() {
                entry.fields.push((name, value));
            }
        }
        entries.push(entry);
    }
    entries
}

fn skip_balanced(chars: &[char], at: &mut usize, open: char, close: char) {
    let mut depth = 1_usize;
    while *at < chars.len() && depth > 0 {
        let character = chars[*at];
        *at += 1;
        if character == open {
            depth += 1;
        } else if character == close {
            depth -= 1;
        }
    }
}

fn parse_bib_field(
    chars: &[char],
    at: &mut usize,
    close: char,
    macros: &[(String, String)],
) -> (String, String) {
    while *at < chars.len() && (chars[*at].is_whitespace() || chars[*at] == ',') {
        *at += 1;
    }
    let name_start = *at;
    while *at < chars.len()
        && (chars[*at].is_alphanumeric() || matches!(chars[*at], '_' | '-' | ':'))
    {
        *at += 1;
    }
    let name: String = chars[name_start..*at].iter().collect();
    while *at < chars.len() && chars[*at].is_whitespace() {
        *at += 1;
    }
    if chars.get(*at) != Some(&'=') {
        return (name, String::new());
    }
    *at += 1;
    let mut value = String::new();
    loop {
        while *at < chars.len() && chars[*at].is_whitespace() {
            *at += 1;
        }
        match chars.get(*at) {
            Some('{') => {
                *at += 1;
                let mut depth = 1_usize;
                while *at < chars.len() && depth > 0 {
                    let character = chars[*at];
                    *at += 1;
                    if character == '{' {
                        depth += 1;
                    } else if character == '}' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    value.push(character);
                }
            }
            Some('"') => {
                *at += 1;
                while *at < chars.len() && chars[*at] != '"' {
                    value.push(chars[*at]);
                    *at += 1;
                }
                if *at < chars.len() {
                    *at += 1;
                }
            }
            Some(_) => {
                let token_start = *at;
                while *at < chars.len()
                    && !chars[*at].is_whitespace()
                    && chars[*at] != ','
                    && chars[*at] != close
                    && chars[*at] != '#'
                {
                    *at += 1;
                }
                let token: String = chars[token_start..*at].iter().collect();
                if let Some((_, replacement)) = macros
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(&token))
                {
                    value.push_str(replacement);
                } else {
                    value.push_str(&token);
                }
            }
            None => break,
        }
        while *at < chars.len() && chars[*at].is_whitespace() {
            *at += 1;
        }
        if chars.get(*at) == Some(&'#') {
            *at += 1;
            continue;
        }
        break;
    }
    (name, value)
}

// ---- EndNote XML ----------------------------------------------------------

fn read_endnote(input: &[u8]) -> Result<String, ConvertError> {
    let text = decode_text(input)?;
    let mut reader = XmlReader::from_str(&text);
    let mut body = String::new();
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::Start(element) if local_name(&element.name()) == "record" => {
                let mut title = String::new();
                let mut authors = Vec::new();
                let mut year = String::new();
                let mut secondary = String::new();
                let mut pages = String::new();
                let mut abstract_text = String::new();
                let mut current = String::new();
                let mut depth = 1_usize;
                loop {
                    match reader.read_event().map_err(xml_error)? {
                        Event::Eof => break,
                        Event::Start(element) => {
                            depth += 1;
                            current = local_name(&element.name()).to_owned();
                        }
                        Event::End(_) => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            current.clear();
                        }
                        Event::Text(element) => {
                            let value = element.xml10_content();
                            match current.as_str() {
                                "title" => title.push_str(&value),
                                "author" => authors.push(value.trim().to_owned()),
                                "year" => year.push_str(&value),
                                "secondary-title" => secondary.push_str(&value),
                                "pages" => pages.push_str(&value),
                                "abstract" => abstract_text.push_str(&value),
                                _ => {}
                            }
                        }
                        Event::GeneralRef(element) => {
                            let mut value = String::new();
                            push_ref(&mut value, element);
                            match current.as_str() {
                                "title" => title.push_str(&value),
                                "author" => authors.push(value.trim().to_owned()),
                                "year" => year.push_str(&value),
                                "secondary-title" => secondary.push_str(&value),
                                "pages" => pages.push_str(&value),
                                "abstract" => abstract_text.push_str(&value),
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                let title = title.trim();
                if title.is_empty() && authors.is_empty() {
                    continue;
                }
                let mut line = format!("<p><strong>{}</strong>", escape_html(title));
                if !authors.is_empty() {
                    line.push_str(&format!(" — {}", escape_html(&authors.join(", "))));
                }
                if !year.trim().is_empty() {
                    line.push_str(&format!(" ({})", escape_html(year.trim())));
                }
                if !secondary.trim().is_empty() {
                    line.push_str(&format!(". <em>{}</em>", escape_html(secondary.trim())));
                }
                if !pages.trim().is_empty() {
                    line.push_str(&format!(". pp. {}", escape_html(pages.trim())));
                }
                if !abstract_text.trim().is_empty() {
                    line.push_str(&format!(". {}", escape_html(abstract_text.trim())));
                }
                line.push_str("</p>");
                body.push_str(&line);
            }
            _ => {}
        }
    }
    if !body.is_empty() {
        body = format!("<h2>References</h2>{body}");
    }
    Ok(html_document(&body))
}

// ---- RIS ------------------------------------------------------------------

fn read_ris(input: &str) -> String {
    let mut records: Vec<Vec<(String, String)>> = Vec::new();
    let mut current: Vec<(String, String)> = Vec::new();
    for line in input.lines() {
        let bytes = line.as_bytes();
        if bytes.len() >= 5 && bytes[2] == b' ' && bytes[3] == b' ' && bytes[4] == b'-' {
            let tag = line[..2].to_ascii_uppercase();
            let start = if bytes.get(5) == Some(&b' ') { 6 } else { 5 };
            let value = line.get(start..).unwrap_or("").trim().to_owned();
            if tag == "TY" {
                current.clear();
            }
            if tag == "ER" {
                if !current.is_empty() {
                    records.push(std::mem::take(&mut current));
                }
                continue;
            }
            current.push((tag, value));
        } else if let Some((_, value)) = current.last_mut() {
            if !line.trim().is_empty() {
                value.push(' ');
                value.push_str(line.trim());
            }
        }
    }
    if !current.is_empty() {
        records.push(current);
    }
    let mut body = String::new();
    if !records.is_empty() {
        body.push_str("<h2>References</h2>");
    }
    for record in &records {
        let get = |tag: &str| -> Vec<&str> {
            record
                .iter()
                .filter(|(key, _)| key == tag)
                .map(|(_, value)| value.as_str())
                .collect()
        };
        let title = get("TI")
            .into_iter()
            .chain(get("T1"))
            .next()
            .unwrap_or("")
            .to_owned();
        let authors: Vec<&str> = get("AU")
            .into_iter()
            .chain(get("A1"))
            .chain(get("A2"))
            .collect();
        let year = get("PY")
            .into_iter()
            .chain(get("Y1"))
            .chain(get("DA"))
            .next()
            .unwrap_or("")
            .to_owned();
        let venue = get("JO")
            .into_iter()
            .chain(get("JF"))
            .chain(get("T2"))
            .next()
            .unwrap_or("")
            .to_owned();
        let mut line = format!("<p><strong>{}</strong>", escape_html(&title));
        if !authors.is_empty() {
            line.push_str(&format!(" — {}", escape_html(&authors.join(", "))));
        }
        if !year.is_empty() {
            line.push_str(&format!(" ({})", escape_html(&year)));
        }
        if !venue.is_empty() {
            line.push_str(&format!(". <em>{}</em>", escape_html(&venue)));
        }
        if let Some(abstract_text) = get("AB").first() {
            line.push_str(&format!(". {}", escape_html(abstract_text)));
        }
        line.push_str("</p>");
        body.push_str(&line);
    }
    html_document(&body)
}

// ---- JATS / BITS XML ------------------------------------------------------

fn read_jats(input: &[u8]) -> Result<String, ConvertError> {
    let text = decode_text(input)?;
    let mut reader = XmlReader::from_str(&text);
    let mut body = String::new();
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => break,
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                match name.as_str() {
                    "article" | "article-meta" | "front" | "body" | "back" => {
                        jats_children(&mut reader, &name, &mut body, 0)?;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(html_document(&body))
}

fn jats_children(
    reader: &mut XmlReader<&[u8]>,
    end: &str,
    out: &mut String,
    depth: usize,
) -> Result<(), ConvertError> {
    loop {
        match reader.read_event().map_err(xml_error)? {
            Event::Eof => return Ok(()),
            Event::End(element) if local_name(&element.name()) == end => return Ok(()),
            Event::Start(element) => {
                let name = local_name(&element.name()).to_owned();
                jats_start(reader, &element, &name, out, depth)?;
            }
            Event::Empty(element) => {
                let name = local_name(&element.name()).to_owned();
                if name == "break" {
                    out.push_str("<br>");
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

fn jats_start(
    reader: &mut XmlReader<&[u8]>,
    element: &BytesStart<'_>,
    name: &str,
    out: &mut String,
    depth: usize,
) -> Result<(), ConvertError> {
    match name {
        "article-title" => {
            let title = plain_text(reader, "article-title")?;
            if !title.trim().is_empty() {
                out.push_str(&format!("<h1>{}</h1>", escape_html(title.trim())));
            }
        }
        "title" => {
            let title = plain_text(reader, "title")?;
            if !title.trim().is_empty() {
                let level = (depth + 2).clamp(2, 6);
                out.push_str(&format!(
                    "<h{level}>{}</h{level}>",
                    escape_html(title.trim())
                ));
            }
        }
        "p" => {
            let mut inner = String::new();
            jats_children(reader, "p", &mut inner, depth)?;
            out.push_str(&format!("<p>{inner}</p>"));
        }
        "bold" => {
            let mut inner = String::new();
            jats_children(reader, "bold", &mut inner, depth)?;
            out.push_str(&format!("<strong>{inner}</strong>"));
        }
        "italic" => {
            let mut inner = String::new();
            jats_children(reader, "italic", &mut inner, depth)?;
            out.push_str(&format!("<em>{inner}</em>"));
        }
        "monospace" => {
            let mut inner = String::new();
            jats_children(reader, "monospace", &mut inner, depth)?;
            out.push_str(&format!("<code>{inner}</code>"));
        }
        "underline" => {
            let mut inner = String::new();
            jats_children(reader, "underline", &mut inner, depth)?;
            out.push_str(&format!("<u>{inner}</u>"));
        }
        "sup" => {
            let mut inner = String::new();
            jats_children(reader, "sup", &mut inner, depth)?;
            out.push_str(&format!("<sup>{inner}</sup>"));
        }
        "sub" => {
            let mut inner = String::new();
            jats_children(reader, "sub", &mut inner, depth)?;
            out.push_str(&format!("<sub>{inner}</sub>"));
        }
        "ext-link" => {
            let href = attr(element, "href").unwrap_or_default();
            let mut inner = String::new();
            jats_children(reader, "ext-link", &mut inner, depth)?;
            out.push_str(&format!("<a href=\"{}\">{inner}</a>", escape_attr(&href)));
        }
        "xref" => {
            let href = attr(element, "rid").unwrap_or_default();
            let mut inner = String::new();
            jats_children(reader, "xref", &mut inner, depth)?;
            out.push_str(&format!("<a href=\"#{}\">{inner}</a>", escape_attr(&href)));
        }
        "list" => {
            let mut inner = String::new();
            jats_children(reader, "list", &mut inner, depth)?;
            out.push_str(&format!("<ul>{inner}</ul>"));
        }
        "list-item" => {
            let mut inner = String::new();
            jats_children(reader, "list-item", &mut inner, depth)?;
            out.push_str(&format!("<li>{inner}</li>"));
        }
        "sec" => {
            let mut inner = String::new();
            jats_children(reader, "sec", &mut inner, depth + 1)?;
            out.push_str(&format!("<section>{inner}</section>"));
        }
        "abstract" => {
            let mut inner = String::new();
            jats_children(reader, "abstract", &mut inner, depth)?;
            out.push_str(&format!("<section><h2>Abstract</h2>{inner}</section>"));
        }
        "table-wrap" => {
            let mut inner = String::new();
            jats_children(reader, "table-wrap", &mut inner, depth)?;
            out.push_str(&format!("<div class=\"table\">{inner}</div>"));
        }
        "table" => {
            let mut inner = String::new();
            jats_children(reader, "table", &mut inner, depth)?;
            out.push_str(&format!("<table>{inner}</table>"));
        }
        "tr" => {
            let mut inner = String::new();
            jats_children(reader, "tr", &mut inner, depth)?;
            out.push_str(&format!("<tr>{inner}</tr>"));
        }
        "td" => {
            let mut inner = String::new();
            jats_children(reader, "td", &mut inner, depth)?;
            out.push_str(&format!("<td>{inner}</td>"));
        }
        "th" => {
            let mut inner = String::new();
            jats_children(reader, "th", &mut inner, depth)?;
            out.push_str(&format!("<th>{inner}</th>"));
        }
        "caption" => {
            let mut inner = String::new();
            jats_children(reader, "caption", &mut inner, depth)?;
            out.push_str(&format!("<p><strong>{inner}</strong></p>"));
        }
        "disp-quote" => {
            let mut inner = String::new();
            jats_children(reader, "disp-quote", &mut inner, depth)?;
            out.push_str(&format!("<blockquote>{inner}</blockquote>"));
        }
        "code" => {
            let code = plain_text(reader, "code")?;
            out.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&code)));
        }
        "ref-list" => {
            let mut inner = String::new();
            jats_children(reader, "ref-list", &mut inner, depth)?;
            out.push_str(&format!("<section><h2>References</h2>{inner}</section>"));
        }
        "ref" => {
            let mut inner = String::new();
            jats_children(reader, "ref", &mut inner, depth)?;
            out.push_str(&format!("<p>{inner}</p>"));
        }
        "label" => {
            let mut inner = String::new();
            jats_children(reader, "label", &mut inner, depth)?;
            out.push_str(&format!("<strong>{inner}</strong>"));
        }
        "uri" => {
            let url = plain_text(reader, "uri")?;
            let url = url.trim();
            out.push_str(&format!(
                "<a href=\"{}\">{}</a>",
                escape_attr(url),
                escape_html(url)
            ));
        }
        "break" => out.push_str("<br>"),
        _ => jats_children(reader, name, out, depth)?,
    }
    Ok(())
}

// ---- Org and Djot ---------------------------------------------------------

fn read_org(input: &str) -> String {
    let html = orgize::Org::parse(input).to_html();
    html_document(&html)
}

fn read_djot(input: &str) -> String {
    let html = jotdown::html::render_to_string(jotdown::Parser::new(input));
    html_document(&html)
}

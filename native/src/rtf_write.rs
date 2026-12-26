// SPDX-License-Identifier: GPL-2.0-or-later

//! RTF writer for HTML.
//!
//! Converts the HTML produced by the office, markup, RTF, LaTeX and ebook
//! readers into a Rich Text Format document with headings, paragraphs, inline
//! bold/italic/underline, lists and simple tables. It is a structural writer,
//! not a full RTF layout engine.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

fn escape_rtf(text: &str, out: &mut String) {
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\line "),
            '\r' => {}
            '\t' => out.push_str("\\tab "),
            character if (character as u32) < 0x20 => {}
            character if character.is_ascii() => out.push(character),
            character => {
                let mut units = [0u16; 2];
                for unit in character.encode_utf16(&mut units).iter() {
                    out.push_str(&format!("\\u{}?", *unit as i16));
                }
            }
        }
    }
}

fn collapse_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_space = false;
    for character in text.chars() {
        if character.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(character);
            last_space = false;
        }
    }
    out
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

fn render_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => {
            let text = collapse_text(&contents.borrow());
            escape_rtf(&text, out);
        }
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push_str("\\line "),
                "b" | "strong" => wrap_inline(node, out, "\\b "),
                "i" | "em" => wrap_inline(node, out, "\\i "),
                "u" | "ins" => wrap_inline(node, out, "\\ul "),
                "s" | "del" | "strike" => wrap_inline(node, out, "\\strike "),
                "code" | "tt" | "kbd" | "samp" => wrap_inline(node, out, "\\f1 "),
                "sup" => wrap_inline(node, out, "\\super "),
                "sub" => wrap_inline(node, out, "\\sub "),
                "img" => {
                    let alt = node
                        .children
                        .borrow()
                        .iter()
                        .map(node_text)
                        .collect::<String>();
                    escape_rtf(&alt, out);
                }
                _ => render_inline_children(node, out),
            }
        }
        _ => {}
    }
}

fn wrap_inline(node: &Handle, out: &mut String, control: &str) {
    let mut content = String::new();
    render_inline_children(node, &mut content);
    if content.trim().is_empty() {
        return;
    }
    out.push('{');
    out.push_str(control);
    out.push_str(&content);
    out.push('}');
}

fn render_inline_children(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_inline(child, out);
    }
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

fn flush_paragraph(buffer: &mut String, out: &mut String) {
    let content = buffer.trim();
    if !content.is_empty() {
        out.push_str("\\pard ");
        out.push_str(content);
        out.push_str("\\par\n");
    }
    buffer.clear();
}

fn render_blocks(node: &Handle, out: &mut String) {
    let mut inline_buffer = String::new();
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
            flush_paragraph(&mut inline_buffer, out);
            render_block(child, &local, out);
        } else {
            render_inline(child, &mut inline_buffer);
        }
    }
    flush_paragraph(&mut inline_buffer, out);
}

fn render_block(node: &Handle, local: &str, out: &mut String) {
    match local {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = local[1..].parse::<u8>().unwrap_or(1);
            let size = match level {
                1 => 32,
                2 => 28,
                3 => 26,
                _ => 24,
            };
            let mut content = String::new();
            render_inline_children(node, &mut content);
            let content = content.trim();
            if !content.is_empty() {
                out.push_str(&format!(
                    "\\pard\\sb240\\sa120\\fs{size}\\b {content}\\b0\\par\n"
                ));
            }
        }
        "p" => {
            let mut content = String::new();
            render_inline_children(node, &mut content);
            let content = content.trim();
            if !content.is_empty() {
                out.push_str("\\pard ");
                out.push_str(content);
                out.push_str("\\par\n");
            }
        }
        "div" | "section" | "article" | "body" => render_blocks(node, out),
        "blockquote" => {
            let mut content = String::new();
            render_inline_children(node, &mut content);
            let content = content.trim();
            if !content.is_empty() {
                out.push_str("\\pard\\li720 ");
                out.push_str(content);
                out.push_str("\\par\n");
            }
        }
        "ul" | "ol" => {
            let ordered = local == "ol";
            let mut index = 1;
            for child in node.children.borrow().iter() {
                if let NodeData::Element { name, .. } = &child.data {
                    if name.local.to_string().eq_ignore_ascii_case("li") {
                        let mut content = String::new();
                        render_inline_children(child, &mut content);
                        let content = content.trim();
                        if !content.is_empty() {
                            let marker = if ordered {
                                format!("{index}.\\tab ")
                            } else {
                                "\\bullet\\tab ".to_owned()
                            };
                            out.push_str(&format!(
                                "\\pard\\li360\\fi-360 {marker}{content}\\par\n"
                            ));
                        }
                        index += 1;
                    }
                }
            }
        }
        "table" => render_table(node, out),
        "pre" => {
            let text = node_text(node);
            let text = text.trim_matches('\n');
            if !text.is_empty() {
                out.push_str("\\pard\\f1 ");
                escape_rtf(text, out);
                out.push_str("\\par\n");
            }
        }
        "hr" => out.push_str("\\pard\\brdrb\\brdrs\\brdrw10\\par\n"),
        _ => render_blocks(node, out),
    }
}

fn collect_rows(node: &Handle, rows: &mut Vec<Vec<String>>) {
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

fn collect_cells(node: &Handle, row: &mut Vec<String>) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if matches!(local.as_str(), "td" | "th") {
            let mut content = String::new();
            render_inline_children(node, &mut content);
            row.push(content.trim().to_owned());
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_cells(child, row);
    }
}

fn render_table(node: &Handle, out: &mut String) {
    let mut rows = Vec::new();
    collect_rows(node, &mut rows);
    if rows.is_empty() {
        return;
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    for row in rows {
        out.push_str("\\trowd");
        for column in 1..=columns {
            out.push_str(&format!("\\cellx{}", column * 2000));
        }
        out.push('\n');
        for column in 0..columns {
            let cell = row.get(column).map(String::as_str).unwrap_or("");
            out.push_str("\\pard\\intbl ");
            out.push_str(cell);
            out.push_str("\\cell ");
        }
        out.push_str("\\row\n");
    }
    out.push_str("\\pard\n");
}

pub(crate) fn convert(input_name: &str, html: &str) -> Result<Vec<ConvertedFile>, ConvertError> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut body = String::new();
    render_blocks(&dom.document, &mut body);
    let mut output = String::from(
        "{\\rtf1\\ansi\\ansicpg1252\\deff0{\\fonttbl{\\f0\\froman Times New Roman;}{\\f1\\fmodern Courier New;}}\\viewkind4\\uc1\\pard\\f0\\fs24 ",
    );
    output.push_str(&body);
    output.push('}');
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Rtf.extension()),
        bytes: output.into_bytes(),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;

    #[test]
    fn writes_rtf_from_html() {
        let html = b"<h1>Title</h1><p>Hello <b>bold</b> and <i>italic</i>.</p><ul><li>One</li><li>Two</li></ul><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>";
        let rtf = convert_bytes("page.html", html, OutputFormat::Rtf).unwrap();
        assert_eq!(rtf[0].name, std::path::PathBuf::from("page.rtf"));
        let text = String::from_utf8(rtf[0].bytes.clone()).unwrap();
        assert!(text.starts_with("{\\rtf1"), "{text}");
        assert!(text.contains("\\b Title"), "{text}");
        assert!(text.contains("{\\b bold}"), "{text}");
        assert!(text.contains("{\\i italic}"), "{text}");
        assert!(text.contains("\\bullet\\tab One"), "{text}");
        assert!(text.contains("\\trowd"), "{text}");
        assert!(text.ends_with('}'), "{text}");
    }

    #[test]
    fn converts_text_markdown_and_docx_to_rtf() {
        let text = convert_bytes("note.txt", b"Hello\nWorld", OutputFormat::Rtf).unwrap();
        let rtf = String::from_utf8(text[0].bytes.clone()).unwrap();
        assert!(rtf.contains("Hello"), "{rtf}");
        assert!(rtf.contains("World"), "{rtf}");

        let markdown = convert_bytes("note.md", b"# Title\n\nBody", OutputFormat::Rtf).unwrap();
        let rtf = String::from_utf8(markdown[0].bytes.clone()).unwrap();
        assert!(rtf.contains("\\b Title"), "{rtf}");

        let docx_bytes =
            std::fs::read(crate::test_support::fixture_path("sample-office.docx")).unwrap();
        let docx = convert_bytes("report.docx", &docx_bytes, OutputFormat::Rtf).unwrap();
        let rtf = String::from_utf8(docx[0].bytes.clone()).unwrap();
        assert!(rtf.starts_with("{\\rtf1"), "{rtf}");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! BBCode writer for HTML.
//!
//! Follows pandoc's official BBCode writer shape: headings become underline
//! and bold combinations, paragraphs are separated by blank lines, lists use
//! `[list]`/`[*]`, tables use `[table]`/`[tr]`/`[th]`/`[td]`, and inline
//! emphasis maps to `[b]`, `[i]`, `[u]` and `[s]`.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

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

fn render_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&collapse_text(&contents.borrow())),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push('\n'),
                "b" | "strong" => wrap_inline(node, out, "[b]", "[/b]"),
                "i" | "em" => wrap_inline(node, out, "[i]", "[/i]"),
                "u" | "ins" => wrap_inline(node, out, "[u]", "[/u]"),
                "s" | "del" | "strike" => wrap_inline(node, out, "[s]", "[/s]"),
                "code" | "tt" | "kbd" | "samp" => out.push_str(&node_text(node)),
                "a" => {
                    let href = attribute(node, "href").unwrap_or_default();
                    let mut content = String::new();
                    render_inline_children(node, &mut content);
                    let content = content.trim();
                    if let Some(address) = href.strip_prefix("mailto:") {
                        if content == address {
                            out.push_str(&format!("[email]{address}[/email]"));
                        } else {
                            out.push_str(&format!("[email={address}]{content}[/email]"));
                        }
                    } else if href.is_empty() {
                        out.push_str(&format!("[url]{content}[/url]"));
                    } else {
                        out.push_str(&format!("[url={href}]{content}[/url]"));
                    }
                }
                "img" => {
                    let src = attribute(node, "src").unwrap_or_default();
                    let alt = attribute(node, "alt")
                        .or_else(|| attribute(node, "title"))
                        .unwrap_or_default();
                    let mut tag = String::from("[img");
                    if !alt.is_empty() {
                        tag.push_str(&format!(" alt=\"{alt}\""));
                    }
                    if let Some(width) = attribute(node, "width") {
                        if width.chars().all(|c| c.is_ascii_digit()) {
                            tag.push_str(&format!(" width=\"{width}\""));
                        }
                    }
                    if let Some(height) = attribute(node, "height") {
                        if height.chars().all(|c| c.is_ascii_digit()) {
                            tag.push_str(&format!(" height=\"{height}\""));
                        }
                    }
                    tag.push(']');
                    out.push_str(&tag);
                    out.push_str(&src);
                    out.push_str("[/img]");
                }
                _ => render_inline_children(node, out),
            }
        }
        _ => {}
    }
}

fn wrap_inline(node: &Handle, out: &mut String, open: &str, close: &str) {
    let mut content = String::new();
    render_inline_children(node, &mut content);
    if content.trim().is_empty() {
        return;
    }
    out.push_str(open);
    out.push_str(&content);
    out.push_str(close);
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

fn render_blocks(node: &Handle, out: &mut Vec<String>) {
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
            let content = inline_buffer.trim();
            if !content.is_empty() {
                out.push(content.to_owned());
            }
            inline_buffer.clear();
            render_block(child, &local, out);
        } else {
            render_inline(child, &mut inline_buffer);
        }
    }
    let content = inline_buffer.trim();
    if !content.is_empty() {
        out.push(content.to_owned());
    }
}

fn render_block(node: &Handle, local: &str, out: &mut Vec<String>) {
    match local {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = local[1..].parse::<u8>().unwrap_or(1);
            let mut content = String::new();
            render_inline_children(node, &mut content);
            let content = content.trim();
            if content.is_empty() {
                return;
            }
            let rendered = match level {
                1 => format!("[u][b]{content}[/b][/u]"),
                2 => format!("[b]{content}[/b]"),
                3 => format!("[u]{content}[/u]"),
                _ => content.to_owned(),
            };
            out.push(rendered);
        }
        "p" => {
            let mut content = String::new();
            render_inline_children(node, &mut content);
            let content = content.trim();
            if !content.is_empty() {
                out.push(content.to_owned());
            }
        }
        "div" | "section" | "article" | "html" | "body" => render_blocks(node, out),
        "blockquote" => {
            let mut inner = Vec::new();
            render_blocks(node, &mut inner);
            if !inner.is_empty() {
                out.push(format!("[quote]\n{}\n[/quote]", inner.join("\n\n")));
            }
        }
        "ul" | "ol" => {
            let mut items = Vec::new();
            for child in node.children.borrow().iter() {
                if let NodeData::Element { name, .. } = &child.data {
                    if name.local.to_string().eq_ignore_ascii_case("li") {
                        let mut content = String::new();
                        render_inline_children(child, &mut content);
                        let content = content.trim();
                        if !content.is_empty() {
                            items.push(format!("[*]{content}"));
                        }
                    }
                }
            }
            if !items.is_empty() {
                let open = if local == "ol" { "[list=1]" } else { "[list]" };
                out.push(format!("{open}\n{}\n[/list]", items.join("\n")));
            }
        }
        "table" => {
            let mut rows = Vec::new();
            collect_rows(node, &mut rows);
            if !rows.is_empty() {
                let mut rendered = String::from("[table]\n");
                for (index, row) in rows.iter().enumerate() {
                    let tag = if index == 0 { "th" } else { "td" };
                    rendered.push_str("[tr]");
                    for cell in row {
                        rendered.push_str(&format!("[{tag}]{cell}[/{tag}]"));
                    }
                    rendered.push_str("[/tr]\n");
                }
                rendered.push_str("[/table]");
                out.push(rendered);
            }
        }
        "pre" => {
            let text = node_text(node);
            let text = text.trim_matches('\n');
            if !text.is_empty() {
                out.push(format!("[code]\n{text}\n[/code]"));
            }
        }
        "hr" => out.push("* * *".to_owned()),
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

pub(crate) fn convert(input_name: &str, html: &str) -> Result<Vec<ConvertedFile>, ConvertError> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut blocks = Vec::new();
    render_blocks(&dom.document, &mut blocks);
    let output = blocks.join("\n\n");
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Bbcode.extension()),
        bytes: output.into_bytes(),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;

    #[test]
    fn writes_bbcode_from_html() {
        let html = b"<h1>Title</h1><p>Hello <b>bold</b> and <i>italic</i> and <a href=\"https://example.com\">link</a>.</p><ul><li>One</li><li>Two</li></ul><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>";
        let bbcode = convert_bytes("page.html", html, OutputFormat::Bbcode).unwrap();
        assert_eq!(bbcode[0].name, std::path::PathBuf::from("page.bbcode"));
        let text = String::from_utf8(bbcode[0].bytes.clone()).unwrap();
        assert!(text.contains("[u][b]Title[/b][/u]"), "{text}");
        assert!(text.contains("[b]bold[/b]"), "{text}");
        assert!(text.contains("[i]italic[/i]"), "{text}");
        assert!(
            text.contains("[url=https://example.com]link[/url]"),
            "{text}"
        );
        assert!(text.contains("[list]\n[*]One\n[*]Two\n[/list]"), "{text}");
        assert!(
            text.contains("[table]\n[tr][th]A[/th][th]B[/th][/tr]"),
            "{text}"
        );
    }

    #[test]
    fn converts_markdown_and_text_to_bbcode() {
        let markdown = convert_bytes("note.md", b"# Title\n\nBody", OutputFormat::Bbcode).unwrap();
        let text = String::from_utf8(markdown[0].bytes.clone()).unwrap();
        assert!(text.contains("[u][b]Title[/b][/u]"), "{text}");
        assert!(text.contains("Body"), "{text}");

        let plain = convert_bytes("note.txt", b"Hello", OutputFormat::Bbcode).unwrap();
        assert_eq!(
            String::from_utf8(plain[0].bytes.clone()).unwrap(),
            "[code]\nHello\n[/code]"
        );
    }
}

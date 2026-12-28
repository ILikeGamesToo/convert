// SPDX-License-Identifier: GPL-2.0-or-later

//! AsciiDoc reader.
//!
//! Reads the structural subset of modern AsciiDoc: headings, paragraphs,
//! bulleted, numbered and description lists, listing/literal/quote/example
//! blocks, tables, admonitions, comments and inline emphasis and links.

use super::wiki::{
    build_list_tree, convert_inline_with_rules, render_list_tree, InlineRule, LinkStyle, ListItem,
    ListTag,
};
use super::{escape_html, html_document};

fn rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "**",
            close: "**",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "++",
            close: "++",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "*",
            close: "*",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "_",
            close: "_",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "`",
            close: "`",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "^",
            close: "^",
            html_open: "<sup>",
            html_close: "</sup>",
            verbatim: false,
        },
        InlineRule {
            open: "~",
            close: "~",
            html_open: "<sub>",
            html_close: "</sub>",
            verbatim: false,
        },
        InlineRule {
            open: "#",
            close: "#",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
    ]
}

fn inline(text: &str) -> String {
    convert_inline_with_rules(text, rules(), LinkStyle::AsciiDoc)
}

fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|character| *character == ' ')
        .count()
}

fn heading(line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim();
    let count = trimmed
        .chars()
        .take_while(|&character| character == '=')
        .count();
    if count == 0 || count > 6 {
        return None;
    }
    let rest = trimmed[count..].trim();
    if rest.is_empty() {
        return None;
    }
    Some((count as u8, rest.to_owned()))
}

fn list_marker(line: &str) -> Option<(usize, ListTag, String)> {
    let indent = indent_of(line);
    let rest = &line[indent..];
    for marker in ["* ", "- "] {
        if let Some(content) = rest.strip_prefix(marker) {
            return Some((indent, ListTag::Ul, content.to_owned()));
        }
    }
    if let Some(content) = rest.strip_prefix(". ") {
        return Some((indent, ListTag::Ol, content.to_owned()));
    }
    let bytes = rest.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_digit() && bytes[1] == b'.' && bytes[2] == b' ' {
        return Some((indent, ListTag::Ol, rest[3..].to_owned()));
    }
    None
}

fn description_item(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim();
    let position = trimmed.find("::")?;
    let term = trimmed[..position].trim();
    if term.is_empty() || term.contains(' ') && term.len() > 40 {
        return None;
    }
    let definition = trimmed[position + 2..].trim();
    Some((term.to_owned(), definition.to_owned()))
}

fn is_delimiter(line: &str, marker: &str) -> bool {
    line.trim() == marker
}

fn collect_until(lines: &[&str], start: usize, marker: &str) -> (Vec<String>, usize) {
    let mut collected = Vec::new();
    let mut index = start;
    while index < lines.len() {
        if is_delimiter(lines[index], marker) {
            index += 1;
            break;
        }
        collected.push(lines[index].to_owned());
        index += 1;
    }
    (collected, index)
}

pub(crate) fn to_html(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let mut body = String::new();
    let mut index = 0;
    let mut pending_source_lang = String::new();
    let mut pending_header = false;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if trimmed.starts_with("////") {
            index += 1;
            while index < lines.len() && !lines[index].trim().starts_with("////") {
                index += 1;
            }
            if index < lines.len() {
                index += 1;
            }
            continue;
        }
        if trimmed.starts_with("//") {
            index += 1;
            continue;
        }
        if trimmed.starts_with(':') && trimmed.matches(':').count() >= 2 {
            index += 1;
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let attribute = &trimmed[1..trimmed.len() - 1];
            if let Some(rest) = attribute.strip_prefix("source") {
                pending_source_lang = rest
                    .trim_start_matches(',')
                    .trim()
                    .trim_matches('"')
                    .to_owned();
            }
            if attribute.contains("header") {
                pending_header = true;
            }
            index += 1;
            continue;
        }
        if is_delimiter(line, "----") {
            let (code, next) = collect_until(&lines, index + 1, "----");
            let code = code.join("\n");
            if pending_source_lang.is_empty() {
                body.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&code)));
            } else {
                body.push_str(&format!(
                    "<pre><code class=\"language-{}\">{}</code></pre>",
                    escape_html(&pending_source_lang),
                    escape_html(&code)
                ));
            }
            pending_source_lang.clear();
            index = next;
            continue;
        }
        if is_delimiter(line, "....") {
            let (code, next) = collect_until(&lines, index + 1, "....");
            body.push_str(&format!("<pre>{}</pre>", escape_html(&code.join("\n"))));
            index = next;
            continue;
        }
        if is_delimiter(line, "____") {
            let (quote, next) = collect_until(&lines, index + 1, "____");
            let mut inner = String::new();
            for paragraph in quote.join("\n").split("\n\n") {
                let text = paragraph.trim();
                if !text.is_empty() {
                    inner.push_str(&format!("<p>{}</p>", inline(text)));
                }
            }
            body.push_str(&format!("<blockquote>{inner}</blockquote>"));
            index = next;
            continue;
        }
        if is_delimiter(line, "====") {
            let (example, next) = collect_until(&lines, index + 1, "====");
            let inner = to_html(&example.join("\n"));
            let start = inner.find("<body>").map(|position| position + 6);
            let end = inner.rfind("</body>");
            if let (Some(start), Some(end)) = (start, end) {
                body.push_str(&inner[start..end]);
            }
            index = next;
            continue;
        }
        if trimmed == "|===" {
            let mut rows: Vec<Vec<String>> = Vec::new();
            index += 1;
            while index < lines.len() && lines[index].trim() != "|===" {
                let current = lines[index].trim();
                if current.starts_with('|') {
                    let cells: Vec<String> = current
                        .trim_start_matches('|')
                        .split('|')
                        .map(|cell| cell.trim().to_owned())
                        .collect();
                    rows.push(cells);
                }
                index += 1;
            }
            if index < lines.len() {
                index += 1;
            }
            let header_rows = if pending_header { 1 } else { 0 };
            pending_header = false;
            body.push_str(&render_table(&rows, header_rows));
            continue;
        }
        if let Some((level, text)) = heading(line) {
            body.push_str(&format!("<h{level}>{}</h{level}>", inline(&text)));
            index += 1;
            continue;
        }
        if trimmed == "'''" {
            body.push_str("<hr>");
            index += 1;
            continue;
        }
        let admonition = [
            ("NOTE:", "Note"),
            ("TIP:", "Tip"),
            ("IMPORTANT:", "Important"),
            ("WARNING:", "Warning"),
            ("CAUTION:", "Caution"),
        ]
        .iter()
        .find_map(|(prefix, label)| trimmed.strip_prefix(prefix).map(|rest| (*label, rest)));
        if let Some((label, rest)) = admonition {
            body.push_str(&format!(
                "<blockquote><p><strong>{label}:</strong> {}</p></blockquote>",
                inline(rest.trim())
            ));
            index += 1;
            continue;
        }
        if list_marker(line).is_some() {
            let mut items = Vec::new();
            while index < lines.len() {
                if let Some((indent, tag, content)) = list_marker(lines[index]) {
                    items.push(ListItem {
                        depth: indent / 2 + 1,
                        tag,
                        content,
                    });
                    index += 1;
                } else if !lines[index].trim().is_empty()
                    && indent_of(lines[index]) > 0
                    && !lines[index].trim().starts_with("//")
                {
                    if let Some(last) = items.last_mut() {
                        last.content.push(' ');
                        last.content.push_str(lines[index].trim());
                    }
                    index += 1;
                } else {
                    break;
                }
            }
            let tree = build_list_tree(&items);
            render_list_tree(&tree, &inline, &mut body);
            continue;
        }
        if let Some((term, definition)) = description_item(line) {
            let mut entries = vec![(term, definition)];
            index += 1;
            while index < lines.len() {
                if let Some((term, definition)) = description_item(lines[index]) {
                    entries.push((term, definition));
                    index += 1;
                } else if !lines[index].trim().is_empty() && indent_of(lines[index]) > 0 {
                    if let Some(last) = entries.last_mut() {
                        if !last.1.is_empty() {
                            last.1.push(' ');
                        }
                        last.1.push_str(lines[index].trim());
                    }
                    index += 1;
                } else {
                    break;
                }
            }
            body.push_str("<dl>");
            for (term, definition) in entries {
                body.push_str(&format!(
                    "<dt>{}</dt><dd>{}</dd>",
                    inline(&term),
                    inline(&definition)
                ));
            }
            body.push_str("</dl>");
            continue;
        }
        let mut paragraph = String::new();
        while index < lines.len() {
            let current = lines[index];
            let current_trimmed = current.trim();
            if current_trimmed.is_empty() {
                break;
            }
            if !paragraph.is_empty()
                && (heading(current).is_some()
                    || list_marker(current).is_some()
                    || is_delimiter(current, "----")
                    || is_delimiter(current, "....")
                    || is_delimiter(current, "____")
                    || is_delimiter(current, "====")
                    || current_trimmed == "|==="
                    || current_trimmed == "'''"
                    || current_trimmed.starts_with("//"))
            {
                break;
            }
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(current_trimmed);
            index += 1;
        }
        if !paragraph.is_empty() {
            body.push_str(&format!("<p>{}</p>", inline(&paragraph)));
        }
    }
    html_document(&body)
}

fn render_table(rows: &[Vec<String>], header_rows: usize) -> String {
    let mut html = String::from("<table>");
    for (row_index, row) in rows.iter().enumerate() {
        html.push_str("<tr>");
        for cell in row {
            let tag = if row_index < header_rows { "th" } else { "td" };
            html.push_str(&format!("<{tag}>{}</{tag}>", inline(cell)));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table>");
    html
}

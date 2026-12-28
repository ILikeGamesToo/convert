// SPDX-License-Identifier: GPL-2.0-or-later

//! reStructuredText reader.
//!
//! Reads the structural subset pandoc's RST reader handles for ordinary
//! documents: adornment headings, paragraphs, bullet and enumerated lists,
//! definition lists, literal blocks, code directives, simple and grid tables,
//! block quotes, comments and inline emphasis, literal text and links.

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
            open: "``",
            close: "``",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "*",
            close: "*",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "`",
            close: "`",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: false,
        },
    ]
}

fn inline(text: &str) -> String {
    convert_inline_with_rules(text, rules(), LinkStyle::Rst)
}

fn is_adornment(line: &str) -> Option<char> {
    let trimmed = line.trim();
    if trimmed.len() < 3 {
        return None;
    }
    let mut chars = trimmed.chars();
    let first = chars.next()?;
    if !matches!(
        first,
        '=' | '-' | '~' | '^' | '"' | '\'' | '`' | ':' | '.' | '_' | '*' | '+' | '#'
    ) {
        return None;
    }
    if chars.all(|character| character == first) {
        Some(first)
    } else {
        None
    }
}

fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|character| *character == ' ')
        .count()
}

fn list_marker(line: &str) -> Option<(usize, ListTag, String)> {
    let indent = indent_of(line);
    let rest = &line[indent..];
    for marker in ["* ", "- ", "+ "] {
        if let Some(content) = rest.strip_prefix(marker) {
            return Some((indent, ListTag::Ul, content.to_owned()));
        }
    }
    let bytes = rest.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b'.' && bytes[2] == b' ' {
        let first = bytes[0];
        if first.is_ascii_digit() || matches!(first, b'#' | b'a' | b'A' | b'i' | b'I') {
            return Some((indent, ListTag::Ol, rest[3..].to_owned()));
        }
    }
    if bytes.len() >= 3 && bytes[1] == b')' && bytes[2] == b' ' {
        let first = bytes[0];
        if first.is_ascii_digit() || matches!(first, b'#' | b'a' | b'A' | b'i' | b'I') {
            return Some((indent, ListTag::Ol, rest[3..].to_owned()));
        }
    }
    None
}

fn is_directive(line: &str) -> bool {
    line.trim_start().starts_with(".. ")
}

fn is_grid_border(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 3
        && trimmed.starts_with('+')
        && trimmed
            .chars()
            .all(|character| matches!(character, '+' | '-' | '='))
}

fn is_simple_border(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 3 && trimmed.chars().all(|character| character == '=') && trimmed.contains(' ')
}

fn collect_indented(lines: &[&str], start: usize, base_indent: usize) -> (String, usize) {
    let mut index = start;
    let mut collected = Vec::new();
    while index < lines.len() {
        let line = lines[index];
        if line.trim().is_empty() {
            collected.push(String::new());
            index += 1;
            continue;
        }
        if indent_of(line) <= base_indent {
            break;
        }
        collected.push(line.to_owned());
        index += 1;
    }
    while collected.last().is_some_and(|line| line.trim().is_empty()) {
        collected.pop();
    }
    let min_indent = collected
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| indent_of(line))
        .min()
        .unwrap_or(0);
    let text = collected
        .iter()
        .map(|line| {
            if line.len() >= min_indent {
                line[min_indent..].to_owned()
            } else {
                line.trim_start().to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    (text, index)
}

pub(crate) fn to_html(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let mut body = String::new();
    let mut adornments: Vec<char> = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        // Overline + underline heading.
        if let Some(character) = is_adornment(line) {
            if index + 2 < lines.len()
                && !lines[index + 1].trim().is_empty()
                && is_adornment(lines[index + 2]) == Some(character)
            {
                let level = heading_level(&mut adornments, character);
                body.push_str(&format!(
                    "<h{level}>{}</h{level}>",
                    inline(lines[index + 1].trim())
                ));
                index += 3;
                continue;
            }
        }
        // Underline heading.
        if index + 1 < lines.len() && !trimmed.is_empty() {
            if let Some(character) = is_adornment(lines[index + 1]) {
                if !is_directive(line) && list_marker(line).is_none() && !is_grid_border(line) {
                    let level = heading_level(&mut adornments, character);
                    body.push_str(&format!("<h{level}>{}</h{level}>", inline(trimmed)));
                    index += 2;
                    continue;
                }
            }
        }
        if is_directive(line) {
            let directive = trimmed.trim_start_matches(".. ").trim();
            if directive.starts_with("code-block::") || directive.starts_with("code::") {
                let (code, next) = collect_indented(&lines, index + 1, indent_of(line));
                body.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&code)));
                index = next;
                continue;
            }
            if let Some(rest) = directive.strip_prefix("image::") {
                let url = rest.trim();
                body.push_str(&format!(
                    "<img src=\"{}\" alt=\"\">",
                    super::escape_html(url)
                ));
                index += 1;
                while index < lines.len() && lines[index].trim_start().starts_with(':') {
                    index += 1;
                }
                continue;
            }
            if let Some(rest) = directive.strip_prefix("_") {
                let _ = rest;
                index += 1;
                while index < lines.len() && indent_of(lines[index]) > indent_of(line) {
                    index += 1;
                }
                continue;
            }
            let admonition = [
                "note::",
                "warning::",
                "tip::",
                "important::",
                "caution::",
                "attention::",
                "danger::",
                "error::",
                "hint::",
            ]
            .iter()
            .find_map(|name| directive.strip_prefix(name).map(|rest| (*name, rest)));
            if let Some((name, rest)) = admonition {
                let label = name.trim_end_matches("::");
                let mut label = label.to_owned();
                if let Some(first) = label.get_mut(0..1) {
                    first.make_ascii_uppercase();
                }
                let (inner, next) = collect_indented(&lines, index + 1, indent_of(line));
                let mut content = rest.trim().to_owned();
                if !inner.trim().is_empty() {
                    if !content.is_empty() {
                        content.push(' ');
                    }
                    content.push_str(inner.trim());
                }
                body.push_str(&format!(
                    "<blockquote><p><strong>{label}:</strong> {}</p></blockquote>",
                    inline(&content)
                ));
                index = next;
                continue;
            }
            // Unknown directive or comment: skip it and its indented body.
            index += 1;
            while index < lines.len()
                && (lines[index].trim().is_empty() || indent_of(lines[index]) > indent_of(line))
            {
                index += 1;
            }
            continue;
        }
        if is_grid_border(line) {
            let mut rows: Vec<Vec<String>> = Vec::new();
            while index < lines.len() {
                let current = lines[index];
                if is_grid_border(current) {
                    index += 1;
                    continue;
                }
                if current.trim_start().starts_with('|') {
                    let inner = current.trim().trim_matches('|');
                    let cells: Vec<String> = inner
                        .split('|')
                        .map(|cell| cell.trim().to_owned())
                        .collect();
                    rows.push(cells);
                    index += 1;
                    continue;
                }
                break;
            }
            body.push_str(&render_table(&rows));
            continue;
        }
        if is_simple_border(line) {
            let mut rows: Vec<Vec<String>> = Vec::new();
            let mut header_rows = 0;
            let mut seen_header = false;
            while index < lines.len() {
                let current = lines[index];
                if is_simple_border(current) {
                    if !seen_header {
                        seen_header = true;
                        header_rows = rows.len();
                    }
                    index += 1;
                    continue;
                }
                if current.trim().is_empty() {
                    break;
                }
                let cells: Vec<String> = current
                    .split("  ")
                    .map(|cell| cell.trim().to_owned())
                    .filter(|cell| !cell.is_empty())
                    .collect();
                if !cells.is_empty() {
                    rows.push(cells);
                }
                index += 1;
            }
            body.push_str(&render_table_with_header(&rows, header_rows));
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
                    && !is_directive(lines[index])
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
        // Definition list: a term followed by an indented definition.
        if index + 1 < lines.len()
            && !lines[index + 1].trim().is_empty()
            && indent_of(lines[index + 1]) > indent_of(line)
            && !trimmed.starts_with(':')
        {
            let term = trimmed.to_owned();
            let (definition, next) = collect_indented(&lines, index + 1, indent_of(line));
            body.push_str(&format!(
                "<dl><dt>{}</dt><dd>{}</dd></dl>",
                inline(&term),
                inline(definition.trim())
            ));
            index = next;
            continue;
        }
        // Block quote: an indented block.
        if indent_of(line) > 0 {
            let (quote, next) = collect_indented(&lines, index, 0);
            let mut inner = String::new();
            for paragraph in quote.split("\n\n") {
                let text = paragraph.trim();
                if !text.is_empty() {
                    inner.push_str(&format!("<p>{}</p>", inline(text)));
                }
            }
            body.push_str(&format!("<blockquote>{inner}</blockquote>"));
            index = next;
            continue;
        }
        // Horizontal rule.
        if trimmed.len() >= 4
            && trimmed
                .chars()
                .all(|character| character == trimmed.chars().next().unwrap())
            && matches!(trimmed.chars().next().unwrap(), '-' | '=' | '*' | '_')
        {
            body.push_str("<hr>");
            index += 1;
            continue;
        }
        // Paragraph, possibly ending with `::` and followed by a literal block.
        let mut paragraph = String::new();
        while index < lines.len() {
            let current = lines[index];
            if current.trim().is_empty() {
                break;
            }
            if !paragraph.is_empty()
                && (is_directive(current)
                    || is_grid_border(current)
                    || is_simple_border(current)
                    || list_marker(current).is_some()
                    || is_adornment(current).is_some())
            {
                break;
            }
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(current.trim());
            index += 1;
        }
        let literal = paragraph.ends_with("::");
        if literal {
            paragraph.truncate(paragraph.len() - 2);
            if paragraph.ends_with(' ') {
                paragraph.pop();
            }
        }
        if !paragraph.trim().is_empty() {
            body.push_str(&format!("<p>{}</p>", inline(paragraph.trim())));
        }
        if literal {
            let (code, next) = collect_indented(&lines, index, 0);
            if !code.trim().is_empty() {
                body.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&code)));
            }
            index = next;
        }
    }
    html_document(&body)
}

fn heading_level(adornments: &mut Vec<char>, character: char) -> usize {
    if let Some(position) = adornments
        .iter()
        .position(|existing| *existing == character)
    {
        (position + 1).min(6)
    } else {
        adornments.push(character);
        adornments.len().min(6)
    }
}

fn render_table(rows: &[Vec<String>]) -> String {
    render_table_with_header(rows, 0)
}

fn render_table_with_header(rows: &[Vec<String>], header_rows: usize) -> String {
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

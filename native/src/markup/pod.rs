// SPDX-License-Identifier: GPL-2.0-or-later

//! Perl POD reader.

use super::{escape_html, html_document};

fn entity(name: &str) -> String {
    match name {
        "lt" => "<".to_owned(),
        "gt" => ">".to_owned(),
        "amp" => "&".to_owned(),
        "quot" => "\"".to_owned(),
        "apos" => "'".to_owned(),
        "sol" => "/".to_owned(),
        "verbar" => "|".to_owned(),
        "nbsp" => "\u{00a0}".to_owned(),
        other => {
            if let Some(hex) = other.strip_prefix("0x") {
                if let Ok(value) = u32::from_str_radix(hex, 16) {
                    if let Some(character) = char::from_u32(value) {
                        return character.to_string();
                    }
                }
            }
            if let Some(dec) = other.strip_prefix('0') {
                if let Ok(value) = dec.parse::<u32>() {
                    if let Some(character) = char::from_u32(value) {
                        return character.to_string();
                    }
                }
            }
            format!("&{other};")
        }
    }
}

fn inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        let character = chars[at];
        if matches!(character, 'B' | 'I' | 'C' | 'L' | 'E' | 'F' | 'S' | 'Z')
            && chars.get(at + 1) == Some(&'<')
        {
            let double = chars.get(at + 2) == Some(&'<');
            let start = at + if double { 3 } else { 2 };
            let close = if double { ">>" } else { ">" };
            let close_chars: Vec<char> = close.chars().collect();
            let mut end = start;
            let mut found = None;
            while end + close_chars.len() <= chars.len() {
                if chars[end..end + close_chars.len()] == close_chars[..] {
                    found = Some(end);
                    break;
                }
                end += 1;
            }
            if let Some(end) = found {
                let inner: String = chars[start..end].iter().collect();
                let rendered = match character {
                    'B' => format!("<strong>{}</strong>", escape_html(&inner)),
                    'I' => format!("<em>{}</em>", escape_html(&inner)),
                    'C' => format!("<code>{}</code>", escape_html(&inner)),
                    'F' => format!("<em>{}</em>", escape_html(&inner)),
                    'S' => "&nbsp;".to_owned(),
                    'Z' => String::new(),
                    'E' => escape_html(&entity(&inner)),
                    'L' => {
                        let (label, url) = match inner.split_once('|') {
                            Some((label, url)) => (label, url),
                            None => (inner.as_str(), inner.as_str()),
                        };
                        let href = if url.starts_with("http://")
                            || url.starts_with("https://")
                            || url.starts_with("mailto:")
                        {
                            url.to_owned()
                        } else {
                            format!("#{url}")
                        };
                        format!(
                            "<a href=\"{}\">{}</a>",
                            super::escape_html(&href),
                            escape_html(label)
                        )
                    }
                    _ => escape_html(&inner),
                };
                out.push_str(&rendered);
                at = end + close_chars.len();
                continue;
            }
        }
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            character => out.push(character),
        }
        at += 1;
    }
    out
}

pub(crate) fn to_html(input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let mut body = String::new();
    let mut index = 0;
    let mut in_begin = false;
    let mut list_items: Vec<String> = Vec::new();
    let mut in_list = false;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if in_begin {
            if trimmed.starts_with("=end") {
                in_begin = false;
            }
            index += 1;
            continue;
        }
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if trimmed.starts_with('=') {
            let (command, rest) = match trimmed.split_once(char::is_whitespace) {
                Some((command, rest)) => (command, rest.trim()),
                None => (trimmed, ""),
            };
            match command {
                "=pod" | "=cut" | "=encoding" | "=for" => {
                    index += 1;
                    continue;
                }
                "=begin" => {
                    in_begin = true;
                    index += 1;
                    continue;
                }
                "=head1" | "=head2" | "=head3" | "=head4" | "=head5" | "=head6" => {
                    let level = command[5..].parse::<u8>().unwrap_or(1);
                    body.push_str(&format!("<h{level}>{}</h{level}>", inline(rest)));
                    index += 1;
                    continue;
                }
                "=over" => {
                    in_list = true;
                    list_items.clear();
                    index += 1;
                    continue;
                }
                "=item" => {
                    let content = rest.trim_start_matches('*').trim();
                    list_items.push(content.to_owned());
                    index += 1;
                    while index < lines.len() {
                        let next = lines[index];
                        if next.trim().is_empty() || next.trim_start().starts_with('=') {
                            break;
                        }
                        if !next.starts_with(' ') && !next.starts_with('\t') {
                            break;
                        }
                        if let Some(last) = list_items.last_mut() {
                            last.push(' ');
                            last.push_str(next.trim());
                        }
                        index += 1;
                    }
                    continue;
                }
                "=back" => {
                    if in_list {
                        body.push_str("<ul>");
                        for item in list_items.drain(..) {
                            body.push_str(&format!("<li>{}</li>", inline(&item)));
                        }
                        body.push_str("</ul>");
                        in_list = false;
                    }
                    index += 1;
                    continue;
                }
                _ => {
                    index += 1;
                    continue;
                }
            }
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            let mut code = String::new();
            while index < lines.len() {
                let current = lines[index];
                if current.trim().is_empty() {
                    index += 1;
                    continue;
                }
                if !current.starts_with(' ') && !current.starts_with('\t') {
                    break;
                }
                code.push_str(current.trim_start());
                code.push('\n');
                index += 1;
            }
            body.push_str(&format!("<pre>{}</pre>", escape_html(&code)));
            continue;
        }
        let mut paragraph = String::new();
        while index < lines.len() {
            let current = lines[index];
            if current.trim().is_empty() || current.trim_start().starts_with('=') {
                break;
            }
            if current.starts_with(' ') || current.starts_with('\t') {
                break;
            }
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(current.trim());
            index += 1;
        }
        if !paragraph.is_empty() {
            body.push_str(&format!("<p>{}</p>", inline(&paragraph)));
        }
    }
    if in_list && !list_items.is_empty() {
        body.push_str("<ul>");
        for item in list_items {
            body.push_str(&format!("<li>{}</li>", inline(&item)));
        }
        body.push_str("</ul>");
    }
    html_document(&body)
}

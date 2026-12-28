// SPDX-License-Identifier: GPL-2.0-or-later

//! Line-based wiki and markup readers.
//!
//! The dialects share a block structure (headings, paragraphs, lists, tables,
//! code blocks and horizontal rules) and differ in their markers. One parser
//! handles the shared structure and each dialect supplies its own heading,
//! list, table and inline rules.

use super::{escape_html, html_document};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum WikiKind {
    MediaWiki,
    Creole,
    DokuWiki,
    Jira,
    TikiWiki,
    TWiki,
    Vimwiki,
    Haddock,
    Muse,
    T2t,
    Textile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct InlineRule {
    pub(crate) open: &'static str,
    pub(crate) close: &'static str,
    pub(crate) html_open: &'static str,
    pub(crate) html_close: &'static str,
    pub(crate) verbatim: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LinkStyle {
    None,
    BracketPipe,
    BracketPipeRev,
    BracketSpace,
    BracketDouble,
    MediaWiki,
    Angle,
    Textile,
    AsciiDoc,
    Rst,
}

fn mediawiki_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "'''''",
            close: "'''''",
            html_open: "<strong><em>",
            html_close: "</em></strong>",
            verbatim: false,
        },
        InlineRule {
            open: "'''",
            close: "'''",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "''",
            close: "''",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "{{",
            close: "}}",
            html_open: "",
            html_close: "",
            verbatim: true,
        },
        InlineRule {
            open: "<!--",
            close: "-->",
            html_open: "",
            html_close: "",
            verbatim: true,
        },
    ]
}

fn creole_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "{{{",
            close: "}}}",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "**",
            close: "**",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "//",
            close: "//",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "^^",
            close: "^^",
            html_open: "<sup>",
            html_close: "</sup>",
            verbatim: false,
        },
        InlineRule {
            open: ",,",
            close: ",,",
            html_open: "<sub>",
            html_close: "</sub>",
            verbatim: false,
        },
        InlineRule {
            open: "--",
            close: "--",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
        },
    ]
}

fn dokuwiki_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "<del>",
            close: "</del>",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
        },
        InlineRule {
            open: "<code>",
            close: "</code>",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "**",
            close: "**",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "//",
            close: "//",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "''",
            close: "''",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "^^",
            close: "^^",
            html_open: "<sup>",
            html_close: "</sup>",
            verbatim: false,
        },
        InlineRule {
            open: ",,",
            close: ",,",
            html_open: "<sub>",
            html_close: "</sub>",
            verbatim: false,
        },
    ]
}

fn jira_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "{{",
            close: "}}",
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
            open: "+",
            close: "+",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "-",
            close: "-",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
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
    ]
}

fn tikiwiki_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "===",
            close: "===",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "''",
            close: "''",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "--",
            close: "--",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
        },
        InlineRule {
            open: "~",
            close: "~",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
    ]
}

fn twiki_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "<verbatim>",
            close: "</verbatim>",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
        InlineRule {
            open: "<strike>",
            close: "</strike>",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
        },
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<strong><em>",
            html_close: "</em></strong>",
            verbatim: false,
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
            open: "=",
            close: "=",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
    ]
}

fn vimwiki_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "~~",
            close: "~~",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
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
    ]
}

fn haddock_rules() -> &'static [InlineRule] {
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
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "/",
            close: "/",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "@",
            close: "@",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
    ]
}

fn muse_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "*",
            close: "*",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "/",
            close: "/",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "_",
            close: "_",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "-",
            close: "-",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
        },
        InlineRule {
            open: "=",
            close: "=",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
    ]
}

fn t2t_rules() -> &'static [InlineRule] {
    &[
        InlineRule {
            open: "**",
            close: "**",
            html_open: "<strong>",
            html_close: "</strong>",
            verbatim: false,
        },
        InlineRule {
            open: "//",
            close: "//",
            html_open: "<em>",
            html_close: "</em>",
            verbatim: false,
        },
        InlineRule {
            open: "__",
            close: "__",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "--",
            close: "--",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
        },
        InlineRule {
            open: "`",
            close: "`",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
    ]
}

fn textile_rules() -> &'static [InlineRule] {
    &[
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
            open: "+",
            close: "+",
            html_open: "<u>",
            html_close: "</u>",
            verbatim: false,
        },
        InlineRule {
            open: "-",
            close: "-",
            html_open: "<s>",
            html_close: "</s>",
            verbatim: false,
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
            open: "@",
            close: "@",
            html_open: "<code>",
            html_close: "</code>",
            verbatim: true,
        },
    ]
}

fn rules(kind: WikiKind) -> &'static [InlineRule] {
    match kind {
        WikiKind::MediaWiki => mediawiki_rules(),
        WikiKind::Creole => creole_rules(),
        WikiKind::DokuWiki => dokuwiki_rules(),
        WikiKind::Jira => jira_rules(),
        WikiKind::TikiWiki => tikiwiki_rules(),
        WikiKind::TWiki => twiki_rules(),
        WikiKind::Vimwiki => vimwiki_rules(),
        WikiKind::Haddock => haddock_rules(),
        WikiKind::Muse => muse_rules(),
        WikiKind::T2t => t2t_rules(),
        WikiKind::Textile => textile_rules(),
    }
}

fn link_style(kind: WikiKind) -> LinkStyle {
    match kind {
        WikiKind::MediaWiki => LinkStyle::MediaWiki,
        WikiKind::Creole | WikiKind::DokuWiki | WikiKind::TikiWiki | WikiKind::Vimwiki => {
            LinkStyle::BracketPipe
        }
        WikiKind::Jira => LinkStyle::BracketPipeRev,
        WikiKind::TWiki | WikiKind::Muse => LinkStyle::BracketDouble,
        WikiKind::Haddock => LinkStyle::Angle,
        WikiKind::T2t => LinkStyle::BracketSpace,
        WikiKind::Textile => LinkStyle::Textile,
    }
}

fn starts_with(chars: &[char], at: usize, pattern: &str) -> bool {
    pattern
        .chars()
        .enumerate()
        .all(|(offset, character)| chars.get(at + offset).copied() == Some(character))
}

fn find_pattern(chars: &[char], from: usize, pattern: &str) -> Option<usize> {
    let pattern_chars: Vec<char> = pattern.chars().collect();
    if pattern_chars.is_empty() {
        return None;
    }
    let mut at = from;
    while at + pattern_chars.len() <= chars.len() {
        if chars[at..at + pattern_chars.len()] == pattern_chars[..] {
            return Some(at);
        }
        at += 1;
    }
    None
}

fn push_escaped(out: &mut String, character: char) {
    match character {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        '"' => out.push_str("&quot;"),
        character => out.push(character),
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

fn link_html(url: &str, label: &str, _style: LinkStyle) -> String {
    let label = if label.trim().is_empty() { url } else { label };
    let label_html = convert_inline_with_rules(label, &[], LinkStyle::None);
    format!("<a href=\"{}\">{}</a>", escape_attr(url.trim()), label_html)
}

fn try_link(chars: &[char], at: usize, style: LinkStyle) -> Option<(String, usize)> {
    match style {
        LinkStyle::None => None,
        LinkStyle::BracketPipe => {
            if !starts_with(chars, at, "[[") {
                return None;
            }
            let end = find_pattern(chars, at + 2, "]]")?;
            let inner: String = chars[at + 2..end].iter().collect();
            let (target, label) = match inner.split_once('|') {
                Some((target, label)) => (target, label),
                None => (inner.as_str(), inner.as_str()),
            };
            Some((link_html(target, label, style), end + 2 - at))
        }
        LinkStyle::BracketPipeRev => {
            if !starts_with(chars, at, "[") || starts_with(chars, at, "[[") {
                return None;
            }
            let end = find_pattern(chars, at + 1, "]")?;
            let inner: String = chars[at + 1..end].iter().collect();
            let (label, url) = match inner.split_once('|') {
                Some((label, url)) => (label, url),
                None => (inner.as_str(), inner.as_str()),
            };
            Some((link_html(url, label, style), end + 1 - at))
        }
        LinkStyle::BracketSpace => {
            if !starts_with(chars, at, "[") || starts_with(chars, at, "[[") {
                return None;
            }
            let end = find_pattern(chars, at + 1, "]")?;
            let inner: String = chars[at + 1..end].iter().collect();
            let mut parts = inner.split_whitespace();
            let first = parts.next()?;
            let second = parts.next();
            let (label, url) = match second {
                Some(url) => (first, url),
                None => (first, first),
            };
            Some((link_html(url, label, style), end + 1 - at))
        }
        LinkStyle::BracketDouble => {
            if !starts_with(chars, at, "[[") {
                return None;
            }
            let end = find_pattern(chars, at + 2, "]]")?;
            let inner: String = chars[at + 2..end].iter().collect();
            let (url, label) = match inner.split_once("][") {
                Some((url, label)) => (url, label),
                None => (inner.as_str(), inner.as_str()),
            };
            Some((link_html(url, label, style), end + 2 - at))
        }
        LinkStyle::MediaWiki => {
            if starts_with(chars, at, "[[") {
                let end = find_pattern(chars, at + 2, "]]")?;
                let inner: String = chars[at + 2..end].iter().collect();
                let (target, label) = match inner.split_once('|') {
                    Some((target, label)) => (target, label),
                    None => (inner.as_str(), inner.as_str()),
                };
                let href = if target.starts_with("http://")
                    || target.starts_with("https://")
                    || target.contains(':')
                {
                    target.to_owned()
                } else {
                    format!("#{target}")
                };
                return Some((link_html(&href, label, style), end + 2 - at));
            }
            if starts_with(chars, at, "[") {
                let end = find_pattern(chars, at + 1, "]")?;
                let inner: String = chars[at + 1..end].iter().collect();
                let (url, label) = match inner.split_once(char::is_whitespace) {
                    Some((url, label)) => (url, label.trim()),
                    None => (inner.as_str(), inner.as_str()),
                };
                return Some((link_html(url, label, style), end + 1 - at));
            }
            None
        }
        LinkStyle::Angle => {
            if chars.get(at) != Some(&'<') {
                return None;
            }
            let end = find_pattern(chars, at + 1, ">")?;
            let inner: String = chars[at + 1..end].iter().collect();
            if !(inner.contains("://") || inner.starts_with("mailto:") || inner.starts_with("www."))
            {
                return None;
            }
            Some((link_html(&inner, &inner, style), end + 1 - at))
        }
        LinkStyle::Textile => {
            if chars.get(at) == Some(&'"') {
                let label_end = find_pattern(chars, at + 1, "\":")?;
                let label: String = chars[at + 1..label_end].iter().collect();
                let mut url_end = label_end + 2;
                while url_end < chars.len()
                    && !chars[url_end].is_whitespace()
                    && !matches!(chars[url_end], ')' | ']' | ',' | ';' | '.')
                {
                    url_end += 1;
                }
                let url: String = chars[label_end + 2..url_end].iter().collect();
                if url.is_empty() {
                    return None;
                }
                return Some((link_html(&url, &label, style), url_end - at));
            }
            if chars.get(at) == Some(&'!') {
                let end = find_pattern(chars, at + 1, "!")?;
                let src: String = chars[at + 1..end].iter().collect();
                if src.is_empty() {
                    return None;
                }
                return Some((
                    format!("<img src=\"{}\" alt=\"\">", escape_attr(&src)),
                    end + 1 - at,
                ));
            }
            None
        }
        LinkStyle::AsciiDoc => {
            if starts_with(chars, at, "link:") {
                let label_start = find_pattern(chars, at + 5, "[")?;
                let end = find_pattern(chars, label_start + 1, "]")?;
                let url: String = chars[at + 5..label_start].iter().collect();
                let label: String = chars[label_start + 1..end].iter().collect();
                return Some((link_html(&url, &label, style), end + 1 - at));
            }
            if starts_with(chars, at, "http://") || starts_with(chars, at, "https://") {
                let mut url_end = at;
                while url_end < chars.len()
                    && !chars[url_end].is_whitespace()
                    && chars[url_end] != '['
                {
                    url_end += 1;
                }
                let url: String = chars[at..url_end].iter().collect();
                if chars.get(url_end) == Some(&'[') {
                    let end = find_pattern(chars, url_end + 1, "]")?;
                    let label: String = chars[url_end + 1..end].iter().collect();
                    return Some((link_html(&url, &label, style), end + 1 - at));
                }
                return Some((link_html(&url, &url, style), url_end - at));
            }
            None
        }
        LinkStyle::Rst => {
            if chars.get(at) != Some(&'`') {
                return None;
            }
            let end = find_pattern(chars, at + 1, "`_")?;
            let inner: String = chars[at + 1..end].iter().collect();
            let (label, url) = match inner.rsplit_once(" <") {
                Some((label, url)) if url.ends_with('>') => (label, &url[..url.len() - 1]),
                _ => (inner.as_str(), inner.as_str()),
            };
            Some((link_html(url, label, style), end + 2 - at))
        }
    }
}

/// Converts inline markup to HTML using the supplied rules and link style.
pub(crate) fn convert_inline_with_rules(
    text: &str,
    rules: &[InlineRule],
    style: LinkStyle,
) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    while at < chars.len() {
        if let Some((html, consumed)) = try_link(&chars, at, style) {
            out.push_str(&html);
            at += consumed;
            continue;
        }
        let mut matched = false;
        for rule in rules {
            if !starts_with(&chars, at, rule.open) {
                continue;
            }
            let open_len = rule.open.chars().count();
            let single = open_len == 1;
            if single {
                let next = chars.get(at + open_len).copied();
                if next.is_none_or(|c| c.is_whitespace()) {
                    continue;
                }
                if at > 0 && chars[at - 1].is_alphanumeric() {
                    continue;
                }
            }
            let close_len = rule.close.chars().count();
            let mut search = at + open_len;
            let mut close_at = None;
            while search + close_len <= chars.len() {
                if starts_with(&chars, search, rule.close) {
                    let before_ok = search > at + open_len && !chars[search - 1].is_whitespace();
                    let after_ok = if single {
                        chars
                            .get(search + close_len)
                            .is_none_or(|c| !c.is_alphanumeric())
                    } else {
                        true
                    };
                    if before_ok && after_ok {
                        close_at = Some(search);
                        break;
                    }
                }
                search += 1;
            }
            let Some(close_at) = close_at else {
                continue;
            };
            let inner: String = chars[at + open_len..close_at].iter().collect();
            let inner_html = if rule.verbatim {
                escape_html(&inner)
            } else {
                convert_inline_with_rules(&inner, rules, LinkStyle::None)
            };
            out.push_str(rule.html_open);
            out.push_str(&inner_html);
            out.push_str(rule.html_close);
            at = close_at + close_len;
            matched = true;
            break;
        }
        if matched {
            continue;
        }
        push_escaped(&mut out, chars[at]);
        at += 1;
    }
    out
}

pub(crate) fn convert_inline(text: &str, kind: WikiKind) -> String {
    convert_inline_with_rules(text, rules(kind), link_style(kind))
}

fn heading(kind: WikiKind, line: &str) -> Option<(u8, String)> {
    let trimmed = line.trim();
    match kind {
        WikiKind::MediaWiki | WikiKind::Creole | WikiKind::Vimwiki | WikiKind::Haddock => {
            let count = trimmed.chars().take_while(|&c| c == '=').count();
            if count == 0 || count > 6 {
                return None;
            }
            let rest = trimmed[count..].trim();
            let rest = rest.trim_end_matches('=').trim_end();
            if rest.is_empty() {
                return None;
            }
            Some((count as u8, rest.to_owned()))
        }
        WikiKind::DokuWiki => {
            let count = trimmed.chars().take_while(|&c| c == '=').count();
            if count == 0 || count > 6 {
                return None;
            }
            let rest = trimmed[count..].trim();
            let rest = rest.trim_end_matches('=').trim_end();
            if rest.is_empty() {
                return None;
            }
            Some(((7 - count).clamp(1, 6) as u8, rest.to_owned()))
        }
        WikiKind::Jira | WikiKind::Textile => {
            let bytes = trimmed.as_bytes();
            if bytes.len() > 4
                && (bytes[0] == b'h' || bytes[0] == b'H')
                && (b'1'..=b'6').contains(&bytes[1])
                && bytes[2] == b'.'
                && bytes[3].is_ascii_whitespace()
            {
                Some((bytes[1] - b'0', trimmed[4..].trim().to_owned()))
            } else {
                None
            }
        }
        WikiKind::TikiWiki => {
            let count = trimmed.chars().take_while(|&c| c == '!').count();
            if count == 0 || count > 6 {
                return None;
            }
            let rest = trimmed[count..].trim();
            if rest.is_empty() {
                return None;
            }
            Some((count as u8, rest.to_owned()))
        }
        WikiKind::TWiki => {
            let rest = trimmed.strip_prefix("---")?;
            let count = rest.chars().take_while(|&c| c == '+').count();
            if count == 0 || count > 6 {
                return None;
            }
            let text = rest[count..].trim();
            if text.is_empty() {
                return None;
            }
            Some((count as u8, text.to_owned()))
        }
        WikiKind::Muse => {
            let count = trimmed.chars().take_while(|&c| c == '*').count();
            if count == 0 || count > 6 {
                return None;
            }
            if !trimmed[count..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
            {
                return None;
            }
            let rest = trimmed[count..].trim();
            if rest.is_empty() {
                return None;
            }
            Some((count as u8, rest.to_owned()))
        }
        WikiKind::T2t => {
            let count = trimmed.chars().take_while(|&c| c == '=').count();
            if count == 0 || count > 6 {
                return None;
            }
            let rest = trimmed[count..].trim();
            let rest = rest.trim_end_matches('=').trim_end();
            if rest.is_empty() {
                return None;
            }
            Some((count as u8, rest.to_owned()))
        }
    }
}

fn is_hr(kind: WikiKind, trimmed: &str) -> bool {
    match kind {
        WikiKind::MediaWiki
        | WikiKind::Creole
        | WikiKind::DokuWiki
        | WikiKind::Jira
        | WikiKind::Vimwiki
        | WikiKind::Haddock
        | WikiKind::Muse => trimmed.len() >= 4 && trimmed.chars().all(|c| c == '-'),
        WikiKind::TikiWiki | WikiKind::Textile => {
            trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-')
        }
        WikiKind::TWiki => {
            trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-') && !trimmed.starts_with("---+")
        }
        WikiKind::T2t => trimmed.len() >= 20 && trimmed.chars().all(|c| c == '-'),
    }
}

fn code_start(kind: WikiKind, line: &str) -> Option<&'static str> {
    let trimmed = line.trim();
    match kind {
        WikiKind::MediaWiki if trimmed.starts_with("<pre>") => Some("</pre>"),
        WikiKind::Creole | WikiKind::Vimwiki if trimmed == "{{{" => Some("}}}"),
        WikiKind::DokuWiki if trimmed.starts_with("<code>") => Some("</code>"),
        WikiKind::DokuWiki if trimmed.starts_with("<file>") => Some("</file>"),
        WikiKind::Jira if trimmed.starts_with("{code") => Some("{code}"),
        WikiKind::Jira if trimmed.starts_with("{noformat}") => Some("{noformat}"),
        WikiKind::TikiWiki if trimmed.starts_with("{CODE") => Some("{CODE}"),
        WikiKind::TWiki if trimmed.starts_with("<verbatim>") => Some("</verbatim>"),
        WikiKind::TWiki if trimmed.starts_with("<pre>") => Some("</pre>"),
        WikiKind::Muse if trimmed.starts_with("<example>") => Some("</example>"),
        WikiKind::Muse if trimmed.starts_with("<literal>") => Some("</literal>"),
        WikiKind::T2t if trimmed == "```" => Some("```"),
        WikiKind::Textile if trimmed.starts_with("bc.") => Some(""),
        _ => None,
    }
}

fn code_end(kind: WikiKind, line: &str, marker: &str) -> bool {
    if marker.is_empty() {
        return line.trim().is_empty();
    }
    let trimmed = line.trim();
    match kind {
        WikiKind::Jira if marker == "{code}" => trimmed.starts_with("{code}"),
        WikiKind::TikiWiki if marker == "{CODE}" => trimmed.starts_with("{CODE}"),
        WikiKind::DokuWiki if marker == "</code>" => trimmed.contains("</code>"),
        WikiKind::DokuWiki if marker == "</file>" => trimmed.contains("</file>"),
        WikiKind::MediaWiki if marker == "</pre>" => trimmed.contains("</pre>"),
        WikiKind::TWiki if marker == "</verbatim>" => trimmed.contains("</verbatim>"),
        WikiKind::TWiki if marker == "</pre>" => trimmed.contains("</pre>"),
        WikiKind::Muse if marker == "</example>" => trimmed.contains("</example>"),
        WikiKind::Muse if marker == "</literal>" => trimmed.contains("</literal>"),
        _ => trimmed == marker,
    }
}

fn pre_line(kind: WikiKind, line: &str) -> Option<&str> {
    match kind {
        WikiKind::MediaWiki if line.starts_with(' ') && !line.trim().is_empty() => {
            Some(line.strip_prefix(' ').unwrap_or(line))
        }
        WikiKind::Haddock if line.starts_with('>') => {
            let rest = line.strip_prefix('>').unwrap_or(line);
            Some(rest.strip_prefix(' ').unwrap_or(rest))
        }
        _ => None,
    }
}

fn blockquote_line(kind: WikiKind, line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    match kind {
        WikiKind::Jira | WikiKind::Textile => trimmed.strip_prefix("bq. "),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ListTag {
    Ul,
    Ol,
    Dt,
    Dd,
}

impl ListTag {
    fn container(self) -> &'static str {
        match self {
            Self::Ul => "ul",
            Self::Ol => "ol",
            Self::Dt | Self::Dd => "dl",
        }
    }
    fn item(self) -> &'static str {
        match self {
            Self::Ul | Self::Ol => "li",
            Self::Dt => "dt",
            Self::Dd => "dd",
        }
    }
}

pub(crate) struct ListItem {
    pub(crate) depth: usize,
    pub(crate) tag: ListTag,
    pub(crate) content: String,
}

pub(crate) struct ListNode {
    pub(crate) tag: ListTag,
    pub(crate) content: String,
    pub(crate) children: Vec<ListNode>,
}

fn marker_list_item(kind: WikiKind, line: &str) -> Option<ListItem> {
    match kind {
        WikiKind::MediaWiki => {
            let mut rest = line;
            let mut markers = Vec::new();
            while let Some(character) = rest.chars().next() {
                if matches!(character, '*' | '#' | ';' | ':') {
                    markers.push(character);
                    rest = &rest[character.len_utf8()..];
                } else {
                    break;
                }
            }
            if markers.is_empty() {
                return None;
            }
            let tag = match *markers.last().unwrap() {
                '*' => ListTag::Ul,
                '#' => ListTag::Ol,
                ';' => ListTag::Dt,
                ':' => ListTag::Dd,
                _ => return None,
            };
            Some(ListItem {
                depth: markers.len(),
                tag,
                content: rest.trim_start().to_owned(),
            })
        }
        WikiKind::Creole | WikiKind::TikiWiki => {
            let mut rest = line;
            let mut markers = Vec::new();
            while let Some(character) = rest.chars().next() {
                if matches!(character, '*' | '#') {
                    markers.push(character);
                    rest = &rest[character.len_utf8()..];
                } else {
                    break;
                }
            }
            if markers.is_empty() || !rest.chars().next().is_none_or(char::is_whitespace) {
                return None;
            }
            let tag = if *markers.last().unwrap() == '*' {
                ListTag::Ul
            } else {
                ListTag::Ol
            };
            Some(ListItem {
                depth: markers.len(),
                tag,
                content: rest.trim_start().to_owned(),
            })
        }
        WikiKind::Jira | WikiKind::Textile => {
            let mut rest = line;
            let mut markers = Vec::new();
            while let Some(character) = rest.chars().next() {
                if matches!(character, '*' | '#' | '-') {
                    markers.push(character);
                    rest = &rest[character.len_utf8()..];
                } else {
                    break;
                }
            }
            if markers.is_empty() || !rest.chars().next().is_none_or(char::is_whitespace) {
                return None;
            }
            let tag = if *markers.last().unwrap() == '#' {
                ListTag::Ol
            } else {
                ListTag::Ul
            };
            Some(ListItem {
                depth: markers.len(),
                tag,
                content: rest.trim_start().to_owned(),
            })
        }
        WikiKind::Vimwiki => {
            let mut rest = line;
            let mut depth = 0;
            while let Some(character) = rest.chars().next() {
                if matches!(character, '*' | '#' | '-') {
                    depth += 1;
                    rest = &rest[character.len_utf8()..];
                } else {
                    break;
                }
            }
            if depth == 0 {
                if let Some(rest) = line.strip_prefix("1. ") {
                    return Some(ListItem {
                        depth: 1,
                        tag: ListTag::Ol,
                        content: rest.to_owned(),
                    });
                }
                return None;
            }
            if !rest.chars().next().is_none_or(char::is_whitespace) {
                return None;
            }
            let ordered = line.chars().take(depth).all(|c| c == '#');
            Some(ListItem {
                depth,
                tag: if ordered { ListTag::Ol } else { ListTag::Ul },
                content: rest.trim_start().to_owned(),
            })
        }
        WikiKind::T2t => {
            let mut rest = line;
            let mut markers = Vec::new();
            while let Some(character) = rest.chars().next() {
                if matches!(character, '-' | '+' | ':') {
                    markers.push(character);
                    rest = &rest[character.len_utf8()..];
                } else {
                    break;
                }
            }
            if markers.is_empty() || !rest.chars().next().is_none_or(char::is_whitespace) {
                return None;
            }
            let tag = match *markers.last().unwrap() {
                '-' => ListTag::Ul,
                '+' => ListTag::Ol,
                ':' => ListTag::Dd,
                _ => return None,
            };
            Some(ListItem {
                depth: markers.len(),
                tag,
                content: rest.trim_start().to_owned(),
            })
        }
        WikiKind::Haddock => {
            if let Some(rest) = line.strip_prefix("* ") {
                return Some(ListItem {
                    depth: 1,
                    tag: ListTag::Ul,
                    content: rest.to_owned(),
                });
            }
            let bytes = line.as_bytes();
            if bytes.len() > 3 && bytes[0].is_ascii_digit() && bytes[1] == b'.' && bytes[2] == b' '
            {
                return Some(ListItem {
                    depth: 1,
                    tag: ListTag::Ol,
                    content: line[3..].to_owned(),
                });
            }
            None
        }
        WikiKind::DokuWiki => {
            let spaces = line.chars().take_while(|&c| c == ' ').count();
            let rest = &line[spaces..];
            let marker = rest.chars().next()?;
            let tag = match marker {
                '*' => ListTag::Ul,
                '-' => ListTag::Ol,
                _ => return None,
            };
            let after = &rest[marker.len_utf8()..];
            if !after.chars().next().is_none_or(char::is_whitespace) {
                return None;
            }
            let content = after.trim_start();
            Some(ListItem {
                depth: spaces / 2 + 1,
                tag,
                content: content.to_owned(),
            })
        }
        WikiKind::TWiki => {
            let spaces = line.chars().take_while(|&c| c == ' ').count();
            let rest = &line[spaces..];
            if let Some(content) = rest.strip_prefix("* ") {
                return Some(ListItem {
                    depth: spaces / 3 + 1,
                    tag: ListTag::Ul,
                    content: content.to_owned(),
                });
            }
            for prefix in ["1. ", "A. ", "i. "] {
                if let Some(content) = rest.strip_prefix(prefix) {
                    return Some(ListItem {
                        depth: spaces / 3 + 1,
                        tag: ListTag::Ol,
                        content: content.to_owned(),
                    });
                }
            }
            None
        }
        WikiKind::Muse => {
            let spaces = line.chars().take_while(|&c| c == ' ').count();
            let rest = &line[spaces..];
            if let Some(content) = rest.strip_prefix("- ") {
                return Some(ListItem {
                    depth: spaces.max(1),
                    tag: ListTag::Ul,
                    content: content.to_owned(),
                });
            }
            let bytes = rest.as_bytes();
            if bytes.len() > 3 && bytes[0].is_ascii_digit() && bytes[1] == b'.' && bytes[2] == b' '
            {
                return Some(ListItem {
                    depth: spaces.max(1),
                    tag: ListTag::Ol,
                    content: rest[3..].to_owned(),
                });
            }
            None
        }
    }
}

pub(crate) fn build_list_tree(items: &[ListItem]) -> Vec<ListNode> {
    let mut stack: Vec<(usize, Vec<ListNode>)> = vec![(0, Vec::new())];
    for item in items {
        let mut depth = item.depth.max(1);
        if depth > stack.len() {
            depth = stack.len();
        }
        while stack.len() > depth {
            let (_, children) = stack.pop().unwrap();
            if let Some(parent) = stack.last_mut().and_then(|(_, nodes)| nodes.last_mut()) {
                parent.children = children;
            }
        }
        while stack.len() < depth {
            stack.push((stack.len(), Vec::new()));
        }
        stack.last_mut().unwrap().1.push(ListNode {
            tag: item.tag,
            content: item.content.clone(),
            children: Vec::new(),
        });
    }
    while stack.len() > 1 {
        let (_, children) = stack.pop().unwrap();
        if let Some(parent) = stack.last_mut().and_then(|(_, nodes)| nodes.last_mut()) {
            parent.children = children;
        }
    }
    stack.pop().unwrap().1
}

pub(crate) fn render_list_tree(
    nodes: &[ListNode],
    convert: &dyn Fn(&str) -> String,
    out: &mut String,
) {
    let mut index = 0;
    while index < nodes.len() {
        let container = nodes[index].tag.container();
        out.push_str(&format!("<{container}>"));
        while index < nodes.len() && nodes[index].tag.container() == container {
            let node = &nodes[index];
            out.push_str(&format!("<{}>", node.tag.item()));
            out.push_str(&convert(&node.content));
            if !node.children.is_empty() {
                render_list_tree(&node.children, convert, out);
            }
            out.push_str(&format!("</{}>", node.tag.item()));
            index += 1;
        }
        out.push_str(&format!("</{container}>"));
    }
}

fn render_list_nodes(nodes: &[ListNode], kind: WikiKind, out: &mut String) {
    render_list_tree(nodes, &|content| convert_inline(content, kind), out);
}

fn is_table_line(kind: WikiKind, trimmed: &str) -> bool {
    match kind {
        WikiKind::MediaWiki => trimmed.starts_with("{|"),
        WikiKind::Creole
        | WikiKind::DokuWiki
        | WikiKind::Jira
        | WikiKind::TikiWiki
        | WikiKind::TWiki
        | WikiKind::Vimwiki
        | WikiKind::Muse
        | WikiKind::T2t
        | WikiKind::Textile => trimmed.starts_with('|'),
        WikiKind::Haddock => false,
    }
}

fn parse_table(kind: WikiKind, lines: &[&str], start: usize) -> (String, usize) {
    let mut index = start;
    let mut rows: Vec<(bool, Vec<String>)> = Vec::new();
    if kind == WikiKind::MediaWiki {
        index += 1;
        while index < lines.len() {
            let trimmed = lines[index].trim();
            if trimmed.starts_with("|}") {
                index += 1;
                break;
            }
            if trimmed.starts_with("|-") || trimmed.is_empty() {
                index += 1;
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix('!') {
                let cells: Vec<String> = rest
                    .split("!!")
                    .flat_map(|part| part.split("||"))
                    .map(|cell| cell.trim().to_owned())
                    .collect();
                rows.push((true, cells));
            } else if let Some(rest) = trimmed.strip_prefix('|') {
                let cells: Vec<String> = rest
                    .split("||")
                    .map(|cell| cell.trim().to_owned())
                    .collect();
                rows.push((false, cells));
            }
            index += 1;
        }
    } else {
        while index < lines.len() {
            let trimmed = lines[index].trim();
            if !is_table_line(kind, trimmed) {
                break;
            }
            if kind == WikiKind::Vimwiki
                && trimmed.chars().all(|c| matches!(c, '|' | '-' | '+' | ':'))
            {
                index += 1;
                continue;
            }
            let (header, cells) = match kind {
                WikiKind::Creole => {
                    let inner = trimmed.trim_matches('|');
                    let cells: Vec<String> = inner
                        .split('|')
                        .map(|cell| cell.trim().to_owned())
                        .collect();
                    let header = cells.iter().any(|cell| cell.starts_with('='));
                    let cells = cells
                        .into_iter()
                        .map(|cell| cell.trim_start_matches('=').trim().to_owned())
                        .collect();
                    (header, cells)
                }
                WikiKind::DokuWiki => {
                    let mut cells = Vec::new();
                    let mut header = false;
                    let mut current = String::new();
                    for character in trimmed.chars() {
                        if character == '|' || character == '^' {
                            if !current.is_empty() {
                                cells.push(current.trim().to_owned());
                                current.clear();
                            }
                            if character == '^' {
                                header = true;
                            }
                        } else {
                            current.push(character);
                        }
                    }
                    if !current.trim().is_empty() {
                        cells.push(current.trim().to_owned());
                    }
                    (header, cells)
                }
                WikiKind::Jira => {
                    let header = trimmed.starts_with("||");
                    let inner = trimmed.trim_matches('|');
                    let cells: Vec<String> = inner
                        .split("||")
                        .flat_map(|part| part.split('|'))
                        .map(|cell| cell.trim().to_owned())
                        .filter(|cell| !cell.is_empty())
                        .collect();
                    (header, cells)
                }
                WikiKind::TikiWiki => {
                    let header = trimmed.starts_with("||");
                    let inner = trimmed.trim_matches('|');
                    let cells: Vec<String> = inner
                        .split('|')
                        .map(|cell| cell.trim().to_owned())
                        .filter(|cell| !cell.is_empty())
                        .collect();
                    (header, cells)
                }
                WikiKind::Textile => {
                    let inner = trimmed.trim_matches('|');
                    let mut header = false;
                    let cells: Vec<String> = inner
                        .split('|')
                        .map(|cell| {
                            let cell = cell.trim();
                            if let Some(rest) = cell.strip_prefix("_.") {
                                header = true;
                                rest.trim().to_owned()
                            } else {
                                cell.to_owned()
                            }
                        })
                        .collect();
                    (header, cells)
                }
                _ => {
                    let inner = trimmed.trim_matches('|');
                    let cells: Vec<String> = inner
                        .split('|')
                        .map(|cell| cell.trim().to_owned())
                        .collect();
                    (rows.is_empty(), cells)
                }
            };
            rows.push((header, cells));
            index += 1;
        }
    }
    let mut html = String::from("<table>");
    for (header, cells) in rows {
        html.push_str("<tr>");
        for cell in cells {
            let tag = if header { "th" } else { "td" };
            html.push_str(&format!("<{tag}>{}</{tag}>", convert_inline(&cell, kind)));
        }
        html.push_str("</tr>");
    }
    html.push_str("</table>");
    (html, index)
}

fn is_block_start(kind: WikiKind, line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    if heading(kind, line).is_some()
        || is_hr(kind, trimmed)
        || code_start(kind, line).is_some()
        || is_table_line(kind, trimmed)
        || blockquote_line(kind, line).is_some()
        || pre_line(kind, line).is_some()
    {
        return true;
    }
    marker_list_item(kind, line).is_some()
}

pub(crate) fn to_html(kind: WikiKind, input: &str) -> String {
    let lines: Vec<&str> = input.lines().collect();
    let mut body = String::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if let Some(marker) = code_start(kind, line) {
            let start_trimmed = trimmed;
            let start_tag = match kind {
                WikiKind::MediaWiki => Some("<pre>"),
                WikiKind::DokuWiki if start_trimmed.starts_with("<code>") => Some("<code>"),
                WikiKind::DokuWiki if start_trimmed.starts_with("<file>") => Some("<file>"),
                WikiKind::TWiki if start_trimmed.starts_with("<verbatim>") => Some("<verbatim>"),
                WikiKind::TWiki if start_trimmed.starts_with("<pre>") => Some("<pre>"),
                WikiKind::Muse if start_trimmed.starts_with("<example>") => Some("<example>"),
                WikiKind::Muse if start_trimmed.starts_with("<literal>") => Some("<literal>"),
                _ => None,
            };
            let mut code = String::new();
            let mut inline_code = None;
            if let Some(tag) = start_tag {
                let open = format!("<{tag}>");
                if let Some(rest) = start_trimmed.strip_prefix(&open) {
                    if let Some(end) = rest.find(&format!("</{tag}>")) {
                        inline_code = Some(rest[..end].to_owned());
                    }
                }
            }
            if let Some(code) = inline_code {
                body.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&code)));
                index += 1;
                continue;
            }
            index += 1;
            while index < lines.len() && !code_end(kind, lines[index], marker) {
                code.push_str(lines[index]);
                code.push('\n');
                index += 1;
            }
            if index < lines.len() {
                if marker.is_empty() {
                    // Textile's `bc.` block ends at the first blank line.
                } else {
                    index += 1;
                }
            }
            body.push_str(&format!("<pre><code>{}</code></pre>", escape_html(&code)));
            continue;
        }
        if let Some((level, text)) = heading(kind, line) {
            body.push_str(&format!(
                "<h{level}>{}</h{level}>",
                convert_inline(&text, kind)
            ));
            index += 1;
            continue;
        }
        if is_hr(kind, trimmed) {
            body.push_str("<hr>");
            index += 1;
            continue;
        }
        if is_table_line(kind, trimmed) {
            let (html, next) = parse_table(kind, &lines, index);
            body.push_str(&html);
            index = next;
            continue;
        }
        if let Some(rest) = blockquote_line(kind, line) {
            let mut quote = String::new();
            let mut first = Some(rest);
            while index < lines.len() {
                if let Some(rest) = first.take().or_else(|| blockquote_line(kind, lines[index])) {
                    if !quote.is_empty() {
                        quote.push(' ');
                    }
                    quote.push_str(&convert_inline(rest.trim(), kind));
                    index += 1;
                } else {
                    break;
                }
            }
            body.push_str(&format!("<blockquote><p>{quote}</p></blockquote>"));
            continue;
        }
        if pre_line(kind, line).is_some() {
            let mut pre = String::new();
            while index < lines.len() {
                if let Some(rest) = pre_line(kind, lines[index]) {
                    pre.push_str(rest);
                    pre.push('\n');
                    index += 1;
                } else {
                    break;
                }
            }
            body.push_str(&format!("<pre>{}</pre>", escape_html(&pre)));
            continue;
        }
        if marker_list_item(kind, line).is_some() {
            let mut items = Vec::new();
            while index < lines.len() {
                if let Some(item) = marker_list_item(kind, lines[index]) {
                    items.push(item);
                    index += 1;
                } else {
                    break;
                }
            }
            let tree = build_list_tree(&items);
            render_list_nodes(&tree, kind, &mut body);
            continue;
        }
        let mut paragraph = String::new();
        while index < lines.len() && !is_block_start(kind, lines[index]) {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(lines[index].trim());
            index += 1;
        }
        if !paragraph.is_empty() {
            body.push_str(&format!("<p>{}</p>", convert_inline(&paragraph, kind)));
        }
    }
    html_document(&body)
}

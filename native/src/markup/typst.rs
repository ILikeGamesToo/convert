// SPDX-License-Identifier: GPL-2.0-or-later

//! A structural subset reader for Typst markup (`.typ`).
//!
//! This is not a Typst compiler: `#set`, `#show`, `#let`, `#import` and other
//! code-mode directives are skipped, math is kept as literal text, and the
//! reader only evaluates the handful of content helpers a document needs to
//! reach the HTML/PDF pipeline. It covers headings, paragraphs, emphasis,
//! raw blocks, bullet and numbered lists, term lists, block quotes, links,
//! page breaks and inline images, which is enough for prose documents.

use crate::markup::{escape_html, html_document};

pub(crate) fn to_html(input: &str) -> String {
    let mut builder = Builder::default();
    let lines: Vec<&str> = input.lines().collect();
    let mut index = 0;
    let mut in_comment = false;

    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();

        if in_comment {
            if trimmed.contains("*/") {
                in_comment = false;
            }
            index += 1;
            continue;
        }
        if trimmed.starts_with("/*") {
            if !trimmed.contains("*/") {
                in_comment = true;
            }
            index += 1;
            continue;
        }
        if trimmed.is_empty() {
            builder.flush_paragraph();
            builder.close_lists();
            builder.close_terms();
            index += 1;
            continue;
        }
        if trimmed.starts_with("//") {
            index += 1;
            continue;
        }
        if let Some(fence) = trimmed.strip_prefix("```") {
            builder.flush_paragraph();
            builder.close_lists();
            builder.close_terms();
            let language = fence.trim();
            index += 1;
            let mut code_lines: Vec<&str> = Vec::new();
            while index < lines.len() && !lines[index].trim_start().starts_with("```") {
                code_lines.push(lines[index]);
                index += 1;
            }
            if index < lines.len() {
                index += 1;
            }
            builder.html.push_str("<pre><code");
            if !language.is_empty() {
                builder.html.push_str(" class=\"language-");
                builder.html.push_str(&escape_html(language));
                builder.html.push('"');
            }
            builder.html.push('>');
            builder.html.push_str(&escape_html(&code_lines.join("\n")));
            builder.html.push_str("</code></pre>\n");
            continue;
        }
        if let Some((level, content)) = parse_heading(trimmed) {
            builder.flush_paragraph();
            builder.close_lists();
            builder.close_terms();
            builder.html.push_str(&format!("<h{level}>"));
            builder.html.push_str(&inline(content));
            builder.html.push_str(&format!("</h{level}>\n"));
            index += 1;
            continue;
        }
        if trimmed == ">" || trimmed.starts_with("> ") {
            builder.flush_paragraph();
            builder.close_lists();
            builder.close_terms();
            let mut quoted: Vec<String> = Vec::new();
            while index < lines.len() {
                let current = lines[index].trim();
                if current == ">" {
                    quoted.push(String::new());
                    index += 1;
                } else if let Some(rest) = current.strip_prefix("> ") {
                    quoted.push(rest.trim().to_owned());
                    index += 1;
                } else {
                    break;
                }
            }
            builder.html.push_str("<blockquote><p>");
            builder.html.push_str(&inline(&quoted.join(" ")));
            builder.html.push_str("</p></blockquote>\n");
            continue;
        }
        if let Some((ordered, indent, content)) = parse_list_item(line) {
            builder.close_terms();
            builder.flush_paragraph();
            builder.open_list_item(ordered, indent, content);
            index += 1;
            continue;
        }
        if let Some((term, description)) = parse_term(trimmed) {
            builder.flush_paragraph();
            builder.close_lists();
            if !builder.in_terms {
                builder.html.push_str("<dl>\n");
                builder.in_terms = true;
            }
            builder.html.push_str("<dt>");
            builder.html.push_str(&inline(term));
            builder.html.push_str("</dt><dd>");
            builder.html.push_str(&inline(description));
            builder.html.push_str("</dd>\n");
            index += 1;
            continue;
        }
        if is_rule(trimmed) || is_pagebreak(trimmed) {
            builder.flush_paragraph();
            builder.close_lists();
            builder.close_terms();
            builder.html.push_str("<hr>\n");
            index += 1;
            continue;
        }
        if is_directive(trimmed) {
            builder.flush_paragraph();
            builder.close_lists();
            builder.close_terms();
            let mut balance = paren_balance(trimmed);
            index += 1;
            while balance > 0 && index < lines.len() {
                balance += paren_balance(lines[index]);
                index += 1;
            }
            continue;
        }
        builder.close_lists();
        builder.close_terms();
        builder.paragraph.push(trimmed.to_owned());
        index += 1;
    }

    builder.flush_paragraph();
    builder.close_lists();
    builder.close_terms();
    html_document(&builder.html)
}

#[derive(Default)]
struct Builder {
    html: String,
    paragraph: Vec<String>,
    lists: Vec<(bool, usize)>,
    in_terms: bool,
}

impl Builder {
    fn flush_paragraph(&mut self) {
        if self.paragraph.is_empty() {
            return;
        }
        let text = self.paragraph.join(" ");
        self.paragraph.clear();
        self.html.push_str("<p>");
        self.html.push_str(&inline(&text));
        self.html.push_str("</p>\n");
    }

    fn close_lists(&mut self) {
        while let Some((ordered, _)) = self.lists.pop() {
            self.html
                .push_str(if ordered { "</ol>\n" } else { "</ul>\n" });
        }
    }

    fn close_terms(&mut self) {
        if self.in_terms {
            self.html.push_str("</dl>\n");
            self.in_terms = false;
        }
    }

    fn open_list_item(&mut self, ordered: bool, indent: usize, content: &str) {
        if self.lists.last().is_some_and(|(top_ordered, top_indent)| {
            *top_indent == indent && *top_ordered != ordered
        }) {
            self.lists.pop();
            self.html
                .push_str(if ordered { "</ul>\n" } else { "</ol>\n" });
        }
        while self
            .lists
            .last()
            .is_some_and(|(_, top_indent)| *top_indent > indent)
        {
            let (top_ordered, _) = self.lists.pop().expect("checked above");
            self.html
                .push_str(if top_ordered { "</ol>\n" } else { "</ul>\n" });
        }
        if self
            .lists
            .last()
            .is_none_or(|(_, top_indent)| *top_indent < indent)
        {
            self.html
                .push_str(if ordered { "<ol>\n" } else { "<ul>\n" });
            self.lists.push((ordered, indent));
        }
        self.html.push_str("<li>");
        self.html.push_str(&inline(content));
        self.html.push_str("</li>\n");
    }
}

fn parse_heading(line: &str) -> Option<(usize, &str)> {
    let bytes = line.as_bytes();
    let mut level = 0;
    while level < bytes.len() && bytes[level] == b'=' {
        level += 1;
    }
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &line[level..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    Some((level, rest.trim()))
}

fn parse_list_item(line: &str) -> Option<(bool, usize, &str)> {
    let indent = line
        .chars()
        .take_while(|character| *character == ' ' || *character == '\t')
        .map(|character| if character == '\t' { 4 } else { 1 })
        .sum();
    let rest = line.trim_start();
    if let Some(content) = rest.strip_prefix("- ") {
        return Some((false, indent, content.trim_end()));
    }
    if let Some(content) = rest.strip_prefix("+ ") {
        return Some((true, indent, content.trim_end()));
    }
    let digits = rest
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .count();
    if digits > 0 {
        let after = &rest[digits..];
        if let Some(content) = after.strip_prefix(". ") {
            return Some((true, indent, content.trim_end()));
        }
    }
    None
}

fn parse_term(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("/ ")?;
    let (term, description) = rest.split_once(':')?;
    Some((term.trim(), description.trim()))
}

fn is_rule(line: &str) -> bool {
    matches!(line, "---" | "***" | "___")
}

fn is_pagebreak(line: &str) -> bool {
    line.starts_with("#pagebreak(") || line.starts_with("#line(length: 100%)")
}

fn is_directive(line: &str) -> bool {
    [
        "#set ",
        "#show ",
        "#let ",
        "#import ",
        "#include ",
        "#metadata",
        "#bibliography",
        "#outline",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
}

fn paren_balance(line: &str) -> i32 {
    let mut balance = 0i32;
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    for character in line.chars() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == quote {
                in_string = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => in_string = Some(character),
            '(' => balance += 1,
            ')' => balance -= 1,
            _ => {}
        }
    }
    balance
}

fn inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut output = String::new();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        match character {
            '\\' => {
                if let Some(next) = chars.get(index + 1) {
                    output.push_str(&escape_html(&next.to_string()));
                    index += 2;
                } else {
                    output.push('\\');
                    index += 1;
                }
            }
            '`' => {
                if let Some(close) = chars[index + 1..].iter().position(|&c| c == '`') {
                    let content: String = chars[index + 1..index + 1 + close].iter().collect();
                    output.push_str("<code>");
                    output.push_str(&escape_html(&content));
                    output.push_str("</code>");
                    index += close + 2;
                } else {
                    output.push('`');
                    index += 1;
                }
            }
            '*' | '_' => {
                if let Some(close) = find_close(&chars, index + 1, character) {
                    let content: String = chars[index + 1..close].iter().collect();
                    if character == '*' {
                        output.push_str("<strong>");
                        output.push_str(&inline(&content));
                        output.push_str("</strong>");
                    } else {
                        output.push_str("<em>");
                        output.push_str(&inline(&content));
                        output.push_str("</em>");
                    }
                    index = close + 1;
                } else {
                    output.push(character);
                    index += 1;
                }
            }
            '$' => {
                if let Some(close) = chars[index + 1..].iter().position(|&c| c == '$') {
                    let content: String = chars[index + 1..index + 1 + close].iter().collect();
                    output.push_str("<code class=\"math\">");
                    output.push_str(&escape_html(&content));
                    output.push_str("</code>");
                    index += close + 2;
                } else {
                    output.push('$');
                    index += 1;
                }
            }
            '#' => {
                let (rendered, next) = parse_hash(&chars, index);
                output.push_str(&rendered);
                index = next;
            }
            '~' => {
                output.push_str("&nbsp;");
                index += 1;
            }
            _ => {
                let start = index;
                while index < chars.len()
                    && !matches!(chars[index], '\\' | '`' | '*' | '_' | '$' | '#' | '~')
                {
                    index += 1;
                }
                let plain: String = chars[start..index].iter().collect();
                output.push_str(&escape_html(&plain));
            }
        }
    }
    output
}

fn find_close(chars: &[char], start: usize, delimiter: char) -> Option<usize> {
    let mut index = start;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == delimiter && index > start {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// Parses a `#name(args)[content]` expression at `index` and returns the HTML
/// it renders to plus the index just past the expression.
fn parse_hash(chars: &[char], index: usize) -> (String, usize) {
    let mut cursor = index + 1;
    let name_start = cursor;
    while cursor < chars.len()
        && (chars[cursor].is_alphanumeric() || matches!(chars[cursor], '_' | '-'))
    {
        cursor += 1;
    }
    if cursor == name_start {
        return ("#".to_owned(), index + 1);
    }
    let name: String = chars[name_start..cursor].iter().collect();
    let mut args: Option<String> = None;
    if chars.get(cursor) == Some(&'(') {
        if let Some(end) = balanced_end(chars, cursor, '(', ')') {
            let inner: String = chars[cursor + 1..end - 1].iter().collect();
            args = Some(inner);
            cursor = end;
        }
    }
    let mut content: Option<String> = None;
    if chars.get(cursor) == Some(&'[') {
        if let Some(end) = balanced_end(chars, cursor, '[', ']') {
            let inner: String = chars[cursor + 1..end - 1].iter().collect();
            content = Some(inner);
            cursor = end;
        }
    }

    let rendered = match name.as_str() {
        "pagebreak" => "<hr>".to_owned(),
        "linebreak" => "<br>".to_owned(),
        "parbreak" => "</p><p>".to_owned(),
        "strong" => content
            .map(|inner| format!("<strong>{}</strong>", inline(&inner)))
            .unwrap_or_default(),
        "emph" => content
            .map(|inner| format!("<em>{}</em>", inline(&inner)))
            .unwrap_or_default(),
        "underline" => content
            .map(|inner| format!("<u>{}</u>", inline(&inner)))
            .unwrap_or_default(),
        "strike" => content
            .map(|inner| format!("<s>{}</s>", inline(&inner)))
            .unwrap_or_default(),
        "super" => content
            .map(|inner| format!("<sup>{}</sup>", inline(&inner)))
            .unwrap_or_default(),
        "sub" => content
            .map(|inner| format!("<sub>{}</sub>", inline(&inner)))
            .unwrap_or_default(),
        "quote" => content
            .map(|inner| format!("<blockquote><p>{}</p></blockquote>", inline(&inner)))
            .unwrap_or_default(),
        "heading" => {
            let level = args
                .as_deref()
                .and_then(parse_heading_level)
                .unwrap_or(1)
                .clamp(1, 6);
            let inner = content.unwrap_or_default();
            format!("<h{level}>{}</h{level}>", inline(&inner))
        }
        "link" => {
            let href = args
                .as_deref()
                .and_then(extract_first_string)
                .unwrap_or_default();
            let label = content.unwrap_or_else(|| href.clone());
            format!("<a href=\"{}\">{}</a>", escape_html(&href), inline(&label))
        }
        "image" => {
            let source = args
                .as_deref()
                .and_then(extract_first_string)
                .unwrap_or_default();
            let escaped = escape_html(&source);
            format!("<img src=\"{escaped}\" alt=\"{escaped}\">")
        }
        "box" | "block" | "align" | "text" | "pad" | "place" | "move" | "rotate" | "scale"
        | "figure" => content.map(|inner| inline(&inner)).unwrap_or_default(),
        _ => match content {
            Some(inner) => inline(&inner),
            None => {
                let mut literal = format!("#{name}");
                if let Some(args) = args {
                    literal.push('(');
                    literal.push_str(&args);
                    literal.push(')');
                }
                escape_html(&literal)
            }
        },
    };
    (rendered, cursor)
}

fn parse_heading_level(args: &str) -> Option<usize> {
    let (_, value) = args.split_once("level:")?;
    let digits: String = value
        .trim_start()
        .chars()
        .take_while(|character| character.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn balanced_end(chars: &[char], start: usize, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = start;
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    while index < chars.len() {
        let character = chars[index];
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == quote {
                in_string = None;
            }
            index += 1;
            continue;
        }
        if character == '"' || character == '\'' {
            in_string = Some(character);
            index += 1;
            continue;
        }
        if character == open {
            depth += 1;
        } else if character == close {
            depth -= 1;
            if depth == 0 {
                return Some(index + 1);
            }
        }
        index += 1;
    }
    None
}

fn extract_first_string(args: &str) -> Option<String> {
    let mut chars = args.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '"' && character != '\'' {
            continue;
        }
        let mut value = String::new();
        while let Some(next) = chars.next() {
            if next == '\\' {
                if let Some(escaped) = chars.next() {
                    value.push(escaped);
                }
            } else if next == character {
                return Some(value);
            } else {
                value.push(next);
            }
        }
        return Some(value);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_headings_paragraphs_lists_and_inline_markup() {
        let input = "\
= Title

A paragraph with *bold* and _italic_ and `code` and $x^2$.

- first
- second

+ one
+ two

/ term: definition

#link(\"https://example.com\")[Example]

#pagebreak()
";
        let html = to_html(input);
        assert!(html.contains("<h1>Title</h1>"), "{html}");
        assert!(html.contains("<strong>bold</strong>"), "{html}");
        assert!(html.contains("<em>italic</em>"), "{html}");
        assert!(html.contains("<code>code</code>"), "{html}");
        assert!(html.contains("class=\"math\">x^2</code>"), "{html}");
        assert!(
            html.contains("<ul>") && html.contains("<li>first</li>"),
            "{html}"
        );
        assert!(
            html.contains("<ol>") && html.contains("<li>one</li>"),
            "{html}"
        );
        assert!(html.contains("<dt>term</dt><dd>definition</dd>"), "{html}");
        assert!(
            html.contains("<a href=\"https://example.com\">Example</a>"),
            "{html}"
        );
        assert!(html.contains("<hr>"), "{html}");
    }

    #[test]
    fn skips_directives_comments_and_keeps_raw_blocks_literal() {
        let input = "\
// a comment
#set page(width: 10cm)
#show heading: it => it
#let name = \"world\"

```rust
fn main() { println!(\"<hi>\"); }
```

Escaped \\*stars\\* stay literal.
";
        let html = to_html(input);
        assert!(!html.contains("#set"), "{html}");
        assert!(!html.contains("a comment"), "{html}");
        assert!(
            html.contains("<pre><code class=\"language-rust\">"),
            "{html}"
        );
        assert!(html.contains("println!(&quot;&lt;hi&gt;&quot;)"), "{html}");
        assert!(html.contains("Escaped *stars* stay literal."), "{html}");
    }

    #[test]
    fn unknown_helpers_keep_their_content_and_bare_identifiers_stay_literal() {
        let input = "Before #unknown[kept] and #variable after.";
        let html = to_html(input);
        assert!(html.contains("kept"), "{html}");
        assert!(!html.contains("#unknown"), "{html}");
        assert!(html.contains("#variable"), "{html}");
    }
}

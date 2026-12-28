// SPDX-License-Identifier: GPL-2.0-or-later

//! Writers for the pandoc markup subset.

use super::{escape_xml, odt, roff};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::{output_name, unsupported};
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MarkupKind {
    Djot,
    Org,
    AsciiDoc,
    Wiki,
    DokuWiki,
    Haddock,
    Jira,
    Markua,
    Muse,
    T2t,
    Textile,
    Typst,
    Xwiki,
    Zimwiki,
    Ansi,
}

#[derive(Clone, Copy)]
enum InlineStyle {
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Sup,
    Sub,
}

fn tokens(kind: MarkupKind, style: InlineStyle) -> (&'static str, &'static str) {
    match (kind, style) {
        (MarkupKind::Djot, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::Djot, InlineStyle::Italic) => ("_", "_"),
        (MarkupKind::Djot, InlineStyle::Underline) => ("{+", "+}"),
        (MarkupKind::Djot, InlineStyle::Strike) => ("{-", "-}"),
        (MarkupKind::Djot, InlineStyle::Code) => ("`", "`"),
        (MarkupKind::Djot, InlineStyle::Sup) => ("{^", "^}"),
        (MarkupKind::Djot, InlineStyle::Sub) => ("{~", "~}"),

        (MarkupKind::Org, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::Org, InlineStyle::Italic) => ("/", "/"),
        (MarkupKind::Org, InlineStyle::Underline) => ("_", "_"),
        (MarkupKind::Org, InlineStyle::Strike) => ("+", "+"),
        (MarkupKind::Org, InlineStyle::Code) => ("~", "~"),
        (MarkupKind::Org, InlineStyle::Sup) => ("^{", "}"),
        (MarkupKind::Org, InlineStyle::Sub) => ("_{", "}"),

        (MarkupKind::AsciiDoc, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::AsciiDoc, InlineStyle::Italic) => ("_", "_"),
        (MarkupKind::AsciiDoc, InlineStyle::Underline) => ("[.underline]#", "#"),
        (MarkupKind::AsciiDoc, InlineStyle::Strike) => ("[.line-through]#", "#"),
        (MarkupKind::AsciiDoc, InlineStyle::Code) => ("`", "`"),
        (MarkupKind::AsciiDoc, InlineStyle::Sup) => ("^", "^"),
        (MarkupKind::AsciiDoc, InlineStyle::Sub) => ("~", "~"),

        (MarkupKind::Wiki, InlineStyle::Bold) => ("'''", "'''"),
        (MarkupKind::Wiki, InlineStyle::Italic) => ("''", "''"),
        (MarkupKind::Wiki, InlineStyle::Underline) => ("<u>", "</u>"),
        (MarkupKind::Wiki, InlineStyle::Strike) => ("<s>", "</s>"),
        (MarkupKind::Wiki, InlineStyle::Code) => ("<code>", "</code>"),
        (MarkupKind::Wiki, InlineStyle::Sup) => ("<sup>", "</sup>"),
        (MarkupKind::Wiki, InlineStyle::Sub) => ("<sub>", "</sub>"),

        (MarkupKind::DokuWiki, InlineStyle::Bold) => ("**", "**"),
        (MarkupKind::DokuWiki, InlineStyle::Italic) => ("//", "//"),
        (MarkupKind::DokuWiki, InlineStyle::Underline) => ("__", "__"),
        (MarkupKind::DokuWiki, InlineStyle::Strike) => ("<del>", "</del>"),
        (MarkupKind::DokuWiki, InlineStyle::Code) => ("''", "''"),
        (MarkupKind::DokuWiki, InlineStyle::Sup) => ("^^", "^^"),
        (MarkupKind::DokuWiki, InlineStyle::Sub) => (",,", ",,"),

        (MarkupKind::Haddock, InlineStyle::Bold) => ("**", "**"),
        (MarkupKind::Haddock, InlineStyle::Italic) => ("/", "/"),
        (MarkupKind::Haddock, InlineStyle::Underline) => ("__", "__"),
        (MarkupKind::Haddock, InlineStyle::Strike) => ("", ""),
        (MarkupKind::Haddock, InlineStyle::Code) => ("@", "@"),
        (MarkupKind::Haddock, InlineStyle::Sup) => ("", ""),
        (MarkupKind::Haddock, InlineStyle::Sub) => ("", ""),

        (MarkupKind::Jira, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::Jira, InlineStyle::Italic) => ("_", "_"),
        (MarkupKind::Jira, InlineStyle::Underline) => ("+", "+"),
        (MarkupKind::Jira, InlineStyle::Strike) => ("-", "-"),
        (MarkupKind::Jira, InlineStyle::Code) => ("{{", "}}"),
        (MarkupKind::Jira, InlineStyle::Sup) => ("^", "^"),
        (MarkupKind::Jira, InlineStyle::Sub) => ("~", "~"),

        (MarkupKind::Markua, InlineStyle::Bold) => ("**", "**"),
        (MarkupKind::Markua, InlineStyle::Italic) => ("*", "*"),
        (MarkupKind::Markua, InlineStyle::Underline) => ("<u>", "</u>"),
        (MarkupKind::Markua, InlineStyle::Strike) => ("~~", "~~"),
        (MarkupKind::Markua, InlineStyle::Code) => ("`", "`"),
        (MarkupKind::Markua, InlineStyle::Sup) => ("^", "^"),
        (MarkupKind::Markua, InlineStyle::Sub) => ("~", "~"),

        (MarkupKind::Muse, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::Muse, InlineStyle::Italic) => ("/", "/"),
        (MarkupKind::Muse, InlineStyle::Underline) => ("_", "_"),
        (MarkupKind::Muse, InlineStyle::Strike) => ("-", "-"),
        (MarkupKind::Muse, InlineStyle::Code) => ("=", "="),
        (MarkupKind::Muse, InlineStyle::Sup) => ("", ""),
        (MarkupKind::Muse, InlineStyle::Sub) => ("", ""),

        (MarkupKind::T2t, InlineStyle::Bold) => ("**", "**"),
        (MarkupKind::T2t, InlineStyle::Italic) => ("//", "//"),
        (MarkupKind::T2t, InlineStyle::Underline) => ("__", "__"),
        (MarkupKind::T2t, InlineStyle::Strike) => ("--", "--"),
        (MarkupKind::T2t, InlineStyle::Code) => ("`", "`"),
        (MarkupKind::T2t, InlineStyle::Sup) => ("", ""),
        (MarkupKind::T2t, InlineStyle::Sub) => ("", ""),

        (MarkupKind::Textile, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::Textile, InlineStyle::Italic) => ("_", "_"),
        (MarkupKind::Textile, InlineStyle::Underline) => ("+", "+"),
        (MarkupKind::Textile, InlineStyle::Strike) => ("-", "-"),
        (MarkupKind::Textile, InlineStyle::Code) => ("@", "@"),
        (MarkupKind::Textile, InlineStyle::Sup) => ("^", "^"),
        (MarkupKind::Textile, InlineStyle::Sub) => ("~", "~"),

        (MarkupKind::Typst, InlineStyle::Bold) => ("*", "*"),
        (MarkupKind::Typst, InlineStyle::Italic) => ("_", "_"),
        (MarkupKind::Typst, InlineStyle::Underline) => ("#underline[", "]"),
        (MarkupKind::Typst, InlineStyle::Strike) => ("#strike[", "]"),
        (MarkupKind::Typst, InlineStyle::Code) => ("`", "`"),
        (MarkupKind::Typst, InlineStyle::Sup) => ("#super[", "]"),
        (MarkupKind::Typst, InlineStyle::Sub) => ("#sub[", "]"),

        (MarkupKind::Xwiki, InlineStyle::Bold) => ("**", "**"),
        (MarkupKind::Xwiki, InlineStyle::Italic) => ("//", "//"),
        (MarkupKind::Xwiki, InlineStyle::Underline) => ("__", "__"),
        (MarkupKind::Xwiki, InlineStyle::Strike) => ("~~", "~~"),
        (MarkupKind::Xwiki, InlineStyle::Code) => ("##", "##"),
        (MarkupKind::Xwiki, InlineStyle::Sup) => ("^^", "^^"),
        (MarkupKind::Xwiki, InlineStyle::Sub) => (",,", ",,"),

        (MarkupKind::Zimwiki, InlineStyle::Bold) => ("**", "**"),
        (MarkupKind::Zimwiki, InlineStyle::Italic) => ("//", "//"),
        (MarkupKind::Zimwiki, InlineStyle::Underline) => ("__", "__"),
        (MarkupKind::Zimwiki, InlineStyle::Strike) => ("~~", "~~"),
        (MarkupKind::Zimwiki, InlineStyle::Code) => ("''", "''"),
        (MarkupKind::Zimwiki, InlineStyle::Sup) => ("", ""),
        (MarkupKind::Zimwiki, InlineStyle::Sub) => ("", ""),

        (MarkupKind::Ansi, InlineStyle::Bold) => ("\x1b[1m", "\x1b[0m"),
        (MarkupKind::Ansi, InlineStyle::Italic) => ("\x1b[3m", "\x1b[0m"),
        (MarkupKind::Ansi, InlineStyle::Underline) => ("\x1b[4m", "\x1b[0m"),
        (MarkupKind::Ansi, InlineStyle::Strike) => ("\x1b[9m", "\x1b[0m"),
        (MarkupKind::Ansi, InlineStyle::Code) => ("\x1b[36m", "\x1b[0m"),
        (MarkupKind::Ansi, InlineStyle::Sup) => ("", ""),
        (MarkupKind::Ansi, InlineStyle::Sub) => ("", ""),
    }
}

fn escape_text(kind: MarkupKind, text: &str) -> String {
    match kind {
        MarkupKind::Typst => {
            let mut out = String::with_capacity(text.len());
            for character in text.chars() {
                if matches!(
                    character,
                    '\\' | '*' | '_' | '`' | '#' | '$' | '@' | '<' | '>' | '~'
                ) {
                    out.push('\\');
                }
                out.push(character);
            }
            out
        }
        MarkupKind::Djot => {
            let mut out = String::with_capacity(text.len());
            for character in text.chars() {
                if matches!(character, '\\' | '*' | '_' | '`' | '[' | ']') {
                    out.push('\\');
                }
                out.push(character);
            }
            out
        }
        _ => text.to_owned(),
    }
}

fn heading(kind: MarkupKind, level: u8, text: &str) -> String {
    let level = level.clamp(1, 6);
    match kind {
        MarkupKind::Djot | MarkupKind::Markua => format!("{} {text}", "#".repeat(level as usize)),
        MarkupKind::Org => format!("{} {text}", "*".repeat(level as usize)),
        MarkupKind::AsciiDoc | MarkupKind::Typst => {
            format!("{} {text}", "=".repeat(level as usize))
        }
        MarkupKind::Wiki | MarkupKind::Xwiki => {
            let marks = "=".repeat(level as usize);
            format!("{marks} {text} {marks}")
        }
        MarkupKind::DokuWiki | MarkupKind::Zimwiki => {
            let marks = "=".repeat((7 - level) as usize);
            format!("{marks} {text} {marks}")
        }
        MarkupKind::Haddock => {
            let marks = "=".repeat(level as usize);
            format!("{marks} {text} {marks}")
        }
        MarkupKind::Jira | MarkupKind::Textile => format!("h{level}. {text}"),
        MarkupKind::Muse => format!("{} {text}", "*".repeat(level as usize)),
        MarkupKind::T2t => format!("{} {text}", "=".repeat(level as usize)),
        MarkupKind::Ansi => format!("\x1b[1;4m{text}\x1b[0m"),
    }
}

fn link(kind: MarkupKind, url: &str, label: &str) -> String {
    let label = if label.trim().is_empty() { url } else { label };
    match kind {
        MarkupKind::Djot | MarkupKind::Markua => format!("[{label}]({url})"),
        MarkupKind::Org => {
            if label == url {
                format!("[[{url}]]")
            } else {
                format!("[[{url}][{label}]]")
            }
        }
        MarkupKind::AsciiDoc => {
            if label == url {
                url.to_owned()
            } else {
                format!("{url}[{label}]")
            }
        }
        MarkupKind::Wiki => {
            if url.starts_with("http://") || url.starts_with("https://") {
                if label == url {
                    format!("[{url}]")
                } else {
                    format!("[{url} {label}]")
                }
            } else {
                format!("[[{url}|{label}]]")
            }
        }
        MarkupKind::DokuWiki | MarkupKind::Zimwiki => format!("[[{url}|{label}]]"),
        MarkupKind::Haddock => {
            if label == url {
                format!("<{url}>")
            } else {
                format!("[{label}]({url})")
            }
        }
        MarkupKind::Jira => {
            if label == url {
                format!("[{url}]")
            } else {
                format!("[{label}|{url}]")
            }
        }
        MarkupKind::Muse => {
            if label == url {
                format!("[[{url}]]")
            } else {
                format!("[[{url}][{label}]]")
            }
        }
        MarkupKind::T2t => {
            if label == url {
                format!("[{url}]")
            } else {
                format!("[{label} {url}]")
            }
        }
        MarkupKind::Textile => format!("\"{label}\":{url}"),
        MarkupKind::Typst => {
            if label == url {
                format!("#link(\"{url}\")")
            } else {
                format!("#link(\"{url}\")[{label}]")
            }
        }
        MarkupKind::Xwiki => {
            if label == url {
                format!("[[{url}]]")
            } else {
                format!("[[{label}>>{url}]]")
            }
        }
        MarkupKind::Ansi => {
            if label == url {
                url.to_owned()
            } else {
                format!("{label} ({url})")
            }
        }
    }
}

fn image(kind: MarkupKind, src: &str, alt: &str) -> String {
    match kind {
        MarkupKind::Djot | MarkupKind::Markua => format!("![{alt}]({src})"),
        MarkupKind::Org => format!("[[{src}]]"),
        MarkupKind::AsciiDoc => format!("image:{src}[{alt}]"),
        MarkupKind::Wiki => format!("[[File:{src}|{alt}]]"),
        MarkupKind::DokuWiki | MarkupKind::Zimwiki => format!("{{{{{src}|{alt}}}}}"),
        MarkupKind::Haddock => format!("[{alt}]({src})"),
        MarkupKind::Jira => format!("!{src}!"),
        MarkupKind::Muse => format!("[[{src}]]"),
        MarkupKind::T2t => format!("[{src}]"),
        MarkupKind::Textile => format!("!{src}!"),
        MarkupKind::Typst => format!("#image(\"{src}\")"),
        MarkupKind::Xwiki => format!("[[image:{src}]]"),
        MarkupKind::Ansi => format!("[image: {alt}]"),
    }
}

fn bullet(kind: MarkupKind, depth: usize) -> String {
    match kind {
        MarkupKind::Djot | MarkupKind::Org | MarkupKind::Markua | MarkupKind::Typst => {
            format!("{}- ", "  ".repeat(depth))
        }
        MarkupKind::AsciiDoc => "* ".repeat(depth + 1),
        MarkupKind::Wiki | MarkupKind::Jira | MarkupKind::Xwiki => {
            format!("{} ", "*".repeat(depth + 1))
        }
        MarkupKind::DokuWiki | MarkupKind::Zimwiki => format!("{}* ", "  ".repeat(depth)),
        MarkupKind::Haddock => "* ".to_owned(),
        MarkupKind::Muse => format!("{} - ", " ".repeat(depth)),
        MarkupKind::T2t => format!("{} ", "-".repeat(depth + 1)),
        MarkupKind::Textile => format!("{} ", "*".repeat(depth + 1)),
        MarkupKind::Ansi => format!("{}• ", "  ".repeat(depth)),
    }
}

fn ordered(kind: MarkupKind, depth: usize, index: usize) -> String {
    match kind {
        MarkupKind::Djot | MarkupKind::Org | MarkupKind::Markua => {
            format!("{}{index}. ", "  ".repeat(depth))
        }
        MarkupKind::AsciiDoc => ". ".repeat(depth + 1),
        MarkupKind::Wiki | MarkupKind::Jira => format!("{} ", "#".repeat(depth + 1)),
        MarkupKind::DokuWiki => format!("{}- ", "  ".repeat(depth)),
        MarkupKind::Haddock => format!("{index}. "),
        MarkupKind::Muse => format!("{} {index}. ", " ".repeat(depth)),
        MarkupKind::T2t => format!("{} ", "+".repeat(depth + 1)),
        MarkupKind::Textile => format!("{} ", "#".repeat(depth + 1)),
        MarkupKind::Typst => format!("{}+ ", "  ".repeat(depth)),
        MarkupKind::Xwiki => format!("{} ", "1.".repeat(depth + 1)),
        MarkupKind::Zimwiki => format!("{}{index}. ", "  ".repeat(depth)),
        MarkupKind::Ansi => format!("{}{index}. ", "  ".repeat(depth)),
    }
}

fn code_block(kind: MarkupKind, lang: &str, code: &str) -> String {
    let code = code.trim_end_matches('\n');
    match kind {
        MarkupKind::Djot | MarkupKind::Markua | MarkupKind::Typst => {
            format!("```{lang}\n{code}\n```")
        }
        MarkupKind::Org => {
            if lang.is_empty() {
                format!("#+BEGIN_SRC\n{code}\n#+END_SRC")
            } else {
                format!("#+BEGIN_SRC {lang}\n{code}\n#+END_SRC")
            }
        }
        MarkupKind::AsciiDoc => {
            if lang.is_empty() {
                format!("----\n{code}\n----")
            } else {
                format!("[source,{lang}]\n----\n{code}\n----")
            }
        }
        MarkupKind::Wiki => format!("<pre>{code}</pre>"),
        MarkupKind::DokuWiki => format!("<code>\n{code}\n</code>"),
        MarkupKind::Haddock => code
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        MarkupKind::Jira => {
            if lang.is_empty() {
                format!("{{code}}\n{code}\n{{code}}")
            } else {
                format!("{{code:{lang}}}\n{code}\n{{code}}")
            }
        }
        MarkupKind::Muse => format!("<example>\n{code}\n</example>"),
        MarkupKind::T2t => format!("```\n{code}\n```"),
        MarkupKind::Textile => format!("bc. {code}"),
        MarkupKind::Xwiki => {
            if lang.is_empty() {
                format!("{{{{code}}}}\n{code}\n{{{{/code}}}}")
            } else {
                format!("{{{{code language=\"{lang}\"}}}}\n{code}\n{{{{/code}}}}")
            }
        }
        MarkupKind::Zimwiki => format!("~~~\n{code}\n~~~"),
        MarkupKind::Ansi => format!("\x1b[36m{code}\x1b[0m"),
    }
}

fn hr(kind: MarkupKind) -> &'static str {
    match kind {
        MarkupKind::Djot => "* * *",
        MarkupKind::Org => "-----",
        MarkupKind::AsciiDoc => "'''",
        MarkupKind::Wiki
        | MarkupKind::DokuWiki
        | MarkupKind::Haddock
        | MarkupKind::Muse
        | MarkupKind::Xwiki
        | MarkupKind::Zimwiki => "----",
        MarkupKind::Jira | MarkupKind::Markua | MarkupKind::Textile => "---",
        MarkupKind::T2t => "--------------------",
        MarkupKind::Typst => "#line(length: 100%)",
        MarkupKind::Ansi => "────────────────────",
    }
}

fn table(kind: MarkupKind, rows: &[Vec<String>], header: bool) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    match kind {
        MarkupKind::Wiki => {
            let mut out = String::from("{| class=\"wikitable\"\n");
            for (index, row) in rows.iter().enumerate() {
                if index == 0 && header {
                    out.push_str("! ");
                    out.push_str(&row.join(" !! "));
                    out.push('\n');
                    out.push_str("|-\n");
                } else {
                    out.push_str("| ");
                    out.push_str(&row.join(" || "));
                    out.push('\n');
                }
            }
            out.push_str("|}");
            out
        }
        MarkupKind::DokuWiki => {
            let mut out = String::new();
            for (index, row) in rows.iter().enumerate() {
                let is_header = index == 0 && header;
                let delimiter = if is_header { " ^ " } else { " | " };
                out.push_str(&format!(
                    "{}{}{}",
                    if is_header { "^" } else { "|" },
                    row.join(delimiter),
                    if is_header { " ^" } else { " |" }
                ));
                out.push('\n');
            }
            out.trim_end().to_owned()
        }
        MarkupKind::Jira => {
            let mut out = String::new();
            for (index, row) in rows.iter().enumerate() {
                if index == 0 && header {
                    out.push_str(&format!("|| {} ||\n", row.join(" || ")));
                } else {
                    out.push_str(&format!("| {} |\n", row.join(" | ")));
                }
            }
            out.trim_end().to_owned()
        }
        MarkupKind::Textile => {
            let mut out = String::new();
            for (index, row) in rows.iter().enumerate() {
                if index == 0 && header {
                    let cells: Vec<String> = row.iter().map(|cell| format!("_. {cell}")).collect();
                    out.push_str(&format!("| {} |\n", cells.join(" | ")));
                } else {
                    out.push_str(&format!("| {} |\n", row.join(" | ")));
                }
            }
            out.trim_end().to_owned()
        }
        MarkupKind::Xwiki => {
            let mut out = String::new();
            for (index, row) in rows.iter().enumerate() {
                if index == 0 && header {
                    let cells: Vec<String> = row.iter().map(|cell| format!("= {cell}")).collect();
                    out.push_str(&format!("| {} |\n", cells.join(" | ")));
                } else {
                    out.push_str(&format!("| {} |\n", row.join(" | ")));
                }
            }
            out.trim_end().to_owned()
        }
        MarkupKind::Typst => {
            let mut out = format!("#table(columns: {columns}");
            for row in rows {
                for cell in row {
                    out.push_str(&format!(", [{cell}]"));
                }
            }
            out.push(')');
            out
        }
        MarkupKind::Ansi => {
            let mut out = String::new();
            for (index, row) in rows.iter().enumerate() {
                let line = row.join(" | ");
                if index == 0 && header {
                    out.push_str(&format!("\x1b[1m{line}\x1b[0m\n"));
                } else {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
            out.trim_end().to_owned()
        }
        MarkupKind::Haddock => rows
            .iter()
            .map(|row| row.join(" | "))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => {
            let mut out = String::new();
            for (index, row) in rows.iter().enumerate() {
                out.push_str(&format!("| {} |\n", row.join(" | ")));
                if index == 0 && header {
                    out.push_str(&format!("|{}|\n", "---|".repeat(columns)));
                }
            }
            out.trim_end().to_owned()
        }
    }
}

fn blockquote(kind: MarkupKind, inner: &str) -> String {
    match kind {
        MarkupKind::Org => format!("#+BEGIN_QUOTE\n{inner}\n#+END_QUOTE"),
        MarkupKind::AsciiDoc => format!("____\n{inner}\n____"),
        MarkupKind::Muse => format!("<quote>\n{inner}\n</quote>"),
        MarkupKind::Typst => format!("#quote(block: true)[\n{inner}\n]"),
        _ => inner
            .lines()
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn line_break(kind: MarkupKind) -> &'static str {
    match kind {
        MarkupKind::AsciiDoc => " +\n",
        MarkupKind::DokuWiki => "\\\\ ",
        MarkupKind::Wiki => "<br>",
        _ => "\n",
    }
}

fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending = false;
    for character in text.chars() {
        if character.is_whitespace() {
            pending = true;
            continue;
        }
        if pending && !out.is_empty() {
            out.push(' ');
        }
        pending = false;
        out.push(character);
    }
    if text.ends_with(char::is_whitespace) && !out.is_empty() {
        out.push(' ');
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

fn render_inline(node: &Handle, kind: MarkupKind, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => {
            let text = collapse(&contents.borrow());
            out.push_str(&escape_text(kind, &text));
        }
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push_str(line_break(kind)),
                "strong" | "b" => wrap_inline(node, kind, InlineStyle::Bold, out),
                "em" | "i" => wrap_inline(node, kind, InlineStyle::Italic, out),
                "u" => wrap_inline(node, kind, InlineStyle::Underline, out),
                "s" | "del" | "strike" => wrap_inline(node, kind, InlineStyle::Strike, out),
                "sup" => wrap_inline(node, kind, InlineStyle::Sup, out),
                "sub" => wrap_inline(node, kind, InlineStyle::Sub, out),
                "code" | "tt" | "kbd" | "samp" => {
                    let (open, close) = tokens(kind, InlineStyle::Code);
                    out.push_str(open);
                    out.push_str(&escape_text(kind, &node_text(node)));
                    out.push_str(close);
                }
                "a" => {
                    let href = attribute(node, "href").unwrap_or_default();
                    let mut label = String::new();
                    render_inline_children(node, kind, &mut label);
                    out.push_str(&link(kind, &href, label.trim()));
                }
                "img" => {
                    let src = attribute(node, "src").unwrap_or_default();
                    let alt = attribute(node, "alt").unwrap_or_default();
                    out.push_str(&image(kind, &src, &alt));
                }
                _ => render_inline_children(node, kind, out),
            }
        }
        _ => {}
    }
}

fn wrap_inline(node: &Handle, kind: MarkupKind, style: InlineStyle, out: &mut String) {
    let (open, close) = tokens(kind, style);
    if open.is_empty() && close.is_empty() {
        render_inline_children(node, kind, out);
        return;
    }
    let mut content = String::new();
    render_inline_children(node, kind, &mut content);
    if content.trim().is_empty() {
        return;
    }
    out.push_str(open);
    out.push_str(&content);
    out.push_str(close);
}

fn render_inline_children(node: &Handle, kind: MarkupKind, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_inline(child, kind, out);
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
            | "main"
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

fn flush_inline(buffer: &mut String, out: &mut String) {
    let content = buffer.trim();
    if !content.is_empty() {
        out.push_str(content);
        out.push_str("\n\n");
    }
    buffer.clear();
}

fn render_blocks(node: &Handle, kind: MarkupKind, out: &mut String, depth: usize) {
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
            flush_inline(&mut inline_buffer, out);
            render_block(child, kind, &local, out, depth);
        } else {
            render_inline(child, kind, &mut inline_buffer);
        }
    }
    flush_inline(&mut inline_buffer, out);
}

fn render_block(node: &Handle, kind: MarkupKind, local: &str, out: &mut String, depth: usize) {
    match local {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = local[1..].parse::<u8>().unwrap_or(1);
            let mut content = String::new();
            render_inline_children(node, kind, &mut content);
            let content = content.trim();
            if !content.is_empty() {
                out.push_str(&heading(kind, level, content));
                out.push_str("\n\n");
            }
        }
        "p" => {
            let mut content = String::new();
            render_inline_children(node, kind, &mut content);
            let content = content.trim();
            if !content.is_empty() {
                out.push_str(content);
                out.push_str("\n\n");
            }
        }
        "blockquote" => {
            let mut inner = String::new();
            render_blocks(node, kind, &mut inner, depth);
            let inner = inner.trim();
            if !inner.is_empty() {
                out.push_str(&blockquote(kind, inner));
                out.push_str("\n\n");
            }
        }
        "ul" | "ol" => {
            let ordered_list = local == "ol";
            render_list(node, kind, ordered_list, out, depth);
            out.push('\n');
        }
        "pre" => {
            let code = node_text(node);
            let lang = attribute(node, "class")
                .and_then(|class| {
                    class
                        .split_whitespace()
                        .find_map(|part| part.strip_prefix("language-").map(str::to_owned))
                })
                .unwrap_or_default();
            out.push_str(&code_block(kind, &lang, &code));
            out.push_str("\n\n");
        }
        "table" => {
            let mut rows = Vec::new();
            let mut header = false;
            collect_table_rows(node, kind, &mut rows, &mut header);
            if !rows.is_empty() {
                out.push_str(&table(kind, &rows, header));
                out.push_str("\n\n");
            }
        }
        "hr" => {
            out.push_str(hr(kind));
            out.push_str("\n\n");
        }
        _ => render_blocks(node, kind, out, depth),
    }
}

fn render_list(
    node: &Handle,
    kind: MarkupKind,
    ordered_list: bool,
    out: &mut String,
    depth: usize,
) {
    let mut index = 0;
    for child in node.children.borrow().iter() {
        if let NodeData::Element { name, .. } = &child.data {
            if !name.local.to_string().eq_ignore_ascii_case("li") {
                continue;
            }
            index += 1;
            let prefix = if ordered_list {
                ordered(kind, depth, index)
            } else {
                bullet(kind, depth)
            };
            let mut content = String::new();
            let mut nested = Vec::new();
            for item_child in child.children.borrow().iter() {
                let nested_kind = match &item_child.data {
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
                if let Some(local) = nested_kind {
                    nested.push((item_child.clone(), local));
                } else {
                    render_inline(item_child, kind, &mut content);
                }
            }
            out.push_str(&prefix);
            out.push_str(content.trim());
            out.push('\n');
            for (nested_node, nested_local) in nested {
                render_list(&nested_node, kind, nested_local == "ol", out, depth + 1);
            }
        }
    }
}

fn collect_table_rows(
    node: &Handle,
    kind: MarkupKind,
    rows: &mut Vec<Vec<String>>,
    header: &mut bool,
) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if local == "tr" {
            let mut row = Vec::new();
            for cell in node.children.borrow().iter() {
                if let NodeData::Element { name, .. } = &cell.data {
                    let cell_name = name.local.to_string().to_ascii_lowercase();
                    if matches!(cell_name.as_str(), "td" | "th") {
                        if cell_name == "th" {
                            *header = true;
                        }
                        let mut content = String::new();
                        render_inline_children(cell, kind, &mut content);
                        row.push(content.trim().to_owned());
                    }
                }
            }
            if !row.is_empty() {
                rows.push(row);
            }
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_table_rows(child, kind, rows, header);
    }
}

fn render_markup(html: &str, kind: MarkupKind) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut out = String::new();
    render_blocks(&dom.document, kind, &mut out, 0);
    out.trim_end().to_owned() + "\n"
}

// ---- FB2 ------------------------------------------------------------------

fn write_fb2(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut title = String::new();
    let mut body = String::new();
    let mut first_heading = true;
    render_fb2_blocks(&dom.document, &mut body, &mut title, &mut first_heading);
    let title = if title.trim().is_empty() {
        "Converted document".to_owned()
    } else {
        title.trim().to_owned()
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<FictionBook xmlns=\"http://www.gribuser.ru/xml/fictionbook/2.0\" xmlns:l=\"http://www.w3.org/1999/xlink\">\n<description><title-info><genre>nonfiction</genre><author><first-name>Unknown</first-name></author><book-title>{}</book-title></title-info></description>\n<body><section>{body}</section></body>\n</FictionBook>\n",
        escape_xml(&title)
    )
}

fn render_fb2_blocks(
    node: &Handle,
    out: &mut String,
    title: &mut String,
    first_heading: &mut bool,
) {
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
            if !inline_buffer.trim().is_empty() {
                out.push_str(&format!("<p>{}</p>", inline_buffer.trim()));
            }
            inline_buffer.clear();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let mut content = String::new();
                    render_fb2_inline_children(child, &mut content);
                    let content = content.trim();
                    if !content.is_empty() {
                        if *first_heading && title.is_empty() {
                            *title = content.to_owned();
                            *first_heading = false;
                        }
                        out.push_str(&format!("<title><p>{content}</p></title>"));
                    }
                }
                "p" => {
                    let mut content = String::new();
                    render_fb2_inline_children(child, &mut content);
                    let content = content.trim();
                    if !content.is_empty() {
                        out.push_str(&format!("<p>{content}</p>"));
                    }
                }
                "blockquote" => {
                    let mut inner = String::new();
                    render_fb2_blocks(child, &mut inner, title, first_heading);
                    out.push_str(&format!("<cite>{inner}</cite>"));
                }
                "ul" | "ol" => {
                    for item in child.children.borrow().iter() {
                        if let NodeData::Element { name, .. } = &item.data {
                            if name.local.to_string().eq_ignore_ascii_case("li") {
                                let mut content = String::new();
                                render_fb2_inline_children(item, &mut content);
                                let content = content.trim();
                                if !content.is_empty() {
                                    out.push_str(&format!("<p>• {content}</p>"));
                                }
                            }
                        }
                    }
                }
                "pre" => {
                    let code = node_text(child);
                    out.push_str(&format!("<code>{}</code>", escape_xml(&code)));
                }
                "table" => {
                    let mut rows = Vec::new();
                    let mut header = false;
                    collect_table_rows(child, MarkupKind::Djot, &mut rows, &mut header);
                    out.push_str("<table>");
                    for row in rows {
                        out.push_str("<tr>");
                        for cell in row {
                            out.push_str(&format!("<td><p>{}</p></td>", escape_xml(&cell)));
                        }
                        out.push_str("</tr>");
                    }
                    out.push_str("</table>");
                }
                "hr" => out.push_str("<empty-line/>"),
                _ => render_fb2_blocks(child, out, title, first_heading),
            }
        } else {
            render_fb2_inline(child, &mut inline_buffer);
        }
    }
    if !inline_buffer.trim().is_empty() {
        out.push_str(&format!("<p>{}</p>", inline_buffer.trim()));
    }
}

fn render_fb2_inline_children(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_fb2_inline(child, out);
    }
}

fn render_fb2_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&escape_xml(&collapse(&contents.borrow()))),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push_str("<empty-line/>"),
                "strong" | "b" => {
                    let mut inner = String::new();
                    render_fb2_inline_children(node, &mut inner);
                    out.push_str(&format!("<strong>{}</strong>", inner.trim()));
                }
                "em" | "i" => {
                    let mut inner = String::new();
                    render_fb2_inline_children(node, &mut inner);
                    out.push_str(&format!("<emphasis>{}</emphasis>", inner.trim()));
                }
                "s" | "del" | "strike" => {
                    let mut inner = String::new();
                    render_fb2_inline_children(node, &mut inner);
                    out.push_str(&format!("<strikethrough>{}</strikethrough>", inner.trim()));
                }
                "code" | "tt" | "kbd" | "samp" => {
                    out.push_str(&format!("<code>{}</code>", escape_xml(&node_text(node))));
                }
                "a" => {
                    let href = attribute(node, "href").unwrap_or_default();
                    let mut inner = String::new();
                    render_fb2_inline_children(node, &mut inner);
                    out.push_str(&format!(
                        "<a l:href=\"{}\">{}</a>",
                        escape_xml(&href),
                        inner.trim()
                    ));
                }
                "img" => {
                    let src = attribute(node, "src").unwrap_or_default();
                    out.push_str(&format!("<image l:href=\"{}\"/>", escape_xml(&src)));
                }
                _ => render_fb2_inline_children(node, out),
            }
        }
        _ => {}
    }
}

// ---- OPML -----------------------------------------------------------------

fn write_opml(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut title = String::new();
    let mut body = String::new();
    render_opml_blocks(&dom.document, &mut body, &mut title);
    let title = if title.trim().is_empty() {
        "Converted document".to_owned()
    } else {
        title.trim().to_owned()
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<opml version=\"2.0\">\n<head><title>{}</title></head>\n<body>\n{body}\n</body>\n</opml>\n",
        escape_xml(&title)
    )
}

fn render_opml_blocks(node: &Handle, out: &mut String, title: &mut String) {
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
            if !inline_buffer.trim().is_empty() {
                out.push_str(&format!(
                    "<outline text=\"{}\"/>\n",
                    escape_xml(inline_buffer.trim())
                ));
            }
            inline_buffer.clear();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let text = collapse(&node_text(child));
                    let text = text.trim();
                    if !text.is_empty() {
                        if title.is_empty() {
                            *title = text.to_owned();
                        }
                        out.push_str(&format!("<outline text=\"{}\">\n", escape_xml(text)));
                        render_opml_blocks(child, out, title);
                        out.push_str("</outline>\n");
                    }
                }
                "p" => {
                    let text = collapse(&node_text(child));
                    let text = text.trim();
                    if !text.is_empty() {
                        out.push_str(&format!("<outline text=\"{}\"/>\n", escape_xml(text)));
                    }
                }
                "ul" | "ol" => {
                    out.push_str("<outline text=\"List\">\n");
                    for item in child.children.borrow().iter() {
                        if let NodeData::Element { name, .. } = &item.data {
                            if name.local.to_string().eq_ignore_ascii_case("li") {
                                let text = collapse(&node_text(item));
                                let text = text.trim();
                                if !text.is_empty() {
                                    out.push_str(&format!(
                                        "<outline text=\"{}\"/>\n",
                                        escape_xml(text)
                                    ));
                                }
                            }
                        }
                    }
                    out.push_str("</outline>\n");
                }
                _ => render_opml_blocks(child, out, title),
            }
        } else {
            let text = collapse(&node_text(child));
            inline_buffer.push_str(&text);
        }
    }
    if !inline_buffer.trim().is_empty() {
        out.push_str(&format!(
            "<outline text=\"{}\"/>\n",
            escape_xml(inline_buffer.trim())
        ));
    }
}

// ---- Jupyter notebook -----------------------------------------------------

fn write_ipynb(input_name: &str, html: &str) -> Result<Vec<ConvertedFile>, ConvertError> {
    let markdown = crate::ebook::convert_document(
        input_name,
        html.as_bytes(),
        "html",
        OutputFormat::Markdown,
    )?;
    let text = String::from_utf8_lossy(&markdown[0].bytes);
    let source: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let notebook = serde_json::json!({
        "cells": [{
            "cell_type": "markdown",
            "metadata": {},
            "source": source,
        }],
        "metadata": {
            "kernelspec": {
                "display_name": "Python 3",
                "language": "python",
                "name": "python3"
            },
            "language_info": {
                "name": "python"
            }
        },
        "nbformat": 4,
        "nbformat_minor": 5
    });
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Ipynb.extension()),
        bytes: serde_json::to_vec_pretty(&notebook)?,
    }])
}

// ---- BibTeX ---------------------------------------------------------------

fn bibtex_escape(text: &str) -> String {
    let mut out = String::new();
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '&' => out.push_str("\\&"),
            '%' => out.push_str("\\%"),
            '#' => out.push_str("\\#"),
            '_' => out.push_str("\\_"),
            '$' => out.push_str("\\$"),
            '~' => out.push_str("\\~{}"),
            '^' => out.push_str("\\^{}"),
            character => out.push(character),
        }
    }
    out
}

fn write_bibtex(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut title = String::new();
    let mut body = String::new();
    collect_bibtex(&dom.document, &mut title, &mut body);
    let title = if title.trim().is_empty() {
        "Converted document".to_owned()
    } else {
        title.trim().to_owned()
    };
    let note = collapse(&body);
    let note = note.trim();
    let mut out = String::from("@misc{converted,\n");
    out.push_str(&format!("  title = {{{}}},\n", bibtex_escape(&title)));
    if !note.is_empty() {
        out.push_str(&format!("  note = {{{}}},\n", bibtex_escape(note)));
    }
    out.push_str("}\n");
    out
}

fn collect_bibtex(node: &Handle, title: &mut String, body: &mut String) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if matches!(local.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") && title.is_empty() {
            *title = collapse(&node_text(node));
            return;
        }
    }
    match &node.data {
        NodeData::Text { contents } => {
            body.push_str(&contents.borrow());
            body.push(' ');
        }
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            if matches!(local.as_str(), "script" | "style" | "head") {
                return;
            }
            for child in node.children.borrow().iter() {
                collect_bibtex(child, title, body);
            }
            if is_block(&local) {
                body.push(' ');
            }
        }
        _ => {
            for child in node.children.borrow().iter() {
                collect_bibtex(child, title, body);
            }
        }
    }
}

// ---- ICML -----------------------------------------------------------------

fn write_icml(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut story = String::new();
    render_icml_blocks(&dom.document, &mut story);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Document DOMVersion=\"8.0\" Self=\"d\">\n<Story Self=\"story1\">\n{story}</Story>\n</Document>\n"
    )
}

fn render_icml_blocks(node: &Handle, out: &mut String) {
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
            if !inline_buffer.trim().is_empty() {
                out.push_str(&icml_paragraph("Paragraph", inline_buffer.trim()));
            }
            inline_buffer.clear();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = local[1..].parse::<u8>().unwrap_or(1);
                    let mut content = String::new();
                    render_icml_inline_children(child, &mut content);
                    if !content.trim().is_empty() {
                        out.push_str(&icml_paragraph(&format!("Heading{level}"), content.trim()));
                    }
                }
                "p" => {
                    let mut content = String::new();
                    render_icml_inline_children(child, &mut content);
                    if !content.trim().is_empty() {
                        out.push_str(&icml_paragraph("Paragraph", content.trim()));
                    }
                }
                "ul" | "ol" => {
                    for item in child.children.borrow().iter() {
                        if let NodeData::Element { name, .. } = &item.data {
                            if name.local.to_string().eq_ignore_ascii_case("li") {
                                let mut content = String::new();
                                render_icml_inline_children(item, &mut content);
                                if !content.trim().is_empty() {
                                    out.push_str(&icml_paragraph(
                                        "Bullet",
                                        &format!("• {}", content.trim()),
                                    ));
                                }
                            }
                        }
                    }
                }
                "pre" => {
                    let code = node_text(child);
                    out.push_str(&icml_paragraph("Code", &escape_xml(&code)));
                }
                "blockquote" => render_icml_blocks(child, out),
                "hr" => out.push_str(&icml_paragraph("Paragraph", "—")),
                _ => render_icml_blocks(child, out),
            }
        } else {
            render_icml_inline(child, &mut inline_buffer);
        }
    }
    if !inline_buffer.trim().is_empty() {
        out.push_str(&icml_paragraph("Paragraph", inline_buffer.trim()));
    }
}

fn icml_paragraph(style: &str, content: &str) -> String {
    format!(
        "<ParagraphStyleRange AppliedParagraphStyle=\"ParagraphStyle/{style}\"><CharacterStyleRange AppliedCharacterStyle=\"CharacterStyle/$ID/[No character style]\"><Content>{content}</Content></CharacterStyleRange></ParagraphStyleRange>\n"
    )
}

fn render_icml_inline_children(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_icml_inline(child, out);
    }
}

fn render_icml_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&escape_xml(&collapse(&contents.borrow()))),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push('\n'),
                "strong" | "b" => {
                    let mut inner = String::new();
                    render_icml_inline_children(node, &mut inner);
                    out.push_str(&format!(
                        "<CharacterStyleRange AppliedCharacterStyle=\"CharacterStyle/Bold\"><Content>{}</Content></CharacterStyleRange>",
                        inner.trim()
                    ));
                }
                "em" | "i" => {
                    let mut inner = String::new();
                    render_icml_inline_children(node, &mut inner);
                    out.push_str(&format!(
                        "<CharacterStyleRange AppliedCharacterStyle=\"CharacterStyle/Italic\"><Content>{}</Content></CharacterStyleRange>",
                        inner.trim()
                    ));
                }
                "code" | "tt" | "kbd" | "samp" => {
                    out.push_str(&format!(
                        "<CharacterStyleRange AppliedCharacterStyle=\"CharacterStyle/Code\"><Content>{}</Content></CharacterStyleRange>",
                        escape_xml(&node_text(node))
                    ));
                }
                _ => render_icml_inline_children(node, out),
            }
        }
        _ => {}
    }
}

// ---- Texinfo --------------------------------------------------------------

fn write_texinfo(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut body = String::new();
    render_texinfo_blocks(&dom.document, &mut body);
    format!(
        "\\input texinfo\n@setfilename converted.info\n@settitle Converted document\n\n{body}\n@bye\n"
    )
}

fn render_texinfo_blocks(node: &Handle, out: &mut String) {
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
            if !inline_buffer.trim().is_empty() {
                out.push_str(inline_buffer.trim());
                out.push_str("\n\n");
            }
            inline_buffer.clear();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = local[1..].parse::<u8>().unwrap_or(1);
                    let command = match level {
                        1 => "chapter",
                        2 => "section",
                        3 => "subsection",
                        4 => "subsubsection",
                        _ => "subheading",
                    };
                    let mut content = String::new();
                    render_texinfo_inline_children(child, &mut content);
                    if !content.trim().is_empty() {
                        out.push_str(&format!("@{command} {{{}}}\n\n", content.trim()));
                    }
                }
                "p" => {
                    let mut content = String::new();
                    render_texinfo_inline_children(child, &mut content);
                    if !content.trim().is_empty() {
                        out.push_str(content.trim());
                        out.push_str("\n\n");
                    }
                }
                "ul" | "ol" => {
                    out.push_str("@itemize @bullet\n");
                    for item in child.children.borrow().iter() {
                        if let NodeData::Element { name, .. } = &item.data {
                            if name.local.to_string().eq_ignore_ascii_case("li") {
                                let mut content = String::new();
                                render_texinfo_inline_children(item, &mut content);
                                out.push_str(&format!("@item {}\n", content.trim()));
                            }
                        }
                    }
                    out.push_str("@end itemize\n\n");
                }
                "pre" => {
                    out.push_str("@example\n");
                    out.push_str(&node_text(child));
                    out.push_str("\n@end example\n\n");
                }
                "blockquote" => {
                    out.push_str("@quotation\n");
                    render_texinfo_blocks(child, out);
                    out.push_str("@end quotation\n\n");
                }
                "hr" => out.push_str("\n\n"),
                _ => render_texinfo_blocks(child, out),
            }
        } else {
            render_texinfo_inline(child, &mut inline_buffer);
        }
    }
    if !inline_buffer.trim().is_empty() {
        out.push_str(inline_buffer.trim());
        out.push_str("\n\n");
    }
}

fn render_texinfo_inline_children(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_texinfo_inline(child, out);
    }
}

fn texinfo_escape(text: &str) -> String {
    let mut out = String::new();
    for character in text.chars() {
        match character {
            '@' => out.push_str("@@"),
            '{' => out.push_str("@{"),
            '}' => out.push_str("@}"),
            character => out.push(character),
        }
    }
    out
}

fn render_texinfo_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&texinfo_escape(&collapse(&contents.borrow()))),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push('\n'),
                "strong" | "b" => {
                    let mut inner = String::new();
                    render_texinfo_inline_children(node, &mut inner);
                    out.push_str(&format!("@strong{{{}}}", inner.trim()));
                }
                "em" | "i" => {
                    let mut inner = String::new();
                    render_texinfo_inline_children(node, &mut inner);
                    out.push_str(&format!("@emph{{{}}}", inner.trim()));
                }
                "code" | "tt" | "kbd" | "samp" => {
                    out.push_str(&format!("@code{{{}}}", texinfo_escape(&node_text(node))));
                }
                "a" => {
                    let href = attribute(node, "href").unwrap_or_default();
                    let mut inner = String::new();
                    render_texinfo_inline_children(node, &mut inner);
                    out.push_str(&format!("@uref{{{}, {}}}", href, inner.trim()));
                }
                _ => render_texinfo_inline_children(node, out),
            }
        }
        _ => {}
    }
}

// ---- reStructuredText -----------------------------------------------------

fn write_rst(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut out = String::new();
    render_rst_blocks(&dom.document, &mut out);
    out.trim_end().to_owned() + "\n"
}

fn rst_heading(level: u8, text: &str) -> String {
    let character = match level {
        1 => '=',
        2 => '-',
        3 => '~',
        4 => '^',
        5 => '"',
        _ => '\'',
    };
    let underline: String = std::iter::repeat_n(character, text.chars().count().max(3)).collect();
    format!("{text}\n{underline}\n\n")
}

fn render_rst_blocks(node: &Handle, out: &mut String) {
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
            if !inline_buffer.trim().is_empty() {
                out.push_str(inline_buffer.trim());
                out.push_str("\n\n");
            }
            inline_buffer.clear();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = local[1..].parse::<u8>().unwrap_or(1);
                    let mut content = String::new();
                    render_rst_inline_children(child, &mut content);
                    if !content.trim().is_empty() {
                        out.push_str(&rst_heading(level, content.trim()));
                    }
                }
                "p" => {
                    let mut content = String::new();
                    render_rst_inline_children(child, &mut content);
                    if !content.trim().is_empty() {
                        out.push_str(content.trim());
                        out.push_str("\n\n");
                    }
                }
                "ul" | "ol" => {
                    let ordered_list = local == "ol";
                    let mut index = 0;
                    for item in child.children.borrow().iter() {
                        if let NodeData::Element { name, .. } = &item.data {
                            if name.local.to_string().eq_ignore_ascii_case("li") {
                                index += 1;
                                let mut content = String::new();
                                render_rst_inline_children(item, &mut content);
                                let marker = if ordered_list {
                                    format!("{index}. ")
                                } else {
                                    "* ".to_owned()
                                };
                                out.push_str(&format!("{marker}{}\n", content.trim()));
                            }
                        }
                    }
                    out.push('\n');
                }
                "pre" => {
                    out.push_str(".. code-block::\n\n");
                    for line in node_text(child).lines() {
                        out.push_str("   ");
                        out.push_str(line);
                        out.push('\n');
                    }
                    out.push('\n');
                }
                "blockquote" => {
                    let mut inner = String::new();
                    render_rst_blocks(child, &mut inner);
                    for line in inner.trim().lines() {
                        out.push_str("   ");
                        out.push_str(line);
                        out.push('\n');
                    }
                    out.push('\n');
                }
                "table" => {
                    let mut rows = Vec::new();
                    let mut header = false;
                    collect_table_rows(child, MarkupKind::Djot, &mut rows, &mut header);
                    if !rows.is_empty() {
                        let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                        let widths: Vec<usize> = (0..columns)
                            .map(|column| {
                                rows.iter()
                                    .filter_map(|row| row.get(column))
                                    .map(|cell| cell.chars().count())
                                    .max()
                                    .unwrap_or(1)
                                    .max(1)
                            })
                            .collect();
                        let border: String = widths
                            .iter()
                            .map(|width| "=".repeat(width + 2))
                            .collect::<Vec<_>>()
                            .join(" ");
                        out.push_str(&border);
                        out.push('\n');
                        for (row_index, row) in rows.iter().enumerate() {
                            let cells: Vec<String> = widths
                                .iter()
                                .enumerate()
                                .map(|(column, width)| {
                                    let cell = row.get(column).map(String::as_str).unwrap_or("");
                                    let width = *width;
                                    format!("{cell:<width$}")
                                })
                                .collect();
                            out.push_str(&cells.join("  "));
                            out.push('\n');
                            if row_index == 0 && header {
                                out.push_str(&border);
                                out.push('\n');
                            }
                        }
                        out.push_str(&border);
                        out.push_str("\n\n");
                    }
                }
                "hr" => out.push_str("----\n\n"),
                _ => render_rst_blocks(child, out),
            }
        } else {
            render_rst_inline(child, &mut inline_buffer);
        }
    }
    if !inline_buffer.trim().is_empty() {
        out.push_str(inline_buffer.trim());
        out.push_str("\n\n");
    }
}

fn render_rst_inline_children(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_rst_inline(child, out);
    }
}

fn render_rst_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&collapse(&contents.borrow())),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push('\n'),
                "strong" | "b" => {
                    let mut inner = String::new();
                    render_rst_inline_children(node, &mut inner);
                    out.push_str(&format!("**{}**", inner.trim()));
                }
                "em" | "i" => {
                    let mut inner = String::new();
                    render_rst_inline_children(node, &mut inner);
                    out.push_str(&format!("*{}*", inner.trim()));
                }
                "code" | "tt" | "kbd" | "samp" => {
                    out.push_str(&format!("``{}``", node_text(node)));
                }
                "a" => {
                    let href = attribute(node, "href").unwrap_or_default();
                    let mut inner = String::new();
                    render_rst_inline_children(node, &mut inner);
                    let label = inner.trim();
                    if label.is_empty() || label == href {
                        out.push_str(&format!("`{href} <{href}>`_"));
                    } else {
                        out.push_str(&format!("`{label} <{href}>`_"));
                    }
                }
                _ => render_rst_inline_children(node, out),
            }
        }
        _ => {}
    }
}

// ---- dispatcher -----------------------------------------------------------

pub(crate) fn write(
    input_name: &str,
    html: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let bytes = match target {
        OutputFormat::Man => roff::write_man(html).into_bytes(),
        OutputFormat::Ms => roff::write_ms(html).into_bytes(),
        OutputFormat::Odt => return odt::write_odt(input_name, html),
        OutputFormat::Fodt => return odt::write_fodt(input_name, html),
        OutputFormat::Fb2 => write_fb2(html).into_bytes(),
        OutputFormat::Opml => write_opml(html).into_bytes(),
        OutputFormat::Ipynb => return write_ipynb(input_name, html),
        OutputFormat::Bibtex => write_bibtex(html).into_bytes(),
        OutputFormat::Icml => write_icml(html).into_bytes(),
        OutputFormat::Texi => write_texinfo(html).into_bytes(),
        OutputFormat::Rst => write_rst(html).into_bytes(),
        OutputFormat::Mathml => html.as_bytes().to_vec(),
        OutputFormat::Djot => render_markup(html, MarkupKind::Djot).into_bytes(),
        OutputFormat::Org => render_markup(html, MarkupKind::Org).into_bytes(),
        OutputFormat::AsciiDoc => render_markup(html, MarkupKind::AsciiDoc).into_bytes(),
        OutputFormat::Wiki => render_markup(html, MarkupKind::Wiki).into_bytes(),
        OutputFormat::DokuWiki => render_markup(html, MarkupKind::DokuWiki).into_bytes(),
        OutputFormat::Haddock => render_markup(html, MarkupKind::Haddock).into_bytes(),
        OutputFormat::Jira => render_markup(html, MarkupKind::Jira).into_bytes(),
        OutputFormat::Markua => render_markup(html, MarkupKind::Markua).into_bytes(),
        OutputFormat::Muse => render_markup(html, MarkupKind::Muse).into_bytes(),
        OutputFormat::T2t => render_markup(html, MarkupKind::T2t).into_bytes(),
        OutputFormat::Textile => render_markup(html, MarkupKind::Textile).into_bytes(),
        OutputFormat::Typst => render_markup(html, MarkupKind::Typst).into_bytes(),
        OutputFormat::Xwiki => render_markup(html, MarkupKind::Xwiki).into_bytes(),
        OutputFormat::Zimwiki => render_markup(html, MarkupKind::Zimwiki).into_bytes(),
        OutputFormat::Ansi => render_markup(html, MarkupKind::Ansi).into_bytes(),
        _ => return Err(unsupported("markup", target)),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

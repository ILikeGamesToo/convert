// SPDX-License-Identifier: GPL-2.0-or-later

//! roff man/mdoc readers and man/ms writers.

use super::{escape_html, html_document};
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

fn special_char(name: &str) -> String {
    let value = match name {
        "em" => "—",
        "en" => "–",
        "hy" => "-",
        "bu" => "•",
        "co" => "©",
        "rg" => "®",
        "tm" => "™",
        "lq" => "“",
        "rq" => "”",
        "oq" => "‘",
        "cq" => "’",
        "dq" => "\"",
        "aq" => "'",
        "ga" => "`",
        "ha" => "^",
        "ti" => "~",
        "rs" => "\\",
        "sl" => "/",
        "mi" => "−",
        "mu" => "×",
        "di" => "÷",
        "+-" => "±",
        "<=" => "≤",
        ">=" => "≥",
        "!=" => "≠",
        "->" => "→",
        "<-" => "←",
        "de" => "°",
        "sc" => "§",
        "ps" => "¶",
        "ct" => "¢",
        "Po" => "£",
        "Ye" => "¥",
        "eu" => "€",
        "14" => "¼",
        "12" => "½",
        "34" => "¾",
        "18" => "⅛",
        "38" => "⅜",
        "58" => "⅝",
        "78" => "⅞",
        "pl" => "+",
        "eq" => "=",
        "**" => "*",
        "sr" => "√",
        "if" => "∞",
        "ap" => "∼",
        "~~" => "≈",
        "==" => "≡",
        "le" => "≤",
        "ge" => "≥",
        "<<" => "≪",
        ">>" => "≫",
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" => "θ",
        "iota" => "ι",
        "kappa" => "κ",
        "lambda" => "λ",
        "nu" => "ν",
        "xi" => "ξ",
        "omicron" => "ο",
        "pi" => "π",
        "rho" => "ρ",
        "sigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Alpha" => "Α",
        "Beta" => "Β",
        "Gamma" => "Γ",
        "Delta" => "Δ",
        "Epsilon" => "Ε",
        "Zeta" => "Ζ",
        "Eta" => "Η",
        "Theta" => "Θ",
        "Iota" => "Ι",
        "Kappa" => "Κ",
        "Lambda" => "Λ",
        "Mu" => "Μ",
        "Nu" => "Ν",
        "Xi" => "Ξ",
        "Omicron" => "Ο",
        "Pi" => "Π",
        "Rho" => "Ρ",
        "Sigma" => "Σ",
        "Tau" => "Τ",
        "Upsilon" => "Υ",
        "Phi" => "Φ",
        "Chi" => "Χ",
        "Psi" => "Ψ",
        "Omega" => "Ω",
        other => other,
    };
    value.to_owned()
}

fn push_html_char(out: &mut String, character: char) {
    match character {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        character => out.push(character),
    }
}

fn open_font(out: &mut String, font: char) {
    match font {
        'B' => out.push_str("<strong>"),
        'I' => out.push_str("<em>"),
        'C' => out.push_str("<code>"),
        _ => {}
    }
}

fn close_font(out: &mut String, font: char) {
    match font {
        'B' => out.push_str("</strong>"),
        'I' => out.push_str("</em>"),
        'C' => out.push_str("</code>"),
        _ => {}
    }
}

fn roff_inline(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut font = 'R';
    let mut at = 0;
    while at < chars.len() {
        let character = chars[at];
        if character != '\\' {
            push_html_char(&mut out, character);
            at += 1;
            continue;
        }
        at += 1;
        let Some(&next) = chars.get(at) else {
            break;
        };
        match next {
            '\\' => {
                out.push('\\');
                at += 1;
            }
            '-' => {
                out.push('-');
                at += 1;
            }
            '_' => {
                out.push('_');
                at += 1;
            }
            '&' => at += 1,
            ' ' => {
                out.push(' ');
                at += 1;
            }
            '~' => {
                out.push_str("&nbsp;");
                at += 1;
            }
            'e' => {
                out.push('\\');
                at += 1;
            }
            '0' => {
                out.push(' ');
                at += 1;
            }
            '|' => {
                out.push(' ');
                at += 1;
            }
            '^' | '%' | ':' | 'a' | 'p' | 'c' | 'z' | 'k' | 'b' | 'o' | 'd' | 'u' | 'v' | 'h'
            | 'l' | 'L' | 'D' | 'X' | 'Y' | 'Z' | 'g' | 'm' | 'M' | 'V' | 'A' | 'B' | 'R' | 'S'
            | 'T' | 'w' | 'x' | 'j' | 'r' | '!' | '?' | ',' | '/' | ')' | '}' | ']' => {
                at += 1;
            }
            't' => {
                out.push('\t');
                at += 1;
            }
            'q' => {
                out.push('"');
                at += 1;
            }
            '"' | '#' => break,
            '\n' => at += 1,
            'f' => {
                at += 1;
                let new_font = if chars.get(at) == Some(&'(') {
                    at += 1;
                    let name: String = chars.get(at..at + 2).unwrap_or(&[]).iter().collect();
                    at += 2;
                    match name.as_str() {
                        "CW" | "CR" | "CB" => 'C',
                        "BI" => 'B',
                        "CI" => 'I',
                        _ => 'R',
                    }
                } else if chars.get(at) == Some(&'[') {
                    at += 1;
                    let mut name = String::new();
                    while at < chars.len() && chars[at] != ']' {
                        name.push(chars[at]);
                        at += 1;
                    }
                    if at < chars.len() {
                        at += 1;
                    }
                    match name.as_str() {
                        "B" | "3" => 'B',
                        "I" | "2" => 'I',
                        "CW" | "CR" | "CB" => 'C',
                        _ => 'R',
                    }
                } else {
                    let name = chars.get(at).copied().unwrap_or('R');
                    at += 1;
                    match name {
                        'B' | '3' => 'B',
                        'I' | '2' => 'I',
                        'C' => 'C',
                        'P' => font,
                        _ => 'R',
                    }
                };
                if new_font != font {
                    close_font(&mut out, font);
                    font = new_font;
                    open_font(&mut out, font);
                }
            }
            '(' => {
                at += 1;
                let name: String = chars.get(at..at + 2).unwrap_or(&[]).iter().collect();
                at += 2;
                out.push_str(&escape_html(&special_char(&name)));
            }
            '[' => {
                at += 1;
                let mut name = String::new();
                while at < chars.len() && chars[at] != ']' {
                    name.push(chars[at]);
                    at += 1;
                }
                if at < chars.len() {
                    at += 1;
                }
                out.push_str(&escape_html(&special_char(&name)));
            }
            '*' => {
                at += 1;
                if chars.get(at) == Some(&'(') {
                    at += 3;
                } else if chars.get(at) == Some(&'[') {
                    at += 1;
                    while at < chars.len() && chars[at] != ']' {
                        at += 1;
                    }
                    if at < chars.len() {
                        at += 1;
                    }
                } else {
                    at += 1;
                }
            }
            'n' => {
                at += 1;
                if chars.get(at) == Some(&'(') {
                    at += 3;
                } else if chars.get(at) == Some(&'[') {
                    at += 1;
                    while at < chars.len() && chars[at] != ']' {
                        at += 1;
                    }
                    if at < chars.len() {
                        at += 1;
                    }
                } else {
                    at += 1;
                }
            }
            's' => {
                at += 1;
                if matches!(chars.get(at), Some('+' | '-')) {
                    at += 1;
                }
                if chars.get(at) == Some(&'(') {
                    at += 3;
                } else {
                    while at < chars.len() && chars[at].is_ascii_digit() {
                        at += 1;
                    }
                }
            }
            'N' => {
                at += 1;
                if chars.get(at) == Some(&'\'') {
                    at += 1;
                    let mut digits = String::new();
                    while at < chars.len() && chars[at] != '\'' {
                        digits.push(chars[at]);
                        at += 1;
                    }
                    if at < chars.len() {
                        at += 1;
                    }
                    if let Ok(value) = digits.parse::<u32>() {
                        if let Some(character) = char::from_u32(value) {
                            push_html_char(&mut out, character);
                        }
                    }
                }
            }
            'C' => {
                at += 1;
                if chars.get(at) == Some(&'\'') {
                    at += 1;
                    let mut name = String::new();
                    while at < chars.len() && chars[at] != '\'' {
                        name.push(chars[at]);
                        at += 1;
                    }
                    if at < chars.len() {
                        at += 1;
                    }
                    out.push_str(&escape_html(&special_char(&name)));
                }
            }
            other => {
                push_html_char(&mut out, other);
                at += 1;
            }
        }
    }
    close_font(&mut out, font);
    out
}

fn split_args(rest: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = rest.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '"' => quoted = !quoted,
            '\\' => {
                if let Some(next) = chars.next() {
                    if next == '"' {
                        current.push('"');
                    } else {
                        current.push('\\');
                        current.push(next);
                    }
                }
            }
            character if character.is_whitespace() && !quoted => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            character => current.push(character),
        }
    }
    if !current.is_empty() {
        args.push(current);
    }
    args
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

fn request(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix('.')
        .or_else(|| trimmed.strip_prefix('\''))?;
    let end = rest
        .find(|character: char| character.is_whitespace())
        .unwrap_or(rest.len());
    let name = &rest[..end];
    let args = rest[end..].trim();
    Some((name, args))
}

struct ManState {
    body: String,
    paragraph: String,
    pre: String,
    pre_mode: bool,
    pending_tp: bool,
    dd_open: bool,
    quote_depth: usize,
    link_url: Option<String>,
    skip_table: bool,
}

impl ManState {
    fn new() -> Self {
        Self {
            body: String::new(),
            paragraph: String::new(),
            pre: String::new(),
            pre_mode: false,
            pending_tp: false,
            dd_open: false,
            quote_depth: 0,
            link_url: None,
            skip_table: false,
        }
    }

    fn flush_paragraph(&mut self) {
        let content = self.paragraph.trim();
        if !content.is_empty() {
            self.body.push_str(&format!("<p>{content}</p>"));
        }
        self.paragraph.clear();
    }

    fn flush_pre(&mut self) {
        if !self.pre.is_empty() {
            self.body
                .push_str(&format!("<pre>{}</pre>", escape_html(&self.pre)));
            self.pre.clear();
        }
    }

    fn close_dd(&mut self) {
        if self.dd_open {
            self.body.push_str("</dd></dl>");
            self.dd_open = false;
        }
    }

    fn flush(&mut self) {
        self.flush_paragraph();
        self.flush_pre();
        self.close_dd();
    }

    fn append(&mut self, text: &str) {
        if self.pre_mode {
            self.pre.push_str(text);
        } else {
            if !self.paragraph.is_empty() && !self.paragraph.ends_with(' ') {
                self.paragraph.push(' ');
            }
            self.paragraph.push_str(text);
        }
    }

    fn finish(mut self) -> String {
        self.flush();
        while self.quote_depth > 0 {
            self.body.push_str("</blockquote>");
            self.quote_depth -= 1;
        }
        html_document(&self.body)
    }
}

pub(crate) fn read_man(input: &str) -> String {
    let mut state = ManState::new();
    for line in input.lines() {
        if state.skip_table {
            if let Some((name, _)) = request(line) {
                if name == "TE" {
                    state.skip_table = false;
                }
            }
            continue;
        }
        if let Some((name, args)) = request(line) {
            match name {
                "TH" => state.flush(),
                "SH" => {
                    state.flush();
                    state.body.push_str(&format!(
                        "<h1>{}</h1>",
                        roff_inline(&split_args(args).join(" "))
                    ));
                }
                "SS" => {
                    state.flush();
                    state.body.push_str(&format!(
                        "<h2>{}</h2>",
                        roff_inline(&split_args(args).join(" "))
                    ));
                }
                "PP" | "P" | "LP" | "sp" => state.flush(),
                "TP" => {
                    state.flush();
                    state.pending_tp = true;
                }
                "IP" => {
                    state.flush();
                    let parts = split_args(args);
                    if let Some(tag) = parts.first() {
                        state
                            .paragraph
                            .push_str(&format!("<strong>{}</strong> ", roff_inline(tag)));
                    }
                }
                "RS" => {
                    state.flush();
                    state.body.push_str("<blockquote>");
                    state.quote_depth += 1;
                }
                "RE" => {
                    state.flush();
                    if state.quote_depth > 0 {
                        state.body.push_str("</blockquote>");
                        state.quote_depth -= 1;
                    }
                }
                "br" => {
                    if state.pre_mode {
                        state.pre.push('\n');
                    } else {
                        state.paragraph.push_str("<br>");
                    }
                }
                "nf" | "EX" => {
                    state.flush_paragraph();
                    state.pre_mode = true;
                }
                "fi" | "EE" => {
                    state.flush_pre();
                    state.pre_mode = false;
                }
                "B" | "I" | "BR" | "BI" | "IR" | "RB" | "RI" | "SB" | "SM" => {
                    let parts = split_args(args);
                    let mut rendered = String::new();
                    for (index, part) in parts.iter().enumerate() {
                        let font = match name {
                            "B" | "SB" => 'B',
                            "I" => 'I',
                            "BR" | "RB" if index % 2 == 0 => 'B',
                            "BI" | "IB" if index % 2 == 0 => 'B',
                            "BI" | "IB" => 'I',
                            "IR" | "RI" if index % 2 == 0 => 'I',
                            _ => 'R',
                        };
                        let text = roff_inline(part);
                        let wrapped = match font {
                            'B' => format!("<strong>{text}</strong>"),
                            'I' => format!("<em>{text}</em>"),
                            _ => text,
                        };
                        if !rendered.is_empty() {
                            rendered.push(' ');
                        }
                        rendered.push_str(&wrapped);
                    }
                    if state.pending_tp {
                        state.pending_tp = false;
                        state.dd_open = true;
                        state.body.push_str(&format!("<dl><dt>{rendered}</dt><dd>"));
                    } else {
                        state.append(&rendered);
                    }
                }
                "UR" => state.link_url = Some(args.trim().to_owned()),
                "UE" => {
                    if let Some(url) = state.link_url.take() {
                        let label = if args.trim().is_empty() {
                            url.clone()
                        } else {
                            args.trim().to_owned()
                        };
                        state.append(&format!(
                            "<a href=\"{}\">{}</a>",
                            escape_attr(&url),
                            roff_inline(&label)
                        ));
                    }
                }
                "MT" => state.link_url = Some(format!("mailto:{}", args.trim())),
                "ME" => {
                    if let Some(url) = state.link_url.take() {
                        let label = if args.trim().is_empty() {
                            url.trim_start_matches("mailto:").to_owned()
                        } else {
                            args.trim().to_owned()
                        };
                        state.append(&format!(
                            "<a href=\"{}\">{}</a>",
                            escape_attr(&url),
                            roff_inline(&label)
                        ));
                    }
                }
                "TS" => {
                    state.flush();
                    state.skip_table = true;
                }
                _ => {}
            }
            continue;
        }
        if line.trim().is_empty() {
            state.flush_paragraph();
            state.close_dd();
            continue;
        }
        if state.pending_tp {
            state.pending_tp = false;
            state.dd_open = true;
            state
                .body
                .push_str(&format!("<dl><dt>{}</dt><dd>", roff_inline(line.trim())));
            continue;
        }
        if state.pre_mode {
            state.pre.push_str(line);
            state.pre.push('\n');
        } else {
            state.append(&roff_inline(line.trim()));
        }
    }
    state.finish()
}

struct MdocState {
    body: String,
    paragraph: String,
    pre: String,
    pre_mode: bool,
    lists: Vec<&'static str>,
    item_open: bool,
    no_space: bool,
    quote_depth: usize,
}

impl MdocState {
    fn new() -> Self {
        Self {
            body: String::new(),
            paragraph: String::new(),
            pre: String::new(),
            pre_mode: false,
            lists: Vec::new(),
            item_open: false,
            no_space: false,
            quote_depth: 0,
        }
    }

    fn flush_paragraph(&mut self) {
        let content = self.paragraph.trim();
        if !content.is_empty() {
            self.body.push_str(&format!("<p>{content}</p>"));
        }
        self.paragraph.clear();
        self.no_space = false;
    }

    fn flush_pre(&mut self) {
        if !self.pre.is_empty() {
            self.body
                .push_str(&format!("<pre>{}</pre>", escape_html(&self.pre)));
            self.pre.clear();
        }
    }

    fn close_item(&mut self) {
        if self.item_open {
            if let Some(tag) = self.lists.last() {
                if *tag == "dl" {
                    self.body.push_str("</dd>");
                } else {
                    self.body.push_str("</li>");
                }
            }
            self.item_open = false;
        }
    }

    fn flush(&mut self) {
        self.flush_paragraph();
        self.flush_pre();
    }

    fn append(&mut self, text: &str) {
        if self.pre_mode {
            self.pre.push_str(text);
            return;
        }
        if !self.paragraph.is_empty() && !self.no_space {
            self.paragraph.push(' ');
        }
        self.paragraph.push_str(text);
        self.no_space = false;
    }

    fn finish(mut self) -> String {
        self.flush();
        self.close_item();
        while let Some(tag) = self.lists.pop() {
            self.body.push_str(&format!("</{tag}>"));
        }
        while self.quote_depth > 0 {
            self.body.push_str("</blockquote>");
            self.quote_depth -= 1;
        }
        html_document(&self.body)
    }
}

fn mdoc_macro(name: &str, args: &[String]) -> String {
    let joined = args.join(" ");
    let escaped = escape_html(&joined);
    match name {
        "Fl" => {
            if args.is_empty() {
                "<strong>-</strong>".to_owned()
            } else {
                format!("<strong>-{}</strong>", escape_html(&args.join(" ")))
            }
        }
        "Ar" | "Pa" | "Em" | "Fa" | "Ft" | "Va" | "Vt" | "Ad" => {
            format!("<em>{escaped}</em>")
        }
        "Sy" | "Cm" | "Ic" => format!("<strong>{escaped}</strong>"),
        "Li" | "Dv" | "Er" | "Ev" | "Cd" => format!("<code>{escaped}</code>"),
        "Ql" => format!("‘<code>{escaped}</code>’"),
        "Dq" | "Qq" => format!("“{escaped}”"),
        "Sq" => format!("‘{escaped}’"),
        "Pq" => format!("({escaped})"),
        "Bq" => format!("[{escaped}]"),
        "Aq" => format!("&lt;{escaped}&gt;"),
        "Brq" => format!("{{{escaped}}}"),
        "Op" => format!("[{escaped}]"),
        "Xr" => {
            if args.len() >= 2 {
                format!(
                    "<a href=\"#{}\">{}({})</a>",
                    escape_attr(&args[0]),
                    escape_html(&args[0]),
                    escape_html(&args[1])
                )
            } else {
                escaped
            }
        }
        "Lk" => {
            if args.len() >= 2 {
                format!(
                    "<a href=\"{}\">{}</a>",
                    escape_attr(&args[0]),
                    escape_html(&args[1..].join(" "))
                )
            } else if let Some(url) = args.first() {
                format!("<a href=\"{}\">{}</a>", escape_attr(url), escape_html(url))
            } else {
                String::new()
            }
        }
        "Mt" => {
            if let Some(address) = args.first() {
                format!(
                    "<a href=\"mailto:{}\">{}</a>",
                    escape_attr(address),
                    escape_html(address)
                )
            } else {
                String::new()
            }
        }
        "Ux" => "UNIX".to_owned(),
        "Bx" => "BSD".to_owned(),
        "Fx" => "FreeBSD".to_owned(),
        "Nx" => "NetBSD".to_owned(),
        "Ox" => "OpenBSD".to_owned(),
        "Dx" => "DragonFly".to_owned(),
        "At" => "AT&amp;T UNIX".to_owned(),
        "In" => format!("#include &lt;{}&gt;", escape_html(&joined)),
        "Fn" => {
            if args.is_empty() {
                String::new()
            } else {
                format!(
                    "{}({})",
                    escape_html(&args[0]),
                    escape_html(&args[1..].join(", "))
                )
            }
        }
        "Nd" => format!("— {escaped}"),
        "Or" => "|".to_owned(),
        "Ap" => "'".to_owned(),
        "Ns" => String::new(),
        "No" | "Pf" | "Tn" | "Ms" | "St" | "Sx" | "Hf" | "Fr" | "Lb" | "An" | "Nm" | "Fo"
        | "Fc" | "Ex" | "Rv" | "Bk" | "Ek" | "Xo" | "Xc" | "Sm" | "Oo" | "Oc" => escaped,
        _ => escaped,
    }
}

pub(crate) fn read_mdoc(input: &str) -> String {
    let mut state = MdocState::new();
    for line in input.lines() {
        if let Some((name, rest)) = request(line) {
            let args = split_args(rest);
            match name {
                "Dd" | "Dt" | "Os" => {}
                "Sh" => {
                    state.flush();
                    state.close_item();
                    state
                        .body
                        .push_str(&format!("<h1>{}</h1>", roff_inline(&args.join(" "))));
                }
                "Ss" => {
                    state.flush();
                    state.close_item();
                    state
                        .body
                        .push_str(&format!("<h2>{}</h2>", roff_inline(&args.join(" "))));
                }
                "Pp" | "Lp" => state.flush(),
                "Bl" => {
                    state.flush();
                    state.close_item();
                    let tag = if args.iter().any(|arg| arg == "-enum") {
                        "ol"
                    } else if args.iter().any(|arg| {
                        matches!(
                            arg.as_str(),
                            "-tag" | "-ohang" | "-inset" | "-column" | "-diag"
                        )
                    }) {
                        "dl"
                    } else {
                        "ul"
                    };
                    state.body.push_str(&format!("<{tag}>"));
                    state.lists.push(tag);
                }
                "El" => {
                    state.flush();
                    state.close_item();
                    if let Some(tag) = state.lists.pop() {
                        state.body.push_str(&format!("</{tag}>"));
                    }
                }
                "It" => {
                    state.flush();
                    state.close_item();
                    if let Some(tag) = state.lists.last().copied() {
                        if tag == "dl" {
                            state.body.push_str(&format!(
                                "<dt>{}</dt><dd>",
                                roff_inline(&args.join(" "))
                            ));
                        } else {
                            state.body.push_str("<li>");
                            if !args.is_empty() {
                                state.paragraph.push_str(&roff_inline(&args.join(" ")));
                            }
                        }
                        state.item_open = true;
                    }
                }
                "Bd" => {
                    state.flush();
                    if args
                        .iter()
                        .any(|arg| matches!(arg.as_str(), "-literal" | "-unfilled"))
                    {
                        state.pre_mode = true;
                    } else {
                        state.body.push_str("<blockquote>");
                        state.quote_depth += 1;
                    }
                }
                "Ed" => {
                    state.flush();
                    if state.pre_mode {
                        state.flush_pre();
                        state.pre_mode = false;
                    } else if state.quote_depth > 0 {
                        state.body.push_str("</blockquote>");
                        state.quote_depth -= 1;
                    }
                }
                "D1" | "Dl" => {
                    state.flush();
                    state
                        .body
                        .push_str(&format!("<p>{}</p>", roff_inline(&args.join(" "))));
                }
                "Ns" => state.no_space = true,
                "Sm" => {
                    state.no_space = args.first().map(String::as_str) == Some("off");
                }
                "Oo" => state.append("["),
                "Oc" => state.append("]"),
                "Ap" => state.append("'"),
                _ => {
                    let rendered = mdoc_macro(name, &args);
                    if !rendered.is_empty() {
                        state.append(&rendered);
                    }
                }
            }
            continue;
        }
        if line.trim().is_empty() {
            state.flush();
            continue;
        }
        if state.pre_mode {
            state.pre.push_str(line);
            state.pre.push('\n');
        } else {
            state.append(&roff_inline(line.trim()));
        }
    }
    state.finish()
}

// ---- man and ms writers ---------------------------------------------------

fn escape_roff(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\e"),
            '-' => out.push_str("\\-"),
            '&' => out.push_str("\\&"),
            character if character.is_ascii() => out.push(character),
            character => {
                let mut units = [0u16; 2];
                for unit in character.encode_utf16(&mut units).iter() {
                    out.push_str(&format!("\\[u{:04X}]", unit));
                }
            }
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

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn render_roff_inline(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&escape_roff(&collapse(&contents.borrow()))),
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "script" | "style" | "head" => {}
                "br" => out.push_str("\n.br\n"),
                "b" | "strong" => {
                    let mut inner = String::new();
                    render_roff_inline_children(node, &mut inner);
                    out.push_str(&format!("\\fB{}\\fR", inner.trim()));
                }
                "i" | "em" => {
                    let mut inner = String::new();
                    render_roff_inline_children(node, &mut inner);
                    out.push_str(&format!("\\fI{}\\fR", inner.trim()));
                }
                "u" => {
                    let mut inner = String::new();
                    render_roff_inline_children(node, &mut inner);
                    out.push_str(&format!("\\fI{}\\fR", inner.trim()));
                }
                "s" | "del" | "strike" => {
                    render_roff_inline_children(node, out);
                }
                "code" | "tt" | "kbd" | "samp" => {
                    out.push_str(&format!("\\f(CW{}\\fR", escape_roff(&node_text(node))));
                }
                "a" => {
                    let href = attribute(node, "href").unwrap_or_default();
                    let mut inner = String::new();
                    render_roff_inline_children(node, &mut inner);
                    let label = inner.trim();
                    if label.is_empty() || label == href {
                        out.push_str(&format!("\\fI{}\\fR", escape_roff(&href)));
                    } else {
                        out.push_str(&format!("{}\\fI{}\\fR", label, escape_roff(&href)));
                    }
                }
                "img" => {
                    let alt = attribute(node, "alt").unwrap_or_default();
                    out.push_str(&escape_roff(&alt));
                }
                _ => render_roff_inline_children(node, out),
            }
        }
        _ => {}
    }
}

fn render_roff_inline_children(node: &Handle, out: &mut String) {
    for child in node.children.borrow().iter() {
        render_roff_inline(child, out);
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
            row.push(escape_roff(&collapse(&node_text(node))));
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_cells(child, row);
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

struct RoffWriter {
    ms: bool,
    out: String,
    title: String,
}

impl RoffWriter {
    fn flush_inline(&mut self, buffer: &mut String) {
        let content = buffer.trim();
        if !content.is_empty() {
            self.out.push_str(".PP\n");
            self.out.push_str(content);
            self.out.push('\n');
        }
        buffer.clear();
    }

    fn render_blocks(&mut self, node: &Handle) {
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
                self.flush_inline(&mut inline_buffer);
                self.render_block(child, &local);
            } else {
                render_roff_inline(child, &mut inline_buffer);
            }
        }
        self.flush_inline(&mut inline_buffer);
    }

    fn render_block(&mut self, node: &Handle, local: &str) {
        match local {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = local[1..].parse::<u8>().unwrap_or(1);
                let mut content = String::new();
                render_roff_inline_children(node, &mut content);
                let content = content.trim();
                if content.is_empty() {
                    return;
                }
                if self.ms {
                    self.out.push_str(&format!(".NH {level}\n{content}\n"));
                } else if level <= 1 {
                    self.out
                        .push_str(&format!(".SH \"{}\"\n", content.replace('"', "\\\"")));
                } else {
                    self.out
                        .push_str(&format!(".SS \"{}\"\n", content.replace('"', "\\\"")));
                }
            }
            "p" => {
                let mut content = String::new();
                render_roff_inline_children(node, &mut content);
                let content = content.trim();
                if !content.is_empty() {
                    self.out.push_str(".PP\n");
                    self.out.push_str(content);
                    self.out.push('\n');
                }
            }
            "blockquote" => {
                let mut inner = RoffWriter {
                    ms: self.ms,
                    out: String::new(),
                    title: self.title.clone(),
                };
                inner.render_blocks(node);
                self.out.push_str(".RS\n");
                self.out.push_str(&inner.out);
                self.out.push_str(".RE\n");
            }
            "ul" | "ol" => {
                let ordered = local == "ol";
                let mut index = 0;
                for child in node.children.borrow().iter() {
                    if let NodeData::Element { name, .. } = &child.data {
                        if name.local.to_string().eq_ignore_ascii_case("li") {
                            index += 1;
                            let mut content = String::new();
                            for item_child in child.children.borrow().iter() {
                                let is_nested = match &item_child.data {
                                    NodeData::Element { name, .. } => matches!(
                                        name.local.to_string().to_ascii_lowercase().as_str(),
                                        "ul" | "ol"
                                    ),
                                    _ => false,
                                };
                                if !is_nested {
                                    render_roff_inline(item_child, &mut content);
                                }
                            }
                            let tag = if ordered {
                                format!("{index}.")
                            } else {
                                "\\(bu".to_owned()
                            };
                            self.out
                                .push_str(&format!(".IP \"{tag}\" 4\n{}\n", content.trim()));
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
                                if let Some(nested) = nested {
                                    self.render_block(item_child, &nested);
                                }
                            }
                        }
                    }
                }
            }
            "pre" => {
                let code = node_text(node);
                if self.ms {
                    self.out.push_str(".DS\n");
                    self.out.push_str(&escape_roff(&code));
                    self.out.push_str("\n.DE\n");
                } else {
                    self.out.push_str(".nf\n");
                    self.out.push_str(&escape_roff(&code));
                    self.out.push_str("\n.fi\n");
                }
            }
            "table" => {
                let mut rows = Vec::new();
                collect_rows(node, &mut rows);
                if rows.is_empty() {
                    return;
                }
                self.out.push_str(".TS\nallbox;\n");
                for row in rows {
                    self.out.push_str(&row.join("\t"));
                    self.out.push_str(".\n");
                }
                self.out.push_str(".TE\n");
            }
            "hr" => {
                self.out.push_str(".PP\n\\l'\\n(.lu'\n");
            }
            _ => self.render_blocks(node),
        }
    }
}

fn roff_document(html: &str, ms: bool) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut writer = RoffWriter {
        ms,
        out: String::new(),
        title: "CONVERTED".to_owned(),
    };
    writer.render_blocks(&dom.document);
    let RoffWriter { ms, out, title } = writer;
    let body = out.trim_end();
    if ms {
        format!(".TL\n{title}\n.PP\n{body}\n")
    } else {
        format!(".TH \"{title}\" 1\n{body}\n")
    }
}

pub(crate) fn write_man(html: &str) -> String {
    roff_document(html, false)
}

pub(crate) fn write_ms(html: &str) -> String {
    roff_document(html, true)
}

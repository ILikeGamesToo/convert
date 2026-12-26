// SPDX-License-Identifier: GPL-2.0-or-later

//! LaTeX source reader.
//!
//! Reads the document body of a `.tex` file into headings, paragraphs, inline
//! bold/italic/underline runs, list items and simple `tabular` tables. The
//! result is rendered to HTML for the PDF, DOCX, XLSX, EPUB, Markdown and PPTX
//! targets and to plain text for the text targets. The reader is deliberately
//! a structural subset, not a TeX engine: macros, math typesetting and package
//! commands are not evaluated.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::{output_name, unsupported};
use crate::text::encode_text;

#[derive(Clone, Debug, Default)]
struct Format {
    bold: bool,
    italic: bool,
    underline: bool,
}

#[derive(Clone, Debug, Default)]
struct Run {
    text: String,
    bold: bool,
    italic: bool,
    underline: bool,
}

#[derive(Clone, Debug)]
enum Block {
    Paragraph { heading: Option<u8>, runs: Vec<Run> },
    Table(Vec<Vec<Vec<Run>>>),
}

struct Parser {
    chars: Vec<char>,
    position: usize,
    blocks: Vec<Block>,
    runs: Vec<Run>,
    format: Format,
}

impl Parser {
    fn new(input: &str) -> Self {
        Self {
            chars: input.chars().collect(),
            position: 0,
            blocks: Vec::new(),
            runs: Vec::new(),
            format: Format::default(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn starts_with(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(offset, character)| {
            self.chars.get(self.position + offset).copied() == Some(character)
        })
    }

    fn push_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(last) = self.runs.last_mut() {
            if last.bold == self.format.bold
                && last.italic == self.format.italic
                && last.underline == self.format.underline
            {
                last.text.push_str(text);
                return;
            }
        }
        self.runs.push(Run {
            text: text.to_owned(),
            bold: self.format.bold,
            italic: self.format.italic,
            underline: self.format.underline,
        });
    }

    fn flush_paragraph(&mut self) {
        if self.runs.is_empty() {
            return;
        }
        let runs = std::mem::take(&mut self.runs);
        let text: String = runs.iter().map(|run| run.text.as_str()).collect();
        if text.trim().is_empty() {
            return;
        }
        self.blocks.push(Block::Paragraph {
            heading: None,
            runs,
        });
    }

    fn read_group(&mut self) -> String {
        self.skip_spaces();
        if self.peek() != Some('{') {
            return self.read_token();
        }
        self.position += 1;
        let mut depth = 1usize;
        let mut text = String::new();
        while let Some(character) = self.peek() {
            self.position += 1;
            match character {
                '{' => {
                    depth += 1;
                    text.push(character);
                }
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    text.push(character);
                }
                '\\' => {
                    text.push(character);
                    if let Some(next) = self.peek() {
                        self.position += 1;
                        text.push(next);
                    }
                }
                _ => text.push(character),
            }
        }
        text
    }

    fn read_token(&mut self) -> String {
        match self.peek() {
            Some('\\') => {
                self.position += 1;
                let mut name = String::from("\\");
                while let Some(character) = self.peek() {
                    if character.is_ascii_alphabetic() {
                        name.push(character);
                        self.position += 1;
                    } else {
                        break;
                    }
                }
                if name.len() == 1 {
                    if let Some(next) = self.peek() {
                        name.push(next);
                        self.position += 1;
                    }
                }
                name
            }
            Some(character) => {
                self.position += 1;
                character.to_string()
            }
            None => String::new(),
        }
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.position += 1;
        }
    }

    fn skip_optional(&mut self) {
        self.skip_spaces();
        if self.peek() == Some('[') {
            self.position += 1;
            let mut depth = 1usize;
            while let Some(character) = self.peek() {
                self.position += 1;
                match character {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn read_braced_name(&mut self) -> String {
        let mut name = String::new();
        while let Some(character) = self.peek() {
            self.position += 1;
            if character == '}' {
                break;
            }
            name.push(character);
        }
        name.trim().to_owned()
    }

    fn peek_command(&self) -> String {
        let mut index = self.position + 1;
        let mut name = String::new();
        while let Some(character) = self.chars.get(index).copied() {
            if character.is_ascii_alphabetic() {
                name.push(character);
                index += 1;
            } else {
                break;
            }
        }
        name
    }

    fn read_environment_body(&mut self, name: &str) -> String {
        let end = format!("\\end{{{name}}}");
        let mut body = String::new();
        while self.position < self.chars.len() {
            if self.starts_with(&end) {
                self.position += end.chars().count();
                break;
            }
            body.push(self.chars[self.position]);
            self.position += 1;
        }
        body
    }

    fn parse_inline(&mut self, text: &str, format: Format, output: &mut Vec<Run>) {
        let mut inner = Parser::new(text);
        inner.format = format;
        while inner.position < inner.chars.len() {
            inner.parse_inline_step();
        }
        output.extend(inner.runs);
    }

    fn parse_inline_step(&mut self) {
        let Some(character) = self.peek() else {
            return;
        };
        match character {
            '\\' => {
                self.position += 1;
                let mut name = String::new();
                while let Some(next) = self.peek() {
                    if next.is_ascii_alphabetic() {
                        name.push(next);
                        self.position += 1;
                    } else {
                        break;
                    }
                }
                if name.is_empty() {
                    if let Some(next) = self.peek() {
                        self.position += 1;
                        match next {
                            '%' | '&' | '_' | '#' | '$' | '{' | '}' => {
                                self.push_text(&next.to_string())
                            }
                            ' ' | ',' | ';' | ':' | '!' => self.push_text(" "),
                            '\\' => self.push_text("\n"),
                            _ => {}
                        }
                    }
                    return;
                }
                match name.as_str() {
                    "textbf" | "bfseries" => {
                        let argument = self.read_group();
                        let mut format = self.format.clone();
                        format.bold = true;
                        let mut runs = Vec::new();
                        self.parse_inline(&argument, format, &mut runs);
                        self.runs.extend(runs);
                    }
                    "textit" | "emph" | "itshape" => {
                        let argument = self.read_group();
                        let mut format = self.format.clone();
                        format.italic = true;
                        let mut runs = Vec::new();
                        self.parse_inline(&argument, format, &mut runs);
                        self.runs.extend(runs);
                    }
                    "underline" => {
                        let argument = self.read_group();
                        let mut format = self.format.clone();
                        format.underline = true;
                        let mut runs = Vec::new();
                        self.parse_inline(&argument, format, &mut runs);
                        self.runs.extend(runs);
                    }
                    "texttt" | "textrm" | "textsf" | "textnormal" | "mbox" | "mathrm" => {
                        let argument = self.read_group();
                        let mut runs = Vec::new();
                        self.parse_inline(&argument, self.format.clone(), &mut runs);
                        self.runs.extend(runs);
                    }
                    "href" => {
                        let _url = self.read_group();
                        let text = self.read_group();
                        let mut runs = Vec::new();
                        self.parse_inline(&text, self.format.clone(), &mut runs);
                        self.runs.extend(runs);
                    }
                    "url" | "path" => {
                        let text = self.read_group();
                        self.push_text(&text);
                    }
                    "footnote" => {
                        let text = self.read_group();
                        self.push_text(" (");
                        let mut runs = Vec::new();
                        self.parse_inline(&text, self.format.clone(), &mut runs);
                        self.runs.extend(runs);
                        self.push_text(")");
                    }
                    "cite" | "ref" | "eqref" | "label" | "includegraphics" | "bibliography"
                    | "bibliographystyle" | "usepackage" | "documentclass" | "title" | "author"
                    | "date" | "newcommand" | "renewcommand" | "setlength" => {
                        self.skip_optional();
                        let _ = self.read_group();
                    }
                    "item" => {
                        if self.peek() == Some(' ') {
                            self.position += 1;
                        }
                        self.push_text("• ");
                    }
                    "par" => {
                        self.flush_paragraph();
                    }
                    "newline" | "linebreak" => self.push_text("\n"),
                    "quad" | "qquad" | "enspace" | "space" => self.push_text(" "),
                    "ldots" | "dots" => self.push_text("..."),
                    "textendash" => self.push_text("–"),
                    "textemdash" => self.push_text("—"),
                    "LaTeX" => self.push_text("LaTeX"),
                    "TeX" => self.push_text("TeX"),
                    "begin" | "end" => {
                        let _ = self.read_group();
                    }
                    _ => {
                        self.skip_optional();
                        if self.peek() == Some('{') {
                            let argument = self.read_group();
                            let mut runs = Vec::new();
                            self.parse_inline(&argument, self.format.clone(), &mut runs);
                            self.runs.extend(runs);
                        }
                    }
                }
            }
            '{' | '}' => {
                self.position += 1;
            }
            '$' => {
                self.position += 1;
            }
            '~' => {
                self.position += 1;
                self.push_text(" ");
            }
            '`' => {
                self.position += 1;
                if self.peek() == Some('`') {
                    self.position += 1;
                    self.push_text("“");
                } else {
                    self.push_text("‘");
                }
            }
            '\'' => {
                self.position += 1;
                if self.peek() == Some('\'') {
                    self.position += 1;
                    self.push_text("”");
                } else {
                    self.push_text("’");
                }
            }
            '-' => {
                self.position += 1;
                if self.peek() == Some('-') {
                    self.position += 1;
                    if self.peek() == Some('-') {
                        self.position += 1;
                        self.push_text("—");
                    } else {
                        self.push_text("–");
                    }
                } else {
                    self.push_text("-");
                }
            }
            _ => {
                self.position += 1;
                self.push_text(&character.to_string());
            }
        }
    }

    fn parse_table(&mut self, body: &str) -> Vec<Vec<Vec<Run>>> {
        let mut rows = Vec::new();
        let mut row: Vec<Vec<Run>> = Vec::new();
        let mut cell = String::new();
        let mut chars = body.chars().peekable();
        while let Some(character) = chars.next() {
            match character {
                '&' => {
                    let mut runs = Vec::new();
                    self.parse_inline(&cell, Format::default(), &mut runs);
                    row.push(runs);
                    cell.clear();
                }
                '\\' => {
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                        let mut runs = Vec::new();
                        self.parse_inline(&cell, Format::default(), &mut runs);
                        row.push(runs);
                        cell.clear();
                        if !row.is_empty() {
                            rows.push(std::mem::take(&mut row));
                        }
                    } else {
                        cell.push(character);
                    }
                }
                _ => cell.push(character),
            }
        }
        if !cell.trim().is_empty() || !row.is_empty() {
            let mut runs = Vec::new();
            self.parse_inline(&cell, Format::default(), &mut runs);
            row.push(runs);
            if !row.is_empty() {
                rows.push(row);
            }
        }
        rows.retain(|row| {
            row.iter()
                .any(|cell| cell.iter().any(|run| !run.text.trim().is_empty()))
        });
        for row in &mut rows {
            for cell in row {
                for run in cell {
                    run.text = run.text.trim().to_owned();
                }
            }
        }
        rows
    }

    fn parse(&mut self) {
        while let Some(character) = self.peek() {
            match character {
                '\\' => {
                    if self.starts_with("\\begin{") {
                        self.position += "\\begin{".len();
                        let name = self.read_braced_name();
                        match name.as_str() {
                            "tabular" => {
                                let _ = self.read_group();
                                let body = self.read_environment_body("tabular");
                                let rows = self.parse_table(&body);
                                if !rows.is_empty() {
                                    self.flush_paragraph();
                                    self.blocks.push(Block::Table(rows));
                                }
                            }
                            "verbatim" | "lstlisting" | "minted" => {
                                let body = self.read_environment_body(&name);
                                self.flush_paragraph();
                                self.blocks.push(Block::Paragraph {
                                    heading: None,
                                    runs: vec![Run {
                                        text: body.trim_end().to_owned(),
                                        ..Default::default()
                                    }],
                                });
                            }
                            _ => {}
                        }
                    } else if self.starts_with("\\end{") {
                        self.position += "\\end{".len();
                        let _ = self.read_braced_name();
                    } else {
                        let name = self.peek_command();
                        match name.as_str() {
                            "section" | "subsection" | "subsubsection" | "paragraph"
                            | "chapter" => {
                                let level = match name.as_str() {
                                    "chapter" | "section" => 1,
                                    "subsection" => 2,
                                    "subsubsection" => 3,
                                    _ => 4,
                                };
                                self.position += 1 + name.len();
                                if self.peek() == Some('*') {
                                    self.position += 1;
                                }
                                self.skip_optional();
                                let title = self.read_group();
                                self.flush_paragraph();
                                let mut runs = Vec::new();
                                self.parse_inline(&title, Format::default(), &mut runs);
                                if !runs.is_empty() {
                                    self.blocks.push(Block::Paragraph {
                                        heading: Some(level),
                                        runs,
                                    });
                                }
                            }
                            "item" => {
                                self.position += 1 + name.len();
                                if self.peek() == Some(' ') {
                                    self.position += 1;
                                }
                                self.flush_paragraph();
                                self.push_text("• ");
                            }
                            "par" => {
                                self.position += 1 + name.len();
                                self.flush_paragraph();
                            }
                            "newline" | "linebreak" => {
                                self.position += 1 + name.len();
                                self.push_text("\n");
                            }
                            _ => self.parse_inline_step(),
                        }
                    }
                }
                '\n' => {
                    self.position += 1;
                    if self.peek() == Some('\n') {
                        while self.peek() == Some('\n') {
                            self.position += 1;
                        }
                        self.flush_paragraph();
                    } else {
                        self.push_text(" ");
                    }
                }
                '\r' => self.position += 1,
                _ => {
                    self.position += 1;
                    self.push_text(&character.to_string());
                }
            }
        }
        self.flush_paragraph();
    }
}

fn strip_comments(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    for line in input.lines() {
        let mut escaped = false;
        let mut cut = line.len();
        for (index, character) in line.char_indices() {
            if character == '%' && !escaped {
                cut = index;
                break;
            }
            escaped = character == '\\' && !escaped;
            if character != '\\' {
                escaped = false;
            }
        }
        output.push_str(&line[..cut]);
        output.push('\n');
    }
    output
}

fn body(input: &str) -> &str {
    if let Some(start) = input.find("\\begin{document}") {
        let rest = &input[start + "\\begin{document}".len()..];
        if let Some(end) = rest.find("\\end{document}") {
            return &rest[..end];
        }
        return rest;
    }
    input
}

fn parse(input: &[u8]) -> Result<Vec<Block>, ConvertError> {
    let text = String::from_utf8_lossy(input);
    let cleaned = strip_comments(&text);
    let mut parser = Parser::new(body(&cleaned));
    parser.parse();
    Ok(parser.blocks)
}

fn escape_html(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            '\n' => output.push_str("<br>"),
            character => output.push(character),
        }
    }
    output
}

fn render_runs(runs: &[Run]) -> String {
    let mut output = String::new();
    for run in runs {
        let mut text = escape_html(&run.text);
        if run.underline {
            text = format!("<u>{text}</u>");
        }
        if run.italic {
            text = format!("<em>{text}</em>");
        }
        if run.bold {
            text = format!("<strong>{text}</strong>");
        }
        output.push_str(&text);
    }
    output
}

fn render_html(blocks: &[Block]) -> String {
    let mut body = String::new();
    for block in blocks {
        match block {
            Block::Paragraph { heading, runs } => {
                let content = render_runs(runs);
                if let Some(level) = heading {
                    body.push_str(&format!("<h{level}>{content}</h{level}>"));
                } else {
                    body.push_str(&format!("<p>{content}</p>"));
                }
            }
            Block::Table(rows) => {
                body.push_str("<table>");
                for row in rows {
                    body.push_str("<tr>");
                    for cell in row {
                        body.push_str(&format!("<td>{}</td>", render_runs(cell)));
                    }
                    body.push_str("</tr>");
                }
                body.push_str("</table>");
            }
        }
    }
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>{body}</body></html>"
    )
}

fn render_text(blocks: &[Block]) -> String {
    let mut output = String::new();
    for block in blocks {
        match block {
            Block::Paragraph { runs, .. } => {
                let text: String = runs.iter().map(|run| run.text.as_str()).collect();
                if !text.trim().is_empty() {
                    output.push_str(&text);
                    output.push_str("\n\n");
                }
            }
            Block::Table(rows) => {
                for row in rows {
                    let cells: Vec<String> = row
                        .iter()
                        .map(|cell| cell.iter().map(|run| run.text.as_str()).collect())
                        .collect();
                    output.push_str(&cells.join("\t"));
                    output.push('\n');
                }
                output.push('\n');
            }
        }
    }
    output.trim_end().to_owned() + "\n"
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let blocks = parse(input)?;
    let html = render_html(&blocks);
    let bytes = match target {
        OutputFormat::Text
        | OutputFormat::TextUtf8NoBom
        | OutputFormat::TextUtf8Bom
        | OutputFormat::TextUtf16Le
        | OutputFormat::TextUtf16Be
        | OutputFormat::TextUtf32Le
        | OutputFormat::TextUtf32Be => encode_text(&render_text(&blocks), target)?,
        OutputFormat::Html => html.into_bytes(),
        OutputFormat::Markdown => {
            return crate::ebook::convert_document(input_name, html.as_bytes(), "html", target);
        }
        OutputFormat::Epub => {
            return crate::ebook::convert_to_epub(input_name, html.as_bytes(), "html", options);
        }
        OutputFormat::Pdf => {
            return crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options);
        }
        OutputFormat::Docx => {
            return crate::docx_write::convert(input_name, html.as_bytes(), "html", options);
        }
        OutputFormat::Xlsx => {
            return crate::xlsx_write::convert(input_name, html.as_bytes(), "html");
        }
        OutputFormat::Pptx => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            let bytes = crate::office_write::pdf_to_pptx(&pdf[0].bytes)?;
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes,
            }]);
        }
        OutputFormat::Svg | OutputFormat::Svgz => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            return crate::convert::render_pdf_svg_pages(
                input_name,
                &pdf[0].bytes,
                target,
                options,
            );
        }
        _ if target.is_image_target() => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            return crate::convert::render_pdf_pages(input_name, &pdf[0].bytes, target, options);
        }
        _ => return Err(unsupported("tex", target)),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[u8] = br#"
\documentclass{article}
\usepackage{hyperref}
\title{Ignored title}
\begin{document}
\section{Introduction}
This is \textbf{bold} and \emph{italic} text with 50\% more.
\subsection{Details}
\begin{itemize}
\item First item
\item Second item
\end{itemize}
\begin{tabular}{ll}
A & B \\
C & D \\
\end{tabular}
\end{document}
"#;

    #[test]
    fn reads_headings_formatting_lists_and_tables() {
        let blocks = parse(SAMPLE).unwrap();
        let html = render_html(&blocks);
        assert!(html.contains("<h1>Introduction</h1>"), "{html}");
        assert!(html.contains("<h2>Details</h2>"), "{html}");
        assert!(html.contains("<strong>bold</strong>"), "{html}");
        assert!(html.contains("<em>italic</em>"), "{html}");
        assert!(html.contains("50% more"), "{html}");
        assert!(html.contains("• First item"), "{html}");
        assert!(
            html.contains(
                "<table><tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr></table>"
            ),
            "{html}"
        );
        assert!(!html.contains("Ignored title"), "{html}");
    }

    #[test]
    fn converts_latex_to_text_html_pdf_docx_xlsx_and_pptx() {
        let text = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Text).unwrap();
        assert_eq!(text[0].name, std::path::PathBuf::from("paper.txt"));
        assert!(String::from_utf8_lossy(&text[0].bytes).contains("Introduction"));

        let html = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Html).unwrap();
        assert!(String::from_utf8_lossy(&html[0].bytes).contains("<strong>bold</strong>"));

        let pdf = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Pdf).unwrap();
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));

        let docx = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Docx).unwrap();
        assert_eq!(docx[0].name, std::path::PathBuf::from("paper.docx"));

        let xlsx = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Xlsx).unwrap();
        assert_eq!(xlsx[0].name, std::path::PathBuf::from("paper.xlsx"));

        let pptx = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Pptx).unwrap();
        assert_eq!(pptx[0].name, std::path::PathBuf::from("paper.pptx"));
        assert!(pptx[0].bytes.starts_with(b"PK"));

        let png = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Png).unwrap();
        assert_eq!(png[0].name, std::path::PathBuf::from("paper_0.png"));
        assert!(png[0].bytes.starts_with(b"\x89PNG"));

        let svg = crate::convert::convert_bytes("paper.tex", SAMPLE, OutputFormat::Svg).unwrap();
        assert_eq!(svg[0].name, std::path::PathBuf::from("paper_0.svg"));
        assert!(svg[0].bytes.starts_with(b"<svg"));
    }
}

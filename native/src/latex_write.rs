// SPDX-License-Identifier: GPL-2.0-or-later

//! LaTeX writer for HTML and plain text.
//!
//! Converts the HTML produced by the office, markup, RTF, LaTeX and ebook
//! readers into a standalone LaTeX article: headings become sections, lists
//! become itemize/enumerate, tables become tabular, and inline emphasis maps to
//! textbf/emph/underline. It is a structural writer, not a TeX pretty-printer.

use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

fn escape(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => output.push_str("\\textbackslash{}"),
            '{' => output.push_str("\\{"),
            '}' => output.push_str("\\}"),
            '$' => output.push_str("\\$"),
            '&' => output.push_str("\\&"),
            '#' => output.push_str("\\#"),
            '%' => output.push_str("\\%"),
            '_' => output.push_str("\\_"),
            '~' => output.push_str("\\textasciitilde{}"),
            '^' => output.push_str("\\textasciicircum{}"),
            character => output.push(character),
        }
    }
    output
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn collect_table_rows(node: &Handle, rows: &mut Vec<Vec<String>>) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if local == "tr" {
            let mut row = Vec::new();
            collect_table_cells(node, &mut row);
            if !row.is_empty() {
                rows.push(row);
            }
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_table_rows(child, rows);
    }
}

fn collect_table_cells(node: &Handle, row: &mut Vec<String>) {
    if let NodeData::Element { name, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if matches!(local.as_str(), "td" | "th") {
            row.push(collapsed(&node_text(node)));
            return;
        }
    }
    for child in node.children.borrow().iter() {
        collect_table_cells(child, row);
    }
}

fn render_children(node: &Handle, output: &mut String) {
    for child in node.children.borrow().iter() {
        render_node(child, output);
    }
}

fn render_node(node: &Handle, output: &mut String) {
    match &node.data {
        NodeData::Text { contents } => {
            let text = collapsed(&contents.borrow());
            if !text.is_empty() {
                output.push_str(&escape(&text));
            }
        }
        NodeData::Element { name, attrs, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = local[1..].parse::<u8>().unwrap_or(1);
                    let mut content = String::new();
                    render_children(node, &mut content);
                    let content = content.trim();
                    if !content.is_empty() {
                        let command = match level {
                            1 => "section",
                            2 => "subsection",
                            3 => "subsubsection",
                            4 => "paragraph",
                            _ => "subparagraph",
                        };
                        output.push_str(&format!("\\{command}{{{content}}}\n\n"));
                    }
                }
                "p" => {
                    let mut content = String::new();
                    render_children(node, &mut content);
                    let content = content.trim();
                    if !content.is_empty() {
                        output.push_str(content);
                        output.push_str("\n\n");
                    }
                }
                "ul" | "ol" => {
                    let environment = if local == "ul" {
                        "itemize"
                    } else {
                        "enumerate"
                    };
                    output.push_str(&format!("\\begin{{{environment}}}\n"));
                    render_children(node, output);
                    output.push_str(&format!("\\end{{{environment}}}\n\n"));
                }
                "li" => {
                    output.push_str("\\item ");
                    let mut content = String::new();
                    render_children(node, &mut content);
                    output.push_str(content.trim());
                    output.push('\n');
                }
                "table" => {
                    let mut rows = Vec::new();
                    collect_table_rows(node, &mut rows);
                    if !rows.is_empty() {
                        let columns = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
                        output
                            .push_str(&format!("\\begin{{tabular}}{{{}}}\n", "l".repeat(columns)));
                        for row in rows {
                            let cells: Vec<String> = row.iter().map(|cell| escape(cell)).collect();
                            output.push_str(&cells.join(" & "));
                            output.push_str(" \\\\\n");
                        }
                        output.push_str("\\end{tabular}\n\n");
                    }
                }
                "pre" => {
                    let text = node_text(node);
                    output.push_str("\\begin{verbatim}\n");
                    output.push_str(text.trim_end());
                    output.push_str("\n\\end{verbatim}\n\n");
                }
                "strong" | "b" => {
                    let mut content = String::new();
                    render_children(node, &mut content);
                    output.push_str(&format!("\\textbf{{{}}}", content.trim()));
                }
                "em" | "i" => {
                    let mut content = String::new();
                    render_children(node, &mut content);
                    output.push_str(&format!("\\emph{{{}}}", content.trim()));
                }
                "u" => {
                    let mut content = String::new();
                    render_children(node, &mut content);
                    output.push_str(&format!("\\underline{{{}}}", content.trim()));
                }
                "code" | "tt" => {
                    let mut content = String::new();
                    render_children(node, &mut content);
                    output.push_str(&format!("\\texttt{{{}}}", content.trim()));
                }
                "a" => {
                    let href = attrs.borrow().iter().find_map(|attribute| {
                        (attribute
                            .name
                            .local
                            .to_string()
                            .eq_ignore_ascii_case("href"))
                        .then(|| attribute.value.to_string())
                    });
                    let mut content = String::new();
                    render_children(node, &mut content);
                    let content = content.trim();
                    if let Some(href) = href.filter(|href| !href.is_empty()) {
                        output.push_str(&format!("\\href{{{}}}{{{content}}}", escape(&href)));
                    } else {
                        output.push_str(content);
                    }
                }
                "br" => output.push_str("\\\\\n"),
                "script" | "style" | "head" | "title" => {}
                _ => render_children(node, output),
            }
        }
        _ => render_children(node, output),
    }
}

pub(crate) fn from_html(html: &str) -> String {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut body = String::new();
    render_node(&dom.document, &mut body);
    let body = body.trim();
    format!(
        "\\documentclass{{article}}\n\\usepackage[utf8]{{inputenc}}\n\\usepackage{{hyperref}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n"
    )
}

pub(crate) fn from_text(text: &str) -> String {
    let mut body = String::new();
    for paragraph in text.split("\n\n") {
        let paragraph = collapsed(paragraph);
        if !paragraph.is_empty() {
            body.push_str(&escape(&paragraph));
            body.push_str("\n\n");
        }
    }
    let body = body.trim();
    format!(
        "\\documentclass{{article}}\n\\usepackage[utf8]{{inputenc}}\n\\begin{{document}}\n{body}\n\\end{{document}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_latex_from_html() {
        let html = "<html><body><h1>Title</h1><p>Hello <strong>bold</strong> and <em>italic</em> with 50% &amp; more.</p><ul><li>One</li><li>Two</li></ul><table><tr><td>A</td><td>B</td></tr><tr><td>C</td><td>D</td></tr></table></body></html>";
        let latex = from_html(html);
        assert!(latex.contains("\\section{Title}"), "{latex}");
        assert!(latex.contains("\\textbf{bold}"), "{latex}");
        assert!(latex.contains("\\emph{italic}"), "{latex}");
        assert!(latex.contains("50\\% \\& more"), "{latex}");
        assert!(latex.contains("\\begin{itemize}"), "{latex}");
        assert!(latex.contains("\\item One"), "{latex}");
        assert!(latex.contains("\\begin{tabular}{ll}"), "{latex}");
        assert!(latex.contains("A & B \\\\"), "{latex}");
    }

    #[test]
    fn writes_latex_from_text() {
        let latex = from_text("First paragraph.\n\nSecond with 100% & $5.");
        assert!(latex.contains("First paragraph."), "{latex}");
        assert!(latex.contains("Second with 100\\% \\& \\$5."), "{latex}");
    }

    #[test]
    fn converts_pdf_and_docx_to_latex() {
        let pdf = crate::document::text_to_pdf(
            b"Hello from PDF.\n\nSecond paragraph.",
            crate::options::ConversionOptions::default(),
        )
        .unwrap();
        let files =
            crate::convert::convert_bytes("report.pdf", &pdf, crate::format::OutputFormat::Latex)
                .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("report.tex"));
        let latex = String::from_utf8_lossy(&files[0].bytes);
        assert!(latex.contains("\\documentclass{article}"), "{latex}");
        assert!(latex.contains("Hello from PDF."), "{latex}");

        let docx = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-office.docx"),
        )
        .unwrap();
        let files =
            crate::convert::convert_bytes("report.docx", &docx, crate::format::OutputFormat::Latex)
                .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("report.tex"));
        let latex = String::from_utf8_lossy(&files[0].bytes);
        assert!(latex.contains("\\section{"), "{latex}");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! The pandoc markup subset: pure-Rust readers and writers for the document
//! formats the website reaches through its pandoc WASM build.
//!
//! Every reader turns its input into the same small HTML document the RTF and
//! LaTeX readers produce, so the existing PDF, DOCX, EPUB, XLSX, Markdown,
//! image and SVG routes work unchanged. Every writer takes that HTML and emits
//! the target markup.

mod asciidoc;
mod odt;
mod pod;
mod read;
mod roff;
mod rst;
mod typst;
mod wiki;
mod write;

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::{output_name, unsupported};
use crate::text::encode_text;

/// Whether `extension` is one of the markup inputs this module reads.
pub(crate) fn is_markup_input_extension(extension: &str) -> bool {
    crate::shared::is_markup_extension(extension)
}

/// Whether `target` is one of the markup outputs this module writes.
pub(crate) fn is_markup_output(target: OutputFormat) -> bool {
    matches!(
        target,
        OutputFormat::Man
            | OutputFormat::AsciiDoc
            | OutputFormat::Ansi
            | OutputFormat::Bibtex
            | OutputFormat::Djot
            | OutputFormat::DokuWiki
            | OutputFormat::Fb2
            | OutputFormat::Fodt
            | OutputFormat::Haddock
            | OutputFormat::Icml
            | OutputFormat::Ipynb
            | OutputFormat::Jira
            | OutputFormat::Markua
            | OutputFormat::Mathml
            | OutputFormat::Ms
            | OutputFormat::Muse
            | OutputFormat::Odt
            | OutputFormat::Opml
            | OutputFormat::Org
            | OutputFormat::Rst
            | OutputFormat::T2t
            | OutputFormat::Texi
            | OutputFormat::Textile
            | OutputFormat::Typst
            | OutputFormat::Wiki
            | OutputFormat::Xwiki
            | OutputFormat::Zimwiki
    )
}

/// Converts one markup input to any target the document pipeline supports.
pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let html = read::to_html(extension, input)?;
    convert_html_document(input_name, &html, target, options)
}

/// Writes one markup output from the HTML the input produced.
pub(crate) fn write_output(
    input_name: &str,
    html: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let html = String::from_utf8_lossy(html);
    write::write(input_name, &html, target, options)
}

/// Routes an HTML document to every target the RTF and LaTeX readers offer.
pub(crate) fn convert_html_document(
    input_name: &str,
    html: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let bytes = match target {
        OutputFormat::Text
        | OutputFormat::TextUtf8NoBom
        | OutputFormat::TextUtf8Bom
        | OutputFormat::TextUtf16Le
        | OutputFormat::TextUtf16Be
        | OutputFormat::TextUtf32Le
        | OutputFormat::TextUtf32Be => encode_text(&html_to_text(html), target)?,
        OutputFormat::Html => html.as_bytes().to_vec(),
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
        OutputFormat::Csv | OutputFormat::Json | OutputFormat::Xml => {
            return crate::xlsx_write::html_to_data(input_name, html.as_bytes(), "html", target);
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
        OutputFormat::Pptx => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            let bytes = crate::office_write::pdf_to_pptx(&pdf[0].bytes)?;
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes,
            }]);
        }
        OutputFormat::Rtf => return crate::rtf_write::convert(input_name, html),
        OutputFormat::Bbcode => return crate::bbcode_write::convert(input_name, html),
        OutputFormat::Latex => crate::latex_write::from_html(html).into_bytes(),
        _ if target.is_image_target() => {
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            return crate::convert::render_pdf_pages(input_name, &pdf[0].bytes, target, options);
        }
        _ if is_markup_output(target) => {
            return write::write(input_name, html, target, options);
        }
        _ => return Err(unsupported("markup", target)),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

/// Plain text of an HTML document, in reading order.
pub(crate) fn html_to_text(html: &str) -> String {
    let dom = crate::ebook::parse_html(html);
    let nodes = crate::ebook::body_nodes(&dom);
    crate::ebook::text_nodes(&nodes)
}

/// Wraps a body fragment in the same minimal HTML document the other readers
/// emit.
pub(crate) fn html_document(body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>{body}</body></html>"
    )
}

pub(crate) fn escape_html(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&#39;"),
            character => output.push(character),
        }
    }
    output
}

pub(crate) fn escape_xml(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            '\'' => output.push_str("&apos;"),
            character => output.push(character),
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(html: &str, target: OutputFormat) -> String {
        let files = write_output(
            "note.html",
            html.as_bytes(),
            target,
            ConversionOptions::default(),
        )
        .unwrap();
        String::from_utf8_lossy(&files[0].bytes).into_owned()
    }

    #[test]
    fn wiki_readers_convert_headings_emphasis_lists_and_links() {
        let html = read::to_html(
            "wiki",
            b"== Heading ==\n'''bold''' and ''italic''\n* one\n* two\n[[Page|label]]",
        )
        .unwrap();
        assert!(html.contains("<h2>Heading</h2>"), "{html}");
        assert!(html.contains("<strong>bold</strong>"), "{html}");
        assert!(html.contains("<em>italic</em>"), "{html}");
        assert!(html.contains("<ul><li>one</li><li>two</li></ul>"), "{html}");
        assert!(html.contains("<a href=\"#Page\">label</a>"), "{html}");

        let creole = read::to_html("creole", b"= Title =\n**bold** //italic//\n* item").unwrap();
        assert!(creole.contains("<h1>Title</h1>"), "{creole}");
        assert!(creole.contains("<strong>bold</strong>"), "{creole}");
        assert!(creole.contains("<em>italic</em>"), "{creole}");
        assert!(creole.contains("<li>item</li>"), "{creole}");

        let dokuwiki =
            read::to_html("dokuwiki", b"====== Title ======\n**bold** //italic//").unwrap();
        assert!(dokuwiki.contains("<h1>Title</h1>"), "{dokuwiki}");
        assert!(dokuwiki.contains("<strong>bold</strong>"), "{dokuwiki}");

        let jira = read::to_html("jira", b"h1. Title\n*bold* _italic_").unwrap();
        assert!(jira.contains("<h1>Title</h1>"), "{jira}");
        assert!(jira.contains("<strong>bold</strong>"), "{jira}");
        assert!(jira.contains("<em>italic</em>"), "{jira}");

        let textile = read::to_html("textile", b"h1. Title\n*bold* _italic_").unwrap();
        assert!(textile.contains("<h1>Title</h1>"), "{textile}");
        assert!(textile.contains("<strong>bold</strong>"), "{textile}");

        let tikiwiki = read::to_html("tikiwiki", b"! Title\n__bold__ ''italic''").unwrap();
        assert!(tikiwiki.contains("<h1>Title</h1>"), "{tikiwiki}");
        assert!(tikiwiki.contains("<strong>bold</strong>"), "{tikiwiki}");

        let twiki = read::to_html("twiki", b"---+ Title\n*bold* _italic_").unwrap();
        assert!(twiki.contains("<h1>Title</h1>"), "{twiki}");
        assert!(twiki.contains("<strong>bold</strong>"), "{twiki}");

        let vimwiki = read::to_html("vimwiki", b"= Title =\n*bold* _italic_").unwrap();
        assert!(vimwiki.contains("<h1>Title</h1>"), "{vimwiki}");
        assert!(vimwiki.contains("<strong>bold</strong>"), "{vimwiki}");

        let haddock = read::to_html("haddock", b"= Title =\n**bold** /italic/").unwrap();
        assert!(haddock.contains("<h1>Title</h1>"), "{haddock}");
        assert!(haddock.contains("<strong>bold</strong>"), "{haddock}");

        let muse = read::to_html("muse", b"* Title\n*bold* /italic/").unwrap();
        assert!(muse.contains("<h1>Title</h1>"), "{muse}");
        assert!(muse.contains("<strong>bold</strong>"), "{muse}");

        let t2t = read::to_html("t2t", b"= Title =\n**bold** //italic//").unwrap();
        assert!(t2t.contains("<h1>Title</h1>"), "{t2t}");
        assert!(t2t.contains("<strong>bold</strong>"), "{t2t}");
    }

    #[test]
    fn rst_asciidoc_and_pod_readers_handle_structure() {
        let rst = read::to_html(
            "rst",
            b"Title\n=====\n\n* one\n* two\n\n.. code-block:: rust\n\n   fn main() {}\n",
        )
        .unwrap();
        assert!(rst.contains("<h1>Title</h1>"), "{rst}");
        assert!(rst.contains("<ul><li>one</li><li>two</li></ul>"), "{rst}");
        assert!(
            rst.contains("<pre><code>\nfn main() {}</code></pre>"),
            "{rst}"
        );

        let adoc = read::to_html(
            "adoc",
            b"= Title\n\n* one\n* two\n\n[source,rust]\n----\nfn main() {}\n----\n",
        )
        .unwrap();
        assert!(adoc.contains("<h1>Title</h1>"), "{adoc}");
        assert!(adoc.contains("<ul><li>one</li><li>two</li></ul>"), "{adoc}");
        assert!(
            adoc.contains("<pre><code class=\"language-rust\">fn main() {}</code></pre>"),
            "{adoc}"
        );

        let pod = read::to_html(
            "pod",
            b"=head1 NAME\n\nB<bold> and I<italic>\n\n=over\n\n=item * one\n\n=item * two\n\n=back\n",
        )
        .unwrap();
        assert!(pod.contains("<h1>NAME</h1>"), "{pod}");
        assert!(
            pod.contains("<strong>bold</strong> and <em>italic</em>"),
            "{pod}"
        );
        assert!(pod.contains("<ul><li>one</li><li>two</li></ul>"), "{pod}");
    }

    #[test]
    fn roff_readers_handle_sections_and_macros() {
        let man = read::to_html(
            "1",
            b".TH TEST 1\n.SH NAME\ntest \\- a test\n.SH DESCRIPTION\n.B bold\ntext\n",
        )
        .unwrap();
        assert!(man.contains("<h1>NAME</h1>"), "{man}");
        assert!(man.contains("<p>test - a test</p>"), "{man}");
        assert!(man.contains("<h1>DESCRIPTION</h1>"), "{man}");
        assert!(man.contains("<p><strong>bold</strong> text</p>"), "{man}");

        let mdoc = read::to_html(
            "mdoc",
            b".Dd January 1, 2026\n.Dt TEST 1\n.Os\n.Sh NAME\n.Nm test\n.Nd a test\n.Sh DESCRIPTION\n.Ar file\n",
        )
        .unwrap();
        assert!(mdoc.contains("<h1>NAME</h1>"), "{mdoc}");
        assert!(mdoc.contains("<p>test — a test</p>"), "{mdoc}");
        assert!(mdoc.contains("<p><em>file</em></p>"), "{mdoc}");
    }

    #[test]
    fn structured_readers_handle_fb2_opml_ipynb_bibliographies_and_jats() {
        let fb2 = read::to_html(
            "fb2",
            br#"<?xml version="1.0"?>
<FictionBook xmlns="http://www.gribuser.ru/xml/fictionbook/2.0">
<description><title-info><book-title>Test Book</book-title><author><first-name>Ada</first-name><last-name>Lovelace</last-name></author></title-info></description>
<body><section><title><p>Chapter One</p></title><p>Hello <emphasis>world</emphasis>.</p></section></body>
</FictionBook>"#,
        )
        .unwrap();
        assert!(fb2.contains("<h1>Test Book</h1>"), "{fb2}");
        assert!(fb2.contains("Ada Lovelace"), "{fb2}");
        assert!(fb2.contains("<h2>Chapter One</h2>"), "{fb2}");
        assert!(fb2.contains("<p>Hello <em>world</em>.</p>"), "{fb2}");

        let opml = read::to_html(
            "opml",
            br#"<?xml version="1.0"?>
<opml version="2.0"><head><title>Outline</title></head><body><outline text="One"><outline text="Two"/></outline></body></opml>"#,
        )
        .unwrap();
        assert!(opml.contains("<h1>Outline</h1>"), "{opml}");
        assert!(opml.contains("<li>One<ul><li>Two</li></ul></li>"), "{opml}");

        let ipynb = read::to_html(
            "ipynb",
            br##"{"cells":[{"cell_type":"markdown","source":["# Title\n","Body"]},{"cell_type":"code","source":"print(1)","outputs":[{"text":["1\n"]}]}]}"##,
        )
        .unwrap();
        assert!(ipynb.contains("<h1>Title</h1>"), "{ipynb}");
        assert!(
            ipynb.contains("<pre><code>print(1)</code></pre>"),
            "{ipynb}"
        );
        assert!(ipynb.contains("<pre>1\n</pre>"), "{ipynb}");

        let bib = read::to_html(
            "bib",
            b"@article{knuth1984,\n  author = {Donald Knuth},\n  title = {Literate Programming},\n  year = {1984},\n  journal = {The Computer Journal}\n}\n",
        )
        .unwrap();
        assert!(bib.contains("<h2>References</h2>"), "{bib}");
        assert!(
            bib.contains("<strong>Literate Programming</strong> — Donald Knuth (1984). <em>The Computer Journal</em>"),
            "{bib}"
        );

        let ris = read::to_html(
            "ris",
            b"TY  - JOUR\nTI  - A Title\nAU  - Doe, Jane\nPY  - 2020\nJO  - Journal\nER  -\n",
        )
        .unwrap();
        assert!(
            ris.contains("<strong>A Title</strong> — Doe, Jane (2020). <em>Journal</em>"),
            "{ris}"
        );

        let endnote = read::to_html(
            "endnotexml",
            br#"<xml><records><record><titles><title>Title</title></titles><contributors><authors><author>Doe, Jane</author></authors></contributors><dates><year>2020</year></dates></record></records></xml>"#,
        )
        .unwrap();
        assert!(
            endnote.contains("<strong>Title</strong> — Doe, Jane (2020)"),
            "{endnote}"
        );

        let jats = read::to_html(
            "bits",
            br#"<article><front><article-meta><title-group><article-title>Paper</article-title></title-group></article-meta></front><body><sec><title>Intro</title><p>Hello <bold>world</bold>.</p></sec></body></article>"#,
        )
        .unwrap();
        assert!(jats.contains("<h1>Paper</h1>"), "{jats}");
        assert!(jats.contains("<h3>Intro</h3>"), "{jats}");
        assert!(
            jats.contains("<p>Hello <strong>world</strong>.</p>"),
            "{jats}"
        );
    }

    #[test]
    fn org_djot_and_fodt_readers_emit_html() {
        let org = read::to_html("org", b"* Heading\nSome *bold* text.\n").unwrap();
        assert!(org.contains("<h1>Heading</h1>"), "{org}");
        assert!(org.contains("<b>bold</b>"), "{org}");

        let djot = read::to_html("dj", b"# Heading\n\nSome *bold* text.\n").unwrap();
        assert!(djot.contains("<h1>Heading</h1>"), "{djot}");
        assert!(djot.contains("<strong>bold</strong>"), "{djot}");

        let fodt = read::to_html(
            "fodt",
            br#"<?xml version="1.0"?>
<office:document xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
<office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style></office:automatic-styles>
<office:body><office:text><text:h text:outline-level="1">Title</text:h><text:p>Hello <text:span text:style-name="T1">bold</text:span></text:p></office:text></office:body>
</office:document>"#,
        )
        .unwrap();
        assert!(fodt.contains("<h1>Title</h1>"), "{fodt}");
        assert!(
            fodt.contains("<p>Hello <strong>bold</strong></p>"),
            "{fodt}"
        );
    }

    #[test]
    fn markup_writers_emit_their_markup() {
        let html = "<h1>Title</h1><p>Hello <strong>bold</strong> and <em>italic</em>.</p><ul><li>one</li><li>two</li></ul>";

        let man = write(html, OutputFormat::Man);
        assert!(man.contains(".TH \"CONVERTED\" 1"), "{man}");
        assert!(man.contains(".SH \"Title\""), "{man}");
        assert!(man.contains("\\fBbold\\fR"), "{man}");

        let ms = write(html, OutputFormat::Ms);
        assert!(ms.contains(".TL\nCONVERTED"), "{ms}");
        assert!(ms.contains(".NH 1\nTitle"), "{ms}");

        for (target, heading, bold, italic, bullet) in [
            (
                OutputFormat::AsciiDoc,
                "= Title",
                "*bold*",
                "_italic_",
                "* one",
            ),
            (OutputFormat::Org, "* Title", "*bold*", "/italic/", "- one"),
            (OutputFormat::Djot, "# Title", "*bold*", "_italic_", "- one"),
            (
                OutputFormat::Wiki,
                "= Title =",
                "'''bold'''",
                "''italic''",
                "* one",
            ),
            (
                OutputFormat::DokuWiki,
                "====== Title ======",
                "**bold**",
                "//italic//",
                "* one",
            ),
            (
                OutputFormat::Haddock,
                "= Title =",
                "**bold**",
                "/italic/",
                "* one",
            ),
            (
                OutputFormat::Jira,
                "h1. Title",
                "*bold*",
                "_italic_",
                "* one",
            ),
            (
                OutputFormat::Markua,
                "# Title",
                "**bold**",
                "*italic*",
                "- one",
            ),
            (
                OutputFormat::Muse,
                "* Title",
                "*bold*",
                "/italic/",
                " - one",
            ),
            (
                OutputFormat::T2t,
                "= Title",
                "**bold**",
                "//italic//",
                "- one",
            ),
            (
                OutputFormat::Textile,
                "h1. Title",
                "*bold*",
                "_italic_",
                "* one",
            ),
            (
                OutputFormat::Typst,
                "= Title",
                "*bold*",
                "_italic_",
                "- one",
            ),
            (
                OutputFormat::Xwiki,
                "= Title =",
                "**bold**",
                "//italic//",
                "* one",
            ),
            (
                OutputFormat::Zimwiki,
                "====== Title ======",
                "**bold**",
                "//italic//",
                "* one",
            ),
        ] {
            let output = write(html, target);
            assert!(output.contains(heading), "{target:?}: {output}");
            assert!(output.contains(bold), "{target:?}: {output}");
            assert!(output.contains(italic), "{target:?}: {output}");
            assert!(output.contains(bullet), "{target:?}: {output}");
        }

        let ansi = write(html, OutputFormat::Ansi);
        assert!(ansi.contains("\x1b[1;4mTitle\x1b[0m"), "{ansi:?}");
        assert!(ansi.contains("\x1b[1mbold\x1b[0m"), "{ansi:?}");
        assert!(ansi.contains("• one"), "{ansi:?}");

        let rst = write(html, OutputFormat::Rst);
        assert!(rst.contains("Title\n====="), "{rst}");
        assert!(rst.contains("**bold**"), "{rst}");
        assert!(rst.contains("*italic*"), "{rst}");
        assert!(rst.contains("* one"), "{rst}");

        let texi = write(html, OutputFormat::Texi);
        assert!(texi.contains("@chapter {Title}"), "{texi}");
        assert!(texi.contains("@strong{bold}"), "{texi}");
        assert!(texi.contains("@emph{italic}"), "{texi}");
        assert!(texi.contains("@item one"), "{texi}");

        let icml = write(html, OutputFormat::Icml);
        assert!(icml.contains("ParagraphStyle/Heading1"), "{icml}");
        assert!(icml.contains("<Content>Title</Content>"), "{icml}");
        assert!(icml.contains("CharacterStyle/Bold"), "{icml}");

        let bib = write(html, OutputFormat::Bibtex);
        assert!(bib.contains("@misc{converted,"), "{bib}");
        assert!(bib.contains("title = {Title}"), "{bib}");

        let fb2 = write(html, OutputFormat::Fb2);
        assert!(fb2.contains("<FictionBook"), "{fb2}");
        assert!(fb2.contains("<book-title>Title</book-title>"), "{fb2}");
        assert!(fb2.contains("<strong>bold</strong>"), "{fb2}");
        assert!(fb2.contains("<emphasis>italic</emphasis>"), "{fb2}");

        let opml = write(html, OutputFormat::Opml);
        assert!(opml.contains("<opml version=\"2.0\">"), "{opml}");
        assert!(opml.contains("<outline text=\"Title\">"), "{opml}");
        assert!(opml.contains("<outline text=\"one\"/>"), "{opml}");

        let ipynb = write(html, OutputFormat::Ipynb);
        let notebook: serde_json::Value = serde_json::from_str(&ipynb).unwrap();
        assert_eq!(notebook["cells"][0]["cell_type"], "markdown");
        let source = notebook["cells"][0]["source"].as_array().unwrap();
        assert!(source
            .iter()
            .any(|line| line.as_str().unwrap().contains("# Title")));

        let fodt = write(html, OutputFormat::Fodt);
        assert!(fodt.starts_with("<?xml"), "{fodt}");
        assert!(fodt.contains("office:mimetype=\"application/vnd.oasis.opendocument.text\""));
        assert!(fodt.contains("<text:h text:outline-level=\"1\""), "{fodt}");
        assert!(
            fodt.contains("<text:span text:style-name=\"T_bold\">bold</text:span>"),
            "{fodt}"
        );

        let mathml = write(html, OutputFormat::Mathml);
        assert_eq!(mathml, html);
    }

    #[test]
    fn odt_writer_packages_a_real_zip() {
        let files = write_output(
            "note.html",
            b"<h1>Title</h1><p>Hello <strong>bold</strong>.</p>",
            OutputFormat::Odt,
            ConversionOptions::default(),
        )
        .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("note.odt"));
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&files[0].bytes)).unwrap();
        let mut mimetype = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("mimetype").unwrap(), &mut mimetype)
            .unwrap();
        assert_eq!(mimetype, "application/vnd.oasis.opendocument.text");
        let mut content = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("content.xml").unwrap(), &mut content)
            .unwrap();
        assert!(
            content.contains("<text:h text:outline-level=\"1\""),
            "{content}"
        );
        assert!(
            content.contains("<text:span text:style-name=\"T_bold\">bold</text:span>"),
            "{content}"
        );
    }

    #[test]
    fn markup_inputs_convert_through_the_document_pipeline() {
        let wiki = b"== Heading ==\n'''bold''' text\n";
        let html = crate::convert::convert_bytes("note.wiki", wiki, OutputFormat::Html).unwrap();
        let html = String::from_utf8_lossy(&html[0].bytes);
        assert!(html.contains("<h2>Heading</h2>"), "{html}");
        assert!(html.contains("<strong>bold</strong>"), "{html}");

        let pdf = crate::convert::convert_bytes("note.wiki", wiki, OutputFormat::Pdf).unwrap();
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));
        let docx = crate::convert::convert_bytes("note.wiki", wiki, OutputFormat::Docx).unwrap();
        assert!(docx[0].bytes.starts_with(b"PK"));
        let markdown =
            crate::convert::convert_bytes("note.wiki", wiki, OutputFormat::Markdown).unwrap();
        assert!(String::from_utf8_lossy(&markdown[0].bytes).contains("Heading"));
        let odt = crate::convert::convert_bytes("note.wiki", wiki, OutputFormat::Odt).unwrap();
        assert!(odt[0].bytes.starts_with(b"PK"));
        let fb2 = crate::convert::convert_bytes("note.wiki", wiki, OutputFormat::Fb2).unwrap();
        assert!(String::from_utf8_lossy(&fb2[0].bytes).contains("<FictionBook"));

        let org = crate::convert::convert_bytes(
            "note.org",
            b"* Heading\nSome *bold* text.\n",
            OutputFormat::Html,
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&org[0].bytes).contains("<h1>Heading</h1>"));

        let rst = crate::convert::convert_bytes(
            "note.rst",
            b"Title\n=====\n\nBody text.\n",
            OutputFormat::AsciiDoc,
        )
        .unwrap();
        let rst = String::from_utf8_lossy(&rst[0].bytes);
        assert!(rst.contains("= Title"), "{rst}");
        assert!(rst.contains("Body text."), "{rst}");
    }
}

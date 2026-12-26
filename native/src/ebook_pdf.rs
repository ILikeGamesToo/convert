// SPDX-License-Identifier: GPL-2.0-or-later

//! Conversions between PDF and EPUB.
//!
//! `pdf → epub` translates a tagged PDF's structure tree to XHTML, or reflows
//! the text and raster images of an untagged PDF, into a validated EPUB.
//! `epub → pdf` walks the book's
//! spine, turns each content document into XHTML and hands the result to the
//! shared `html_pdf` layout engine (the same `printpdf`/`azul-layout` engine
//! office documents use). Nothing is shelled out and nothing is downloaded.

use crate::convert::ConvertedFile;
use crate::ebook::{self, ResolvedImage};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::html_pdf::{
    self, escape_xml, page_setup, render_html, RenderError, MAX_HTML_BYTES, MAX_IMAGES,
    MAX_IMAGE_BYTES,
};
use crate::options::ConversionOptions;
use crate::pdf::{self, PdfImage, TaggedGlyph, TaggedPage};
use crate::shared::output_name;
use pdf_extract::{
    Dictionary, Document, MediaBox, Object, ObjectId, OutputDev, OutputError, Transform,
};
use printpdf::Base64OrRaw;
use rbook::epub::{Epub, EpubChapter};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

type ImageHrefs = HashMap<u128, String>;
type ImageResources = Vec<(String, Vec<u8>)>;
type ChapterBundle = (Vec<EpubChapterData>, ImageResources);

const PDF_CSS: &str = r#"
body { font-family: "Liberation Serif", "Droid Sans Fallback", serif; font-size: 11pt; line-height: 1.45; color: #000000; }
h1 { font-size: 20pt; margin: 0 0 10pt 0; }
h2 { font-size: 16pt; margin: 12pt 0 6pt 0; }
h3 { font-size: 13pt; margin: 10pt 0 5pt 0; }
h4, h5, h6 { font-size: 11pt; margin: 8pt 0 4pt 0; }
p { margin: 0 0 6pt 0; }
blockquote { margin: 0 0 6pt 18pt; }
pre { font-family: "Liberation Mono", monospace; font-size: 9pt; white-space: pre-wrap; }
code { font-family: "Liberation Mono", monospace; font-size: 9pt; }
table { border-collapse: collapse; width: auto; max-width: 100%; margin: 0 0 8pt 0; }
td, th { border: 1px solid #666666; padding: 3pt; vertical-align: top; }
th { text-align: left; }
ul, ol { margin: 0 0 6pt 0; padding-left: 18pt; }
li { margin: 0 0 2pt 0; }
img { max-width: 100%; }
.page-break { break-before: page; }
"#;

const EPUB_CSS: &str = r#"
body { font-family: "Liberation Serif", "Droid Sans Fallback", serif; font-size: 11pt; line-height: 1.45; color: #000000; }
h1 { font-size: 20pt; margin: 0 0 10pt 0; }
h2 { font-size: 16pt; margin: 12pt 0 6pt 0; }
h3 { font-size: 13pt; margin: 10pt 0 5pt 0; }
h4, h5, h6 { font-size: 11pt; margin: 8pt 0 4pt 0; }
p { margin: 0 0 6pt 0; }
figure { margin: 0 0 8pt 0; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; width: auto; max-width: 100%; margin: 0 0 8pt 0; }
td, th { border: 1px solid #666666; padding: 3pt; vertical-align: top; }
th { text-align: left; }
"#;

/// Converts a PDF to an EPUB. A tagged PDF's structure tree becomes XHTML
/// (headings, paragraphs, tables, lists, figures and links); an untagged PDF
/// falls back to grouping text into lines and paragraphs and inferring headings
/// from the relative font size. Raster images are embedded as PNG resources. A
/// page with neither tagged content nor an extracted image is rendered to a
/// page image so a scanned or vector-only page still reaches the book.
pub(crate) fn pdf_to_epub(
    input_name: &str,
    input: &[u8],
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let page_count = pdf::page_count(input)?;
    if page_count == 0 {
        return Err(ConvertError::EbookEmpty);
    }
    let (chapters, image_resources) = if let Some(structure) = parse_tagged_structure(input) {
        tagged_chapters(input, &structure, page_count)?
    } else {
        untagged_chapters(input, page_count)?
    };
    build_epub(input_name, input, options, chapters, image_resources)
}

fn untagged_chapters(input: &[u8], page_count: usize) -> Result<ChapterBundle, ConvertError> {
    let mut text_pages = extract_text_pages(input)?.into_iter();
    let extracted_images = pdf::extract_images(input)?;
    let mut images_by_page: HashMap<usize, Vec<PdfImage>> = HashMap::new();
    for image in extracted_images {
        images_by_page.entry(image.page).or_default().push(image);
    }

    let mut pages: Vec<PageContent> = Vec::with_capacity(page_count);
    let mut needs_fallback = HashSet::new();
    for index in 0..page_count {
        let lines = text_pages.next().unwrap_or_default();
        let images = images_by_page.remove(&index).unwrap_or_default();
        if lines.is_empty() && images.is_empty() {
            needs_fallback.insert(index);
        }
        pages.push(PageContent { lines, images });
    }

    if !needs_fallback.is_empty() {
        let mut fallback: HashMap<usize, Vec<u8>> = HashMap::new();
        pdf::render_pages_with_dimensions(input, |index, _width, _height, image| {
            if needs_fallback.contains(&index) {
                if let Some(png) = html_pdf::encode_png(image) {
                    fallback.insert(index, png);
                }
            }
            Ok(())
        })?;
        for index in needs_fallback {
            if let Some(png) = fallback.remove(&index) {
                pages[index].images.push(PdfImage {
                    page: index,
                    top: 0.0,
                    left: 0.0,
                    cache_key: u128::MAX - index as u128,
                    png: Arc::new(png),
                });
            }
        }
    }

    let body_size = median_font_size(&pages);
    let (image_hrefs, image_resources) =
        collect_image_resources(pages.iter().flat_map(|page| page.images.iter()));

    let mut chapters: Vec<EpubChapterData> = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        let page_number = index + 1;
        let title = page_title(page, body_size, page_number);
        let body = page_html(page, body_size, page_number, &image_hrefs);
        if body.trim().is_empty() {
            continue;
        }
        chapters.push(EpubChapterData {
            title,
            href: format!("chapter-{}.xhtml", chapters.len() + 1),
            body,
        });
    }
    Ok((chapters, image_resources))
}

fn collect_image_resources<'a>(
    images: impl Iterator<Item = &'a PdfImage>,
) -> (ImageHrefs, ImageResources) {
    let mut image_hrefs: ImageHrefs = HashMap::new();
    let mut image_resources: ImageResources = Vec::new();
    for image in images {
        if !image_hrefs.contains_key(&image.cache_key) {
            let href = format!("images/img{}.png", image_hrefs.len());
            image_hrefs.insert(image.cache_key, href.clone());
            image_resources.push((href, image.png.as_ref().clone()));
        }
    }
    (image_hrefs, image_resources)
}

fn build_epub(
    input_name: &str,
    input: &[u8],
    options: ConversionOptions,
    chapters: Vec<EpubChapterData>,
    image_resources: ImageResources,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if chapters.is_empty() {
        return Err(ConvertError::EbookEmpty);
    }
    let mut written: Vec<EpubChapterData> = Vec::new();
    if options.epub_toc {
        written.push(contents_chapter(&chapters));
    }
    written.extend(chapters);
    let expected_chapters = written.len();

    let title = ebook::title_from_name(input_name);
    let mut builder = Epub::builder()
        .identifier(ebook::identifier_for(input))
        .title(title)
        .language("und")
        .resource(("style.css", EPUB_CSS.as_bytes()));
    for (href, bytes) in &image_resources {
        builder = builder.resource((href.as_str(), bytes.as_slice()));
    }
    for chapter in &written {
        builder = builder.chapter(
            EpubChapter::new(chapter.title.clone())
                .href(chapter.href.clone())
                .xhtml(chapter_xhtml(&chapter.title, &chapter.body)),
        );
    }
    let epub = builder.build();
    let bytes = epub
        .write()
        .compression(6)
        .to_vec()
        .map_err(|error| ConvertError::EbookWrite(error.to_string()))?;
    ebook::validate_written_epub(&bytes, expected_chapters)?;

    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Epub.extension()),
        bytes,
    }])
}

struct StructNode {
    tag: String,
    alt: Option<String>,
    attrs: StructAttrs,
    children: Vec<StructChild>,
}

enum StructChild {
    Node(StructNode),
    Mcid { page: usize, mcid: i32 },
}

#[derive(Default)]
struct StructAttrs {
    colspan: Option<u32>,
    rowspan: Option<u32>,
    ordered_list: bool,
    heading_level: Option<u8>,
    uri: Option<String>,
}

fn parse_tagged_structure(input: &[u8]) -> Option<StructNode> {
    let document = Document::load_mem(input).ok()?;
    let page_map: HashMap<ObjectId, usize> = document
        .get_pages()
        .into_iter()
        .map(|(page_number, id)| (id, page_number.saturating_sub(1) as usize))
        .collect();
    let catalog = document.catalog().ok()?;
    let root = catalog.get_deref(b"StructTreeRoot", &document).ok()?;
    let root_dict = root.as_dict().ok()?;
    let k = root_dict.get(b"K").ok()?;
    let mut children = Vec::new();
    parse_k(&document, k, None, &page_map, &mut children, 0);
    if children.is_empty() {
        return None;
    }
    Some(StructNode {
        tag: "Document".to_owned(),
        alt: None,
        attrs: StructAttrs::default(),
        children,
    })
}

fn resolve<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    let mut current = object;
    for _ in 0..32 {
        let Object::Reference(id) = current else {
            break;
        };
        let Ok(next) = document.get_object(*id) else {
            break;
        };
        current = next;
    }
    current
}

fn parse_k(
    document: &Document,
    object: &Object,
    inherited_page: Option<usize>,
    page_map: &HashMap<ObjectId, usize>,
    out: &mut Vec<StructChild>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    match resolve(document, object) {
        Object::Array(items) => {
            for item in items {
                parse_k(document, item, inherited_page, page_map, out, depth + 1);
            }
        }
        Object::Integer(mcid) => {
            if let Some(page) = inherited_page {
                out.push(StructChild::Mcid {
                    page,
                    mcid: *mcid as i32,
                });
            }
        }
        Object::Dictionary(dict) => {
            if dict.has(b"S") {
                if let Some(node) =
                    parse_struct_elem(document, dict, inherited_page, page_map, depth)
                {
                    out.push(StructChild::Node(node));
                }
            } else if let Ok(mcid) = dict.get(b"MCID").and_then(|object| object.as_i64()) {
                let page = dict
                    .get(b"Pg")
                    .ok()
                    .and_then(|object| object.as_reference().ok())
                    .and_then(|id| page_map.get(&id).copied())
                    .or(inherited_page);
                if let Some(page) = page {
                    out.push(StructChild::Mcid {
                        page,
                        mcid: mcid as i32,
                    });
                }
            }
        }
        _ => {}
    }
}

fn parse_struct_elem(
    document: &Document,
    dict: &Dictionary,
    inherited_page: Option<usize>,
    page_map: &HashMap<ObjectId, usize>,
    depth: usize,
) -> Option<StructNode> {
    let tag = dict
        .get(b"S")
        .ok()
        .and_then(|object| object.as_name().ok())
        .map(|name| String::from_utf8_lossy(name).into_owned())?;
    let page = dict
        .get(b"Pg")
        .ok()
        .and_then(|object| object.as_reference().ok())
        .and_then(|id| page_map.get(&id).copied())
        .or(inherited_page);
    let alt = dict
        .get(b"Alt")
        .ok()
        .and_then(|object| object.as_str().ok())
        .map(pdf::decode_pdf_text);
    let attrs = parse_struct_attrs(document, dict.get(b"A").ok());
    let mut children = Vec::new();
    if let Ok(k) = dict.get(b"K") {
        parse_k(document, k, page, page_map, &mut children, depth + 1);
    }
    Some(StructNode {
        tag,
        alt,
        attrs,
        children,
    })
}

fn parse_struct_attrs(document: &Document, object: Option<&Object>) -> StructAttrs {
    let mut attrs = StructAttrs::default();
    let Some(object) = object else {
        return attrs;
    };
    match resolve(document, object) {
        Object::Dictionary(dict) => parse_struct_attr_dict(dict, &mut attrs),
        Object::Array(items) => {
            for item in items {
                if let Object::Dictionary(dict) = resolve(document, item) {
                    parse_struct_attr_dict(dict, &mut attrs);
                }
            }
        }
        _ => {}
    }
    attrs
}

fn parse_struct_attr_dict(dict: &Dictionary, attrs: &mut StructAttrs) {
    let owner = dict
        .get(b"O")
        .ok()
        .and_then(|object| object.as_name().ok())
        .and_then(|name| std::str::from_utf8(name).ok())
        .unwrap_or("");
    if owner == "Table" {
        if let Ok(value) = dict.get(b"ColSpan").and_then(|object| object.as_i64()) {
            attrs.colspan = Some(value.max(1) as u32);
        }
        if let Ok(value) = dict.get(b"RowSpan").and_then(|object| object.as_i64()) {
            attrs.rowspan = Some(value.max(1) as u32);
        }
    }
    if owner == "List" {
        if let Ok(name) = dict
            .get(b"ListNumbering")
            .and_then(|object| object.as_name())
        {
            let numbering = std::str::from_utf8(name).unwrap_or("");
            attrs.ordered_list = matches!(
                numbering,
                "Ordered" | "Decimal" | "LowerAlpha" | "UpperAlpha" | "LowerRoman" | "UpperRoman"
            );
        }
    }
    if owner == "P" {
        if let Ok(level) = dict.get(b"Level").and_then(|object| object.as_i64()) {
            attrs.heading_level = Some(level.clamp(1, 6) as u8);
        }
    }
    if owner == "Link" {
        if let Ok(uri) = dict.get(b"URI").and_then(|object| object.as_str()) {
            attrs.uri = Some(pdf::decode_pdf_text(uri));
        }
    }
}

fn tagged_chapters(
    input: &[u8],
    structure: &StructNode,
    page_count: usize,
) -> Result<ChapterBundle, ConvertError> {
    let mut tagged_pages = pdf::extract_tagged_content(input)?;
    if tagged_pages.len() < page_count {
        tagged_pages.resize_with(page_count, Default::default);
    }
    let mut needs_fallback = HashSet::new();
    for (index, page) in tagged_pages.iter().enumerate().take(page_count) {
        if page.glyphs.is_empty() && page.images.is_empty() && page.actual_text.is_empty() {
            needs_fallback.insert(index);
        }
    }
    let mut fallback: HashMap<usize, PdfImage> = HashMap::new();
    if !needs_fallback.is_empty() {
        pdf::render_pages_with_dimensions(input, |index, _width, _height, image| {
            if needs_fallback.contains(&index) {
                if let Some(png) = html_pdf::encode_png(image) {
                    fallback.insert(
                        index,
                        PdfImage {
                            page: index,
                            top: 0.0,
                            left: 0.0,
                            cache_key: u128::MAX - index as u128,
                            png: Arc::new(png),
                        },
                    );
                }
            }
            Ok(())
        })?;
    }
    let mut all_images: Vec<PdfImage> = Vec::new();
    for page in &tagged_pages {
        for images in page.images.values() {
            all_images.extend(images.iter().cloned());
        }
    }
    for image in fallback.values() {
        all_images.push(image.clone());
    }
    let (image_hrefs, image_resources) = collect_image_resources(all_images.iter());
    let mut chapters = Vec::new();
    for index in 0..page_count {
        let context = TaggedRender {
            pages: &tagged_pages,
            image_hrefs: &image_hrefs,
            target_page: index,
        };
        let mut body = render_node(structure, &context, false);
        if body.trim().is_empty() {
            if let Some(image) = fallback.get(&index) {
                if let Some(href) = image_hrefs.get(&image.cache_key) {
                    body = format!(
                        "<figure><img src=\"{}\" alt=\"Page {}\"/></figure>\n",
                        escape_xml(href),
                        index + 1
                    );
                }
            }
        }
        if body.trim().is_empty() {
            continue;
        }
        let title = tagged_page_title(structure, &tagged_pages, index)
            .unwrap_or_else(|| format!("Page {}", index + 1));
        chapters.push(EpubChapterData {
            title,
            href: format!("chapter-{}.xhtml", chapters.len() + 1),
            body,
        });
    }
    Ok((chapters, image_resources))
}

struct TaggedRender<'a> {
    pages: &'a [TaggedPage],
    image_hrefs: &'a HashMap<u128, String>,
    target_page: usize,
}

fn render_node(node: &StructNode, context: &TaggedRender, inline: bool) -> String {
    let tag = node.tag.as_str();
    match tag {
        "Document" | "Part" | "Art" | "Sect" | "Div" | "TOC" | "Index" => {
            render_children(node, context, false)
        }
        "NonStruct" => render_children(node, context, inline),
        "P" => wrap_block("p", render_children(node, context, true)),
        "H1" | "H2" | "H3" | "H4" | "H5" | "H6" => {
            let level = tag.trim_start_matches('H');
            wrap_block(&format!("h{level}"), render_children(node, context, true))
        }
        "H" | "Title" => {
            let level = node.attrs.heading_level.unwrap_or(1);
            wrap_block(&format!("h{level}"), render_children(node, context, true))
        }
        "Table" => wrap_block("table", render_children(node, context, false)),
        "THead" => wrap_block("thead", render_children(node, context, false)),
        "TBody" => wrap_block("tbody", render_children(node, context, false)),
        "TFoot" => wrap_block("tfoot", render_children(node, context, false)),
        "TR" => wrap_block("tr", render_children(node, context, false)),
        "TH" | "TD" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                return String::new();
            }
            let mut attributes = String::new();
            if let Some(colspan) = node.attrs.colspan.filter(|value| *value > 1) {
                attributes.push_str(&format!(" colspan=\"{colspan}\""));
            }
            if let Some(rowspan) = node.attrs.rowspan.filter(|value| *value > 1) {
                attributes.push_str(&format!(" rowspan=\"{rowspan}\""));
            }
            let cell_tag = if tag == "TH" { "th" } else { "td" };
            format!("<{cell_tag}{attributes}>{content}</{cell_tag}>\n")
        }
        "L" => {
            let list_tag = if node.attrs.ordered_list { "ol" } else { "ul" };
            wrap_block(list_tag, render_children(node, context, false))
        }
        "LI" | "TOCI" => wrap_block("li", render_children(node, context, false)),
        "Lbl" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<span class=\"label\">{content}</span>")
            }
        }
        "LBody" => render_children(node, context, true),
        "Figure" => render_figure(node, context),
        "Caption" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<p class=\"caption\">{content}</p>\n")
            }
        }
        "BlockQuote" => wrap_block("blockquote", render_children(node, context, false)),
        "Code" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<code>{content}</code>")
            }
        }
        "Span" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<span>{content}</span>")
            }
        }
        "Link" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else if let Some(uri) = &node.attrs.uri {
                format!("<a href=\"{}\">{content}</a>", escape_xml(uri))
            } else {
                format!("<span>{content}</span>")
            }
        }
        "Quote" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<q>{content}</q>")
            }
        }
        "Reference" | "BibEntry" | "Annot" | "Form" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<span>{content}</span>")
            }
        }
        "Note" => wrap_block("aside", render_children(node, context, false)),
        "Formula" => {
            let content = render_children(node, context, true);
            if content.trim().is_empty() {
                String::new()
            } else {
                format!("<span class=\"formula\">{content}</span>")
            }
        }
        "Artifact" => String::new(),
        _ => render_children(node, context, inline),
    }
}

fn wrap_block(tag: &str, content: String) -> String {
    if content.trim().is_empty() {
        String::new()
    } else {
        format!("<{tag}>{content}</{tag}>\n")
    }
}

fn render_children(node: &StructNode, context: &TaggedRender, inline: bool) -> String {
    let mut parts = Vec::new();
    for child in &node.children {
        let rendered = match child {
            StructChild::Node(child) => render_node(child, context, inline),
            StructChild::Mcid { page, mcid } if *page == context.target_page => {
                render_mcid(*page, *mcid, context, inline, None)
            }
            _ => String::new(),
        };
        if !rendered.trim().is_empty() {
            parts.push(rendered);
        }
    }
    if inline {
        join_inline(parts)
    } else {
        parts.join("\n")
    }
}

fn join_inline(parts: Vec<String>) -> String {
    let mut out = String::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            let last = out.chars().last().unwrap_or(' ');
            let first = part.chars().next().unwrap_or(' ');
            let no_space = matches!(
                first,
                '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '”' | '’'
            ) || matches!(last, '(' | '[' | '{' | '“' | '‘');
            if !no_space && !out.ends_with(' ') && !part.starts_with(' ') {
                out.push(' ');
            }
        }
        out.push_str(part);
    }
    out
}

fn render_figure(node: &StructNode, context: &TaggedRender) -> String {
    let alt = node.alt.as_deref().unwrap_or("");
    let mut parts = Vec::new();
    for child in &node.children {
        let rendered = match child {
            StructChild::Node(child) => render_node(child, context, false),
            StructChild::Mcid { page, mcid } if *page == context.target_page => {
                render_mcid(*page, *mcid, context, false, Some(alt))
            }
            _ => String::new(),
        };
        if !rendered.trim().is_empty() {
            parts.push(rendered);
        }
    }
    if parts.is_empty() && !alt.is_empty() {
        return format!("<p>{}</p>\n", escape_xml(alt));
    }
    parts.join("\n")
}

fn render_mcid(
    page: usize,
    mcid: i32,
    context: &TaggedRender,
    inline: bool,
    alt: Option<&str>,
) -> String {
    let Some(tagged) = context.pages.get(page) else {
        return String::new();
    };
    let text = if let Some(actual) = tagged.actual_text.get(&mcid) {
        escape_xml(actual)
    } else {
        tagged_html(tagged.glyphs.get(&mcid))
    };
    let mut out = String::new();
    if !text.trim().is_empty() {
        if inline {
            out.push_str(&text);
        } else {
            out.push_str(&format!("<p>{text}</p>\n"));
        }
    }
    if let Some(images) = tagged.images.get(&mcid) {
        for image in images {
            if let Some(href) = context.image_hrefs.get(&image.cache_key) {
                let alt = alt.unwrap_or("");
                if inline {
                    out.push_str(&format!(
                        "<img src=\"{}\" alt=\"{}\"/>",
                        escape_xml(href),
                        escape_xml(alt)
                    ));
                } else {
                    out.push_str(&format!(
                        "<figure><img src=\"{}\" alt=\"{}\"/></figure>\n",
                        escape_xml(href),
                        escape_xml(alt)
                    ));
                }
            }
        }
    }
    out
}

fn tagged_lines(glyphs: &[TaggedGlyph]) -> Vec<Vec<&TaggedGlyph>> {
    let mut sorted: Vec<&TaggedGlyph> = glyphs.iter().collect();
    sorted.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let mut lines: Vec<Vec<&TaggedGlyph>> = Vec::new();
    for glyph in sorted {
        let same_line = lines
            .last()
            .and_then(|line| line.last())
            .is_some_and(|last| {
                (glyph.y - last.y).abs() <= last.font_size.max(glyph.font_size) * 0.5
            });
        if same_line {
            lines.last_mut().unwrap().push(glyph);
        } else {
            lines.push(vec![glyph]);
        }
    }
    lines
}

fn tagged_text(glyphs: Option<&Vec<TaggedGlyph>>) -> String {
    let Some(glyphs) = glyphs else {
        return String::new();
    };
    let mut out = String::new();
    for line in tagged_lines(glyphs) {
        let mut line_text = String::new();
        let mut last_end: Option<f64> = None;
        for glyph in line {
            if let Some(previous_end) = last_end {
                if glyph.x > previous_end + glyph.font_size * 0.1
                    && !line_text.ends_with(' ')
                    && !glyph.text.starts_with(char::is_whitespace)
                {
                    line_text.push(' ');
                }
            }
            line_text.push_str(&glyph.text);
            last_end = Some(glyph.x + glyph.advance);
        }
        let line_text = collapse_whitespace(&line_text);
        if !line_text.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&line_text);
        }
    }
    out
}

fn tagged_html(glyphs: Option<&Vec<TaggedGlyph>>) -> String {
    let Some(glyphs) = glyphs else {
        return String::new();
    };
    let mut out = String::new();
    for line in tagged_lines(glyphs) {
        let mut line_html = String::new();
        let mut last_end: Option<f64> = None;
        let mut current_color: Option<[u8; 4]> = None;
        let mut run = String::new();
        for glyph in line {
            let color = glyph.color.filter(|color| !is_default_color(*color));
            if color != current_color {
                flush_color_run(&mut run, current_color, &mut line_html);
                current_color = color;
            }
            if let Some(previous_end) = last_end {
                if glyph.x > previous_end + glyph.font_size * 0.1
                    && !run.ends_with(' ')
                    && !glyph.text.starts_with(char::is_whitespace)
                {
                    run.push(' ');
                }
            }
            run.push_str(&glyph.text);
            last_end = Some(glyph.x + glyph.advance);
        }
        flush_color_run(&mut run, current_color, &mut line_html);
        let line_html = collapse_whitespace(&line_html);
        if !line_html.is_empty() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&line_html);
        }
    }
    out
}

fn is_default_color(color: [u8; 4]) -> bool {
    let [red, green, blue, _] = color;
    (red < 64 && green < 64 && blue < 64) || (red == green && green == blue)
}

fn flush_color_run(run: &mut String, color: Option<[u8; 4]>, out: &mut String) {
    if run.is_empty() {
        return;
    }
    let escaped = escape_xml(run);
    if let Some([red, green, blue, _]) = color {
        out.push_str(&format!(
            "<span style=\"color:#{red:02x}{green:02x}{blue:02x}\">{escaped}</span>"
        ));
    } else {
        out.push_str(&escaped);
    }
    run.clear();
}

fn tagged_page_title(
    node: &StructNode,
    pages: &[TaggedPage],
    target_page: usize,
) -> Option<String> {
    if matches!(
        node.tag.as_str(),
        "H1" | "H2" | "H3" | "H4" | "H5" | "H6" | "H" | "Title"
    ) {
        let text = collect_node_text(node, pages, target_page);
        if !text.is_empty() {
            return Some(truncate_title(&text));
        }
    }
    for child in &node.children {
        if let StructChild::Node(child) = child {
            if let Some(title) = tagged_page_title(child, pages, target_page) {
                return Some(title);
            }
        }
    }
    None
}

fn collect_node_text(node: &StructNode, pages: &[TaggedPage], target_page: usize) -> String {
    let mut parts = Vec::new();
    for child in &node.children {
        match child {
            StructChild::Mcid { page, mcid } if *page == target_page => {
                if let Some(tagged) = pages.get(*page) {
                    let text = tagged
                        .actual_text
                        .get(mcid)
                        .cloned()
                        .unwrap_or_else(|| tagged_text(tagged.glyphs.get(mcid)));
                    if !text.is_empty() {
                        parts.push(text);
                    }
                }
            }
            StructChild::Node(child) => {
                let text = collect_node_text(child, pages, target_page);
                if !text.is_empty() {
                    parts.push(text);
                }
            }
            _ => {}
        }
    }
    parts.join(" ")
}

/// Converts an EPUB to a PDF through the shared HTML layout engine. Each
/// content document becomes a chapter; images are resolved from the manifest
/// and embedded as PDF image XObjects. The page size, orientation and margin
/// come from the PDF options.
pub(crate) fn epub_to_pdf(
    input_name: &str,
    input: &[u8],
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let epub = ebook::open_epub(input)?;
    let chapters = ebook::read_chapters(&epub)?;
    if chapters.is_empty() {
        return Err(ConvertError::EbookEmpty);
    }

    let mut images = BTreeMap::new();
    let mut body = String::new();
    let mut wrote_chapter = false;
    for chapter in &chapters {
        let dom = ebook::parse_html(&chapter.xhtml);
        let nodes = ebook::body_nodes(&dom);
        let text = ebook::text_nodes(&nodes);
        let (fragment, collector) = {
            let collector = RefCell::new(PdfImageCollector::new());
            let fragment = {
                let resolver =
                    |src: &str| collector.borrow_mut().resolve(&epub, &chapter.href, src);
                ebook::xhtml_fragment(&nodes, Some(&resolver))
            };
            (fragment, collector.into_inner())
        };
        let has_image = fragment.contains("<img");
        if text.trim().is_empty() && !has_image {
            continue;
        }
        images.extend(collector.images);
        if wrote_chapter {
            body.push_str("<div class=\"page-break\"></div>");
        }
        if ebook::heading_text(&nodes).is_none() && !chapter.title.trim().is_empty() {
            body.push_str("<h1>");
            body.push_str(&escape_xml(&chapter.title));
            body.push_str("</h1>");
        }
        body.push_str(&fragment);
        wrote_chapter = true;
    }
    if !wrote_chapter {
        return Err(ConvertError::EbookEmpty);
    }

    let title = ebook::epub_title(&epub).unwrap_or_else(|| ebook::title_from_name(input_name));
    let language = ebook::epub_language(&epub);
    let html = format!(
        "<!DOCTYPE html>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" lang=\"{}\"><head><title>{}</title><style>{}</style></head><body>{}</body></html>",
        escape_xml(&language),
        escape_xml(&title),
        PDF_CSS,
        body
    );
    if html.len() > MAX_HTML_BYTES {
        return Err(ConvertError::EbookPdf(
            "the book is too large to render as PDF".to_owned(),
        ));
    }
    let setup = page_setup(&options);
    let bytes = match render_html(&html, images, setup, &title) {
        Ok(bytes) => bytes,
        Err(RenderError::Failed(message)) => return Err(ConvertError::EbookPdf(message)),
        Err(RenderError::TooManyPages { pages, max }) => {
            return Err(ConvertError::PdfTooManyPages { pages, max });
        }
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Pdf.extension()),
        bytes,
    }])
}

struct PdfImageCollector {
    images: BTreeMap<String, Base64OrRaw>,
    count: usize,
}

impl PdfImageCollector {
    fn new() -> Self {
        Self {
            images: BTreeMap::new(),
            count: 0,
        }
    }

    fn resolve(&mut self, epub: &Epub, chapter_href: &str, src: &str) -> Option<ResolvedImage> {
        let src = src.trim();
        if src.is_empty()
            || src.starts_with("data:")
            || src.starts_with("http:")
            || src.starts_with("https:")
            || self.count >= MAX_IMAGES
        {
            return None;
        }
        let directory = chapter_href
            .rsplit_once('/')
            .map(|(directory, _)| directory)
            .unwrap_or("");
        let resolved = ebook::resolve_href(directory, src);
        let entry = epub.manifest().by_href(&format!("/{resolved}"))?;
        let bytes = entry.read_bytes().ok()?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return None;
        }
        let (data, natural) = html_pdf::prepare_image(&bytes)?;
        let (width, height) = natural.unwrap_or((120.0, 90.0));
        if !(width.is_finite() && height.is_finite()) || width <= 0.0 || height <= 0.0 {
            return None;
        }
        let key = format!("img{}", self.count);
        self.count += 1;
        self.images.insert(key.clone(), Base64OrRaw::Raw(data));
        Some(ResolvedImage {
            src: key,
            width: Some(width),
            height: Some(height),
        })
    }
}

struct PageContent {
    lines: Vec<TextLine>,
    images: Vec<PdfImage>,
}

struct TextLine {
    top: f64,
    font_size: f64,
    text: String,
}

struct TextCollector {
    lines: Vec<TextLine>,
    current: String,
    current_y: f64,
    current_font_size: f64,
    flip: Transform,
    last_y: f64,
    last_end: f64,
    first_char: bool,
}

impl TextCollector {
    fn new() -> Self {
        Self {
            lines: Vec::new(),
            current: String::new(),
            current_y: 0.0,
            current_font_size: 0.0,
            flip: Transform::identity(),
            last_y: 0.0,
            last_end: 0.0,
            first_char: true,
        }
    }

    fn flush_line(&mut self) {
        let text = collapse_whitespace(&self.current);
        if !text.is_empty() {
            self.lines.push(TextLine {
                top: self.current_y - self.current_font_size,
                font_size: self.current_font_size,
                text,
            });
        }
        self.current.clear();
        self.current_font_size = 0.0;
    }

    fn finish(mut self) -> Vec<TextLine> {
        self.flush_line();
        self.lines
    }
}

impl OutputDev for TextCollector {
    fn begin_page(
        &mut self,
        _page_num: u32,
        media_box: &MediaBox,
        _art_box: Option<(f64, f64, f64, f64)>,
    ) -> Result<(), OutputError> {
        self.flip = Transform::row_major(1., 0., 0., -1., 0., media_box.ury - media_box.lly);
        self.lines.clear();
        self.current.clear();
        self.current_font_size = 0.0;
        self.last_y = 0.0;
        self.last_end = 0.0;
        self.first_char = true;
        Ok(())
    }

    fn end_page(&mut self) -> Result<(), OutputError> {
        self.flush_line();
        Ok(())
    }

    fn output_character(
        &mut self,
        trm: &Transform,
        width: f64,
        _spacing: f64,
        font_size: f64,
        character: &str,
    ) -> Result<(), OutputError> {
        if character.is_empty() {
            return Ok(());
        }
        let position = trm.post_transform(&self.flip);
        let sx = (trm.m11 * trm.m11 + trm.m12 * trm.m12).sqrt();
        let sy = (trm.m21 * trm.m21 + trm.m22 * trm.m22).sqrt();
        let transformed = (font_size * (sx * sy).sqrt()).abs();
        let font_size = if transformed.is_finite() && transformed > 0.0 {
            transformed
        } else {
            font_size.abs().max(1.0)
        };
        let x = position.m31;
        let y = position.m32;
        if !x.is_finite() || !y.is_finite() {
            return Ok(());
        }
        let advance = width * font_size;
        if self.first_char {
            let new_line = self.current.is_empty()
                || (y - self.last_y).abs() > font_size * 1.3
                || (x < self.last_end && (y - self.last_y).abs() > font_size * 0.5);
            if new_line {
                self.flush_line();
                self.current_y = y;
                self.current_font_size = font_size;
            } else {
                if x > self.last_end + font_size * 0.1
                    && !self.current.ends_with(' ')
                    && !character.starts_with(char::is_whitespace)
                {
                    self.current.push(' ');
                }
                self.current_font_size = self.current_font_size.max(font_size);
            }
            self.first_char = false;
        }
        self.current.push_str(character);
        self.current_font_size = self.current_font_size.max(font_size);
        self.last_y = y;
        self.last_end = x + advance;
        Ok(())
    }

    fn begin_word(&mut self) -> Result<(), OutputError> {
        self.first_char = true;
        Ok(())
    }

    fn end_word(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    fn end_line(&mut self) -> Result<(), OutputError> {
        Ok(())
    }
}

fn extract_text_pages(input: &[u8]) -> Result<Vec<Vec<TextLine>>, ConvertError> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let document = pdf_extract::Document::load_mem(input)
            .map_err(|error| ConvertError::Pdf(error.to_string()))?;
        if document.is_encrypted() {
            return Err(ConvertError::PdfEncrypted);
        }
        let pages = document.get_pages();
        let mut out = Vec::with_capacity(pages.len());
        for page_number in pages.keys().copied() {
            let mut collector = TextCollector::new();
            pdf_extract::output_doc_page(&document, &mut collector, page_number)
                .map_err(|error| ConvertError::Pdf(error.to_string()))?;
            out.push(collector.finish());
        }
        Ok(out)
    }));
    match result {
        Ok(result) => result,
        Err(_) => Err(ConvertError::Pdf(
            "the PDF parser stopped on a malformed document".to_owned(),
        )),
    }
}

fn collapse_whitespace(text: &str) -> String {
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
    out
}

fn median_font_size(pages: &[PageContent]) -> f64 {
    let mut sizes: Vec<f64> = pages
        .iter()
        .flat_map(|page| page.lines.iter().map(|line| line.font_size))
        .filter(|size| size.is_finite() && *size > 0.0)
        .collect();
    if sizes.is_empty() {
        return 0.0;
    }
    sizes.sort_by(f64::total_cmp);
    sizes[sizes.len() / 2]
}

fn heading_level(font_size: f64, body_size: f64) -> Option<u8> {
    if body_size <= 0.0 {
        return None;
    }
    let ratio = font_size / body_size;
    if ratio >= 1.55 {
        Some(1)
    } else if ratio >= 1.25 {
        Some(2)
    } else if ratio >= 1.12 {
        Some(3)
    } else {
        None
    }
}

fn page_title(page: &PageContent, body_size: f64, page_number: usize) -> String {
    page.lines
        .iter()
        .find(|line| heading_level(line.font_size, body_size).is_some())
        .map(|line| truncate_title(&line.text))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| format!("Page {page_number}"))
}

fn truncate_title(text: &str) -> String {
    let text = collapse_whitespace(text);
    let mut title: String = text.chars().take(120).collect();
    if text.chars().count() > 120 {
        title.push_str("...");
    }
    title
}

fn page_html(
    page: &PageContent,
    body_size: f64,
    page_number: usize,
    image_hrefs: &HashMap<u128, String>,
) -> String {
    let mut images: Vec<&PdfImage> = page.images.iter().collect();
    images.sort_by(|a, b| a.top.total_cmp(&b.top).then(a.left.total_cmp(&b.left)));
    let mut blocks: Vec<Block<'_>> = Vec::new();
    let mut image_index = 0;
    for line in &page.lines {
        while image_index < images.len() && images[image_index].top <= line.top {
            blocks.push(Block::Image(images[image_index]));
            image_index += 1;
        }
        blocks.push(Block::Text(line));
    }
    while image_index < images.len() {
        blocks.push(Block::Image(images[image_index]));
        image_index += 1;
    }

    let mut body = String::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut last_top: Option<f64> = None;
    let mut last_font_size = 0.0_f64;
    for block in blocks {
        match block {
            Block::Text(line) => {
                if let Some(level) = heading_level(line.font_size, body_size) {
                    flush_paragraph(&mut paragraph, &mut body);
                    body.push_str(&format!(
                        "<h{level}>{}</h{level}>\n",
                        escape_xml(&line.text)
                    ));
                    last_top = None;
                    last_font_size = 0.0;
                    continue;
                }
                let ratio = if last_font_size > 0.0 {
                    line.font_size / last_font_size
                } else {
                    1.0
                };
                let same_paragraph = last_top.is_some_and(|top| {
                    line.top - top <= last_font_size.max(line.font_size) * 1.7
                        && (0.8..=1.25).contains(&ratio)
                });
                if !same_paragraph {
                    flush_paragraph(&mut paragraph, &mut body);
                }
                paragraph.push(escape_xml(&line.text));
                last_top = Some(line.top);
                last_font_size = line.font_size;
            }
            Block::Image(image) => {
                flush_paragraph(&mut paragraph, &mut body);
                last_top = None;
                last_font_size = 0.0;
                if let Some(href) = image_hrefs.get(&image.cache_key) {
                    body.push_str(&format!(
                        "<figure><img src=\"{}\" alt=\"Image from page {page_number}\"/></figure>\n",
                        escape_xml(href)
                    ));
                }
            }
        }
    }
    flush_paragraph(&mut paragraph, &mut body);
    body
}

enum Block<'a> {
    Text(&'a TextLine),
    Image(&'a PdfImage),
}

fn flush_paragraph(paragraph: &mut Vec<String>, body: &mut String) {
    if paragraph.is_empty() {
        return;
    }
    body.push_str("<p>");
    body.push_str(&paragraph.join(" "));
    body.push_str("</p>\n");
    paragraph.clear();
}

struct EpubChapterData {
    title: String,
    href: String,
    body: String,
}

fn contents_chapter(chapters: &[EpubChapterData]) -> EpubChapterData {
    let mut body = String::from("<h1>Contents</h1>\n<ul>\n");
    for chapter in chapters {
        body.push_str("<li><a href=\"");
        body.push_str(&escape_xml(&chapter.href));
        body.push_str("\">");
        body.push_str(&escape_xml(&chapter.title));
        body.push_str("</a></li>\n");
    }
    body.push_str("</ul>\n");
    EpubChapterData {
        title: "Contents".to_owned(),
        href: "contents.xhtml".to_owned(),
        body,
    }
}

fn chapter_xhtml(title: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\">\n<head><title>{}</title><meta charset=\"utf-8\"/><link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head>\n<body>\n{}\n</body>\n</html>\n",
        escape_xml(title),
        body
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{convert_bytes, convert_bytes_with_options};
    use crate::document::{extract_pdf_text, PdfOrientation, PdfPageSize};
    use crate::ebook::is_epub_container;
    use crate::pdf::page_count;
    use crate::test_support::{
        encrypted_pdf_fixture, epub2_with_bodies, epub3_fixture, epub_with_encryption,
        epub_with_image,
    };
    use std::io::{Cursor, Read};
    use std::path::{Path, PathBuf};

    fn fixture(name: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join(name);
        std::fs::read(path).unwrap()
    }

    fn epub_text(bytes: &[u8]) -> String {
        let converted = convert_bytes("book.epub", bytes, OutputFormat::Text).unwrap();
        String::from_utf8(converted[0].bytes.clone()).unwrap()
    }

    fn epub_html(bytes: &[u8]) -> String {
        let converted = convert_bytes("book.epub", bytes, OutputFormat::Html).unwrap();
        String::from_utf8(converted[0].bytes.clone()).unwrap()
    }

    fn zip_entry(bytes: &[u8], name: &str) -> Option<Vec<u8>> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).ok()?;
        let mut entry = archive.by_name(name).ok()?;
        let mut out = Vec::new();
        entry.read_to_end(&mut out).ok()?;
        Some(out)
    }

    fn decompressed_streams(pdf: &[u8]) -> Vec<Vec<u8>> {
        let mut streams = Vec::new();
        let mut rest = pdf;
        while let Some(pos) = rest.windows(7).position(|window| window == b"stream\n") {
            let after = &rest[pos + 7..];
            let Some(end) = after
                .windows(10)
                .position(|window| window == b"\nendstream")
            else {
                break;
            };
            let data = &after[..end];
            let mut decoded = Vec::new();
            if flate2::read::ZlibDecoder::new(data)
                .read_to_end(&mut decoded)
                .is_ok()
            {
                streams.push(decoded);
            } else {
                streams.push(data.to_vec());
            }
            rest = &after[end + 10..];
        }
        streams
    }

    fn draws_image(pdf: &[u8], key: &str) -> bool {
        let needle = format!("/HtmlImg_{key} Do");
        decompressed_streams(pdf).iter().any(|stream| {
            stream
                .windows(needle.len())
                .any(|window| window == needle.as_bytes())
        })
    }

    fn vector_only_pdf() -> Vec<u8> {
        use pdf_writer::{Content, Pdf, Rect, Ref};
        let mut pdf = Pdf::new();
        let catalog_id = Ref::new(1);
        let pages_id = Ref::new(2);
        pdf.catalog(catalog_id).pages(pages_id);
        let page_id = Ref::new(3);
        let content_id = Ref::new(4);
        pdf.pages(pages_id).kids([page_id]).count(1);
        let mut content = Content::new();
        content.set_fill_color([0.0, 0.0, 0.0]);
        content.rect(20.0, 20.0, 40.0, 40.0);
        content.fill_nonzero();
        let content = content.finish();
        {
            let mut page = pdf.page(page_id);
            page.parent(pages_id)
                .media_box(Rect::new(0.0, 0.0, 200.0, 100.0))
                .contents(content_id);
        }
        pdf.stream(content_id, &content);
        pdf.finish()
    }

    #[test]
    fn pdf_to_epub_reflows_text_and_optional_toc() {
        let pdf = fixture("sample-chrome.pdf");
        let epub = convert_bytes("report.pdf", &pdf, OutputFormat::Epub).unwrap();
        assert_eq!(epub[0].name, PathBuf::from("report.epub"));
        assert!(is_epub_container(&epub[0].bytes));

        let reader = Epub::read(Cursor::new(epub[0].bytes.clone())).unwrap();
        assert!(!reader.spine().is_empty());
        let text = epub_text(&epub[0].bytes);
        assert!(text.contains("Rasterisation fixture"), "{text}");
        assert!(text.contains("quick brown fox"), "{text}");
        assert!(text.contains("PNG"), "{text}");
        assert!(!text.contains("Contents"), "{text}");

        let html = epub_html(&epub[0].bytes);
        assert!(html.contains("<h1>"), "{html}");
        assert!(html.contains("<p>"), "{html}");
        assert!(html.contains("<table>"), "{html}");
        assert!(html.contains("<th>Format</th>"), "{html}");
        assert!(html.contains("<td>PNG</td>"), "{html}");
        assert!(html.contains("<td>image crate</td>"), "{html}");
        assert!(!html.contains("<p>Format Encoder Lossless"), "{html}");

        let with_toc = convert_bytes_with_options(
            "report.pdf",
            &pdf,
            OutputFormat::Epub,
            ConversionOptions {
                epub_toc: true,
                ..Default::default()
            },
        )
        .unwrap();
        let toc_reader = Epub::read(Cursor::new(with_toc[0].bytes.clone())).unwrap();
        assert_eq!(toc_reader.spine().len(), reader.spine().len() + 1);
        let toc_text = epub_text(&with_toc[0].bytes);
        assert!(toc_text.contains("Contents"), "{toc_text}");
    }

    #[test]
    fn pdf_to_epub_embeds_images_and_falls_back_for_vector_pages() {
        let image_pdf = fixture("sample-image.pdf");
        let epub = convert_bytes("photo.pdf", &image_pdf, OutputFormat::Epub).unwrap();
        assert!(is_epub_container(&epub[0].bytes));
        let png = zip_entry(&epub[0].bytes, "OEBPS/images/img0.png")
            .expect("the PDF image should be embedded in the EPUB");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let chapter = zip_entry(&epub[0].bytes, "OEBPS/chapter-1.xhtml").unwrap();
        let chapter = String::from_utf8(chapter).unwrap();
        assert!(chapter.contains("images/img0.png"), "{chapter}");

        let vector = vector_only_pdf();
        let epub = convert_bytes("vector.pdf", &vector, OutputFormat::Epub).unwrap();
        let png = zip_entry(&epub[0].bytes, "OEBPS/images/img0.png")
            .expect("a page with no text or image should fall back to a page image");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn pdf_to_epub_refuses_an_encrypted_pdf() {
        let error =
            convert_bytes("secret.pdf", &encrypted_pdf_fixture(), OutputFormat::Epub).unwrap_err();
        assert!(matches!(error, ConvertError::PdfEncrypted), "{error}");
    }

    #[test]
    fn epub_to_pdf_renders_chapters_and_images() {
        let pdf = convert_bytes("book.epub", &epub3_fixture(), OutputFormat::Pdf).unwrap();
        assert_eq!(pdf[0].name, PathBuf::from("book.pdf"));
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));
        assert!(page_count(&pdf[0].bytes).unwrap() >= 1);
        let text = extract_pdf_text(&pdf[0].bytes).unwrap();
        assert!(text.contains("A quiet beginning"), "{text}");
        assert!(text.contains("The second chapter"), "{text}");

        let image_pdf = convert_bytes("comic.epub", &epub_with_image(), OutputFormat::Pdf).unwrap();
        let text = extract_pdf_text(&image_pdf[0].bytes).unwrap();
        assert!(text.contains("A picture follows."), "{text}");
        assert!(
            draws_image(&image_pdf[0].bytes, "img0"),
            "the EPUB image should be drawn on a PDF page"
        );
    }

    #[test]
    fn epub_to_pdf_honors_page_size_orientation_and_margin() {
        let pdf = convert_bytes_with_options(
            "book.epub",
            &epub3_fixture(),
            OutputFormat::Pdf,
            ConversionOptions {
                pdf_page_size: PdfPageSize::Letter,
                pdf_orientation: PdfOrientation::Landscape,
                pdf_margin: 36,
                ..Default::default()
            },
        )
        .unwrap();
        let mut dimensions = Vec::new();
        crate::pdf::render_pages_with_dimensions(&pdf[0].bytes, |_, width, height, _| {
            dimensions.push((width, height));
            Ok(())
        })
        .unwrap();
        assert!((dimensions[0].0 - 792.0).abs() < 0.01);
        assert!((dimensions[0].1 - 612.0).abs() < 0.01);
    }

    #[test]
    fn epub_to_pdf_refuses_drm_corrupt_and_empty_books() {
        let drm = epub_with_encryption(
            "<EncryptionMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#aes128-cbc\"/>",
            false,
        );
        let error = convert_bytes("book.epub", &drm, OutputFormat::Pdf).unwrap_err();
        assert!(matches!(error, ConvertError::EbookDrm { .. }), "{error}");

        let corrupt = convert_bytes("book.epub", b"not a zip", OutputFormat::Pdf).unwrap_err();
        assert!(
            matches!(corrupt, ConvertError::EbookCorrupt { .. }),
            "{corrupt}"
        );

        let empty = epub2_with_bodies(&["<p></p>"]);
        let error = convert_bytes("book.epub", &empty, OutputFormat::Pdf).unwrap_err();
        assert!(matches!(error, ConvertError::EbookEmpty), "{error}");
    }

    #[test]
    fn epub_to_pdf_accepts_unclosed_html() {
        let epub = epub2_with_bodies(&["<p>Unclosed <b>bold"]);
        let pdf = convert_bytes("book.epub", &epub, OutputFormat::Pdf).unwrap();
        let text = extract_pdf_text(&pdf[0].bytes).unwrap();
        assert!(text.contains("Unclosed bold"), "{text}");
    }

    #[test]
    fn txt_to_epub_adds_a_contents_page_when_requested() {
        let epub = convert_bytes_with_options(
            "notes.txt",
            b"One.\n\nTwo.\n",
            OutputFormat::Epub,
            ConversionOptions {
                epub_toc: true,
                ..Default::default()
            },
        )
        .unwrap();
        let reader = Epub::read(Cursor::new(epub[0].bytes.clone())).unwrap();
        assert_eq!(reader.spine().len(), 2);
        let text = epub_text(&epub[0].bytes);
        assert!(text.contains("Contents"), "{text}");
    }
}

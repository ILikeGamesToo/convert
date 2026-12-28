// SPDX-License-Identifier: GPL-2.0-or-later

//! Generic DOCX writer for text, markup, office data and images.
//!
//! The PDF page-image writer in `office_write.rs` turns each PDF page into a
//! picture. This module writes a normal WordprocessingML document instead:
//! headings, paragraphs, list items, tables and inline PNG images, assembled
//! with `zip` and `quick-xml` and no office suite.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::office::{self, OfficeKind};
use crate::options::ConversionOptions;
use crate::shared::{
    is_data_extension, is_epub_extension, is_html_extension, is_image_input_extension,
    is_markdown_extension, output_name, unsupported,
};
use crate::text::decode_text;
use html5ever::{parse_document, tendril::TendrilSink, ParseOpts};
use markup5ever_rcdom::{Handle, NodeData, RcDom};
use std::io::{Cursor, Write};

const EMU_PER_PIXEL: u64 = 9_525;
const MAX_IMAGE_WIDTH_EMU: u64 = 5_943_600;
const MAX_IMAGE_HEIGHT_EMU: u64 = 8_229_600;

#[derive(Clone, Debug)]
enum Block {
    Heading(u8, String),
    Paragraph(String),
    ListItem(String),
    Table(Vec<Vec<String>>),
    Image {
        png: Vec<u8>,
        width: u32,
        height: u32,
    },
}

fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            character if (character as u32) < 0x20 && !matches!(character, '\t' | '\n' | '\r') => {}
            character => out.push(character),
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
                if let NodeData::Element { name, .. } = &child.data {
                    if name.local.to_string().eq_ignore_ascii_case("br") {
                        text.push('\n');
                        continue;
                    }
                }
                text.push_str(&node_text(child));
            }
            text
        }
        _ => String::new(),
    }
}

fn collapsed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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

fn walk_blocks(node: &Handle, blocks: &mut Vec<Block>) {
    match &node.data {
        NodeData::Element { name, .. } => {
            let local = name.local.to_string().to_ascii_lowercase();
            match local.as_str() {
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                    let level = local[1..].parse::<u8>().unwrap_or(1);
                    let text = collapsed(&node_text(node));
                    if !text.is_empty() {
                        blocks.push(Block::Heading(level, text));
                    }
                    return;
                }
                "p" | "pre" => {
                    let text = collapsed(&node_text(node));
                    if !text.is_empty() {
                        blocks.push(Block::Paragraph(text));
                    }
                    return;
                }
                "li" => {
                    let text = collapsed(&node_text(node));
                    if !text.is_empty() {
                        blocks.push(Block::ListItem(text));
                    }
                    return;
                }
                "table" => {
                    let mut rows = Vec::new();
                    collect_table_rows(node, &mut rows);
                    if !rows.is_empty() {
                        blocks.push(Block::Table(rows));
                    }
                    return;
                }
                "script" | "style" | "head" | "title" => return,
                _ => {}
            }
        }
        NodeData::Text { contents } => {
            let text = collapsed(&contents.borrow());
            if !text.is_empty() {
                blocks.push(Block::Paragraph(text));
            }
            return;
        }
        _ => {}
    }
    for child in node.children.borrow().iter() {
        walk_blocks(child, blocks);
    }
}

fn blocks_from_html(html: &str) -> Vec<Block> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(html);
    let mut blocks = Vec::new();
    walk_blocks(&dom.document, &mut blocks);
    blocks
}

fn markdown_to_html(markdown: &str) -> String {
    let options = pulldown_cmark::Options::ENABLE_TABLES
        | pulldown_cmark::Options::ENABLE_FOOTNOTES
        | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
        | pulldown_cmark::Options::ENABLE_TASKLISTS;
    let parser = pulldown_cmark::Parser::new_ext(markdown, options);
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, parser);
    html
}

fn blocks_from_text(text: &str) -> Vec<Block> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| Block::Paragraph(line.to_owned()))
        .collect()
}

fn blocks_from_office(kind: OfficeKind, input: &[u8]) -> Result<Vec<Block>, ConvertError> {
    match kind {
        OfficeKind::Xlsx | OfficeKind::Xls | OfficeKind::Ods => {
            let sheets = office::read_workbook(kind, input)?;
            let mut blocks = Vec::new();
            for sheet in sheets {
                blocks.push(Block::Heading(2, sheet.name));
                let rows: Vec<Vec<String>> = sheet
                    .rows
                    .iter()
                    .map(|row| row.iter().map(office::cell_text).collect())
                    .filter(|row: &Vec<String>| row.iter().any(|cell| !cell.is_empty()))
                    .collect();
                if !rows.is_empty() {
                    blocks.push(Block::Table(rows));
                }
            }
            Ok(blocks)
        }
        OfficeKind::Docx | OfficeKind::Pptx | OfficeKind::Odt | OfficeKind::Odp => {
            let markdown = office::convert("document", input, kind, OutputFormat::Markdown)?;
            Ok(blocks_from_html(&markdown_to_html(
                &String::from_utf8_lossy(&markdown[0].bytes),
            )))
        }
    }
}

fn blocks_from_image(input: &[u8], options: ConversionOptions) -> Result<Vec<Block>, ConvertError> {
    let image = crate::images::load_image(input, options)?;
    let width = image.width();
    let height = image.height();
    let mut png = Vec::new();
    image.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    Ok(vec![Block::Image { png, width, height }])
}

fn image_extent(width: u32, height: u32) -> (u64, u64) {
    let natural_width = u64::from(width.max(1)) * EMU_PER_PIXEL;
    let natural_height = u64::from(height.max(1)) * EMU_PER_PIXEL;
    let scale = (MAX_IMAGE_WIDTH_EMU as f64 / natural_width as f64)
        .min(MAX_IMAGE_HEIGHT_EMU as f64 / natural_height as f64)
        .min(1.0);
    (
        ((natural_width as f64 * scale).round() as u64).max(1),
        ((natural_height as f64 * scale).round() as u64).max(1),
    )
}

fn paragraph(text: &str, style: Option<&str>, indent: bool) -> String {
    let mut xml = String::from("<w:p>");
    if style.is_some() || indent {
        xml.push_str("<w:pPr>");
        if let Some(style) = style {
            xml.push_str(&format!("<w:pStyle w:val=\"{style}\"/>"));
        }
        if indent {
            xml.push_str("<w:ind w:left=\"720\"/>");
        }
        xml.push_str("</w:pPr>");
    }
    xml.push_str(&format!(
        "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
        escape_xml(text)
    ));
    xml
}

fn table(rows: &[Vec<String>]) -> String {
    let mut xml = String::from(
        "<w:tbl><w:tblPr><w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblBorders>\
         <w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"666666\"/>\
         <w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"666666\"/>\
         <w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"666666\"/>\
         <w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"666666\"/>\
         <w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"666666\"/>\
         <w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"666666\"/>\
         </w:tblBorders></w:tblPr>",
    );
    for row in rows {
        xml.push_str("<w:tr>");
        for cell in row {
            xml.push_str("<w:tc><w:tcPr><w:tcW w:w=\"0\" w:type=\"auto\"/></w:tcPr>");
            xml.push_str(&paragraph(cell, None, false));
            xml.push_str("</w:tc>");
        }
        xml.push_str("</w:tr>");
    }
    xml.push_str("</w:tbl>");
    xml
}

fn image_paragraph(relationship_id: &str, index: usize, width: u32, height: u32) -> String {
    let (cx, cy) = image_extent(width, height);
    format!(
        "<w:p><w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
         <wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{id}\" name=\"Picture {id}\"/>\
         <a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\">\
         <a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
         <pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
         <pic:nvPicPr><pic:cNvPr id=\"0\" name=\"image{index}.png\"/><pic:cNvPicPr/></pic:nvPicPr>\
         <pic:blipFill><a:blip r:embed=\"{relationship_id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
         <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm>\
         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>\
         </a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
        id = index + 1
    )
}

fn document_xml(blocks: &[Block]) -> (String, Vec<Vec<u8>>) {
    let mut body = String::new();
    let mut images = Vec::new();
    for block in blocks {
        match block {
            Block::Heading(level, text) => {
                body.push_str(&paragraph(
                    text,
                    Some(&format!("Heading{}", level.clamp(&1, &6))),
                    false,
                ));
            }
            Block::Paragraph(text) => body.push_str(&paragraph(text, None, false)),
            Block::ListItem(text) => body.push_str(&paragraph(&format!("• {text}"), None, true)),
            Block::Table(rows) => body.push_str(&table(rows)),
            Block::Image { png, width, height } => {
                let index = images.len();
                images.push(png.clone());
                let relationship_id = format!("rId{}", index + 2);
                body.push_str(&image_paragraph(&relationship_id, index, *width, *height));
            }
        }
    }
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
         xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
         xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
         xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
         <w:body>{body}<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/>\
         <w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\"/></w:sectPr>\
         </w:body></w:document>"
    );
    (xml, images)
}

fn content_types() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
     <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
     <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
     <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
     <Default Extension=\"png\" ContentType=\"image/png\"/>\
     <Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
     <Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
     </Types>"
}

fn root_relationships() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
     <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
     <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
     </Relationships>"
}

fn document_relationships(image_count: usize) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
         <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
    );
    for index in 0..image_count {
        xml.push_str(&format!(
            "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"media/image{}.png\"/>",
            index + 2,
            index + 1
        ));
    }
    xml.push_str("</Relationships>");
    xml
}

fn styles_xml() -> &'static str {
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\
     <w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
     <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>\
     <w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:outlineLvl w:val=\"0\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"40\"/></w:rPr></w:style>\
     <w:style w:type=\"paragraph\" w:styleId=\"Heading2\"><w:name w:val=\"heading 2\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:outlineLvl w:val=\"1\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"32\"/></w:rPr></w:style>\
     <w:style w:type=\"paragraph\" w:styleId=\"Heading3\"><w:name w:val=\"heading 3\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:outlineLvl w:val=\"2\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"26\"/></w:rPr></w:style>\
     <w:style w:type=\"paragraph\" w:styleId=\"Heading4\"><w:name w:val=\"heading 4\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:outlineLvl w:val=\"3\"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>\
     <w:style w:type=\"paragraph\" w:styleId=\"Heading5\"><w:name w:val=\"heading 5\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:outlineLvl w:val=\"4\"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>\
     <w:style w:type=\"paragraph\" w:styleId=\"Heading6\"><w:name w:val=\"heading 6\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:outlineLvl w:val=\"5\"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>\
     </w:styles>"
}

fn write_docx(blocks: &[Block]) -> Result<Vec<u8>, ConvertError> {
    let (document, images) = document_xml(blocks);
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("[Content_Types].xml", options)?;
    archive.write_all(content_types().as_bytes())?;
    archive.start_file("_rels/.rels", options)?;
    archive.write_all(root_relationships().as_bytes())?;
    archive.start_file("word/document.xml", options)?;
    archive.write_all(document.as_bytes())?;
    archive.start_file("word/_rels/document.xml.rels", options)?;
    archive.write_all(document_relationships(images.len()).as_bytes())?;
    archive.start_file("word/styles.xml", options)?;
    archive.write_all(styles_xml().as_bytes())?;
    for (index, png) in images.iter().enumerate() {
        archive.start_file(format!("word/media/image{}.png", index + 1), options)?;
        archive.write_all(png)?;
    }
    Ok(archive.finish()?.into_inner())
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let blocks = if is_image_input_extension(extension) {
        blocks_from_image(input, options)?
    } else if let Some(kind) = office::detect(input_name, input)? {
        blocks_from_office(kind, input)?
    } else if is_epub_extension(extension) || crate::ebook::is_epub_container(input) {
        let html = crate::ebook::convert_epub(input_name, input, OutputFormat::Html)?;
        blocks_from_html(&String::from_utf8_lossy(&html[0].bytes))
    } else if is_html_extension(extension) {
        blocks_from_html(&decode_text(input)?)
    } else if is_markdown_extension(extension) {
        blocks_from_html(&markdown_to_html(&decode_text(input)?))
    } else if is_data_extension(extension) {
        if extension == "txt" {
            blocks_from_text(&decode_text(input)?)
        } else {
            blocks_from_html(&crate::xlsx_write::data_html(extension, input)?)
        }
    } else {
        return Err(unsupported(extension, OutputFormat::Docx));
    };
    if blocks.is_empty() {
        return Err(ConvertError::OfficeEmptyBody { format: "DOCX" });
    }
    let bytes = write_docx(&blocks)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, OutputFormat::Docx.extension()),
        bytes,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;

    fn read_part(bytes: &[u8], name: &str) -> String {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut archive.by_name(name).unwrap(), &mut text).unwrap();
        text
    }

    #[test]
    fn images_become_a_docx_with_an_inline_picture() {
        let png = {
            let image = image::RgbImage::from_pixel(4, 3, image::Rgb([200, 100, 50]));
            let mut bytes = Vec::new();
            image::DynamicImage::ImageRgb8(image)
                .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
                .unwrap();
            bytes
        };
        let files = convert_bytes("photo.png", &png, OutputFormat::Docx).unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("photo.docx"));
        let document = read_part(&files[0].bytes, "word/document.xml");
        assert!(document.contains("<w:drawing>"), "{document}");
        assert!(document.contains("r:embed=\"rId2\""), "{document}");
        let mut archive = zip::ZipArchive::new(Cursor::new(&files[0].bytes)).unwrap();
        assert!(archive.by_name("word/media/image1.png").is_ok());
    }

    #[test]
    fn markup_and_text_become_a_docx() {
        let html = b"<html><body><h1>Title</h1><p>Hello</p><ul><li>One</li></ul><table><tr><td>A</td><td>B</td></tr></table></body></html>";
        let files = convert_bytes("page.html", html, OutputFormat::Docx).unwrap();
        let document = read_part(&files[0].bytes, "word/document.xml");
        assert!(document.contains("Heading1"), "{document}");
        assert!(document.contains("Title"), "{document}");
        assert!(document.contains("Hello"), "{document}");
        assert!(document.contains("• One"), "{document}");
        assert!(document.contains("<w:tbl>"), "{document}");

        let files =
            convert_bytes("note.txt", b"first line\nsecond line\n", OutputFormat::Docx).unwrap();
        let document = read_part(&files[0].bytes, "word/document.xml");
        assert!(document.contains("first line"), "{document}");
        assert!(document.contains("second line"), "{document}");
    }

    #[test]
    fn office_and_epub_become_a_docx() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-office.docx");
        let input = std::fs::read(path).unwrap();
        let files = convert_bytes("report.docx", &input, OutputFormat::Docx).unwrap();
        let document = read_part(&files[0].bytes, "word/document.xml");
        assert!(document.contains("Quarterly report"), "{document}");
        assert!(document.contains("<w:tbl>"), "{document}");

        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-office.xlsx");
        let input = std::fs::read(path).unwrap();
        let files = convert_bytes("book.xlsx", &input, OutputFormat::Docx).unwrap();
        let document = read_part(&files[0].bytes, "word/document.xml");
        assert!(document.contains("<w:tbl>"), "{document}");

        let epub = crate::ebook::convert_to_epub(
            "notes.md",
            b"# Chapter\n\nHello from EPUB.\n",
            "md",
            ConversionOptions::default(),
        )
        .unwrap();
        let files = convert_bytes("notes.epub", &epub[0].bytes, OutputFormat::Docx).unwrap();
        let document = read_part(&files[0].bytes, "word/document.xml");
        assert!(document.contains("Hello from EPUB."), "{document}");
    }
}

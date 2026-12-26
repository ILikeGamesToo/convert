// SPDX-License-Identifier: GPL-2.0-or-later

//! Page-image Office writers.
//!
//! A PDF has no layout model this app can reconstruct as editable Word or
//! PowerPoint content, so each page is rendered as a picture and placed on its
//! own page or slide. The DOCX writer uses the same `hayro-svg` page SVGs the
//! standalone SVG-page target writes, embedded as DrawingML pictures; the PPTX
//! writer uses the rasteriser's PNG pages. Both packages are assembled directly
//! with `zip` and `quick-xml`, with no office suite and no external binary.

use crate::error::ConvertError;
use crate::pdf;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, Event};
use quick_xml::Writer;
use std::io::{Cursor, Write};

const EMU_PER_POINT: f64 = 12_700.0;
const TWIPS_PER_POINT: f64 = 20.0;

fn xml_document<F>(build: F) -> Result<Vec<u8>, ConvertError>
where
    F: FnOnce(&mut Writer<Vec<u8>>) -> Result<(), ConvertError>,
{
    let mut writer = Writer::new(Vec::new());
    writer.write_event(Event::Decl(BytesDecl::new(
        "1.0",
        Some("UTF-8"),
        Some("yes"),
    )))?;
    build(&mut writer)?;
    Ok(writer.into_inner())
}

fn start(
    writer: &mut Writer<Vec<u8>>,
    name: &str,
    attributes: &[(&str, &str)],
) -> Result<(), ConvertError> {
    let mut element = BytesStart::new(name);
    for (key, value) in attributes {
        element.push_attribute((*key, *value));
    }
    writer.write_event(Event::Start(element))?;
    Ok(())
}

fn empty(
    writer: &mut Writer<Vec<u8>>,
    name: &str,
    attributes: &[(&str, &str)],
) -> Result<(), ConvertError> {
    let mut element = BytesStart::new(name);
    for (key, value) in attributes {
        element.push_attribute((*key, *value));
    }
    writer.write_event(Event::Empty(element))?;
    Ok(())
}

fn end(writer: &mut Writer<Vec<u8>>, name: &str) -> Result<(), ConvertError> {
    writer.write_event(Event::End(BytesEnd::new(name)))?;
    Ok(())
}

fn package_options() -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)
}

fn root_relationships(target: &str) -> Result<Vec<u8>, ConvertError> {
    xml_document(|writer| {
        start(
            writer,
            "Relationships",
            &[(
                "xmlns",
                "http://schemas.openxmlformats.org/package/2006/relationships",
            )],
        )?;
        empty(
            writer,
            "Relationship",
            &[
                ("Id", "rId1"),
                (
                    "Type",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument",
                ),
                ("Target", target),
            ],
        )?;
        end(writer, "Relationships")
    })
}

struct DocxPage {
    width: f32,
    height: f32,
    relationship_id: String,
}

/// Writes a PDF as a DOCX whose pages are SVG pictures, one per Word page.
///
/// The first PDF page sets the section size, with zero margins so the picture
/// fills the sheet. A later page with a different aspect ratio is scaled to fit
/// inside that sheet and starts on a new Word page.
pub(crate) fn pdf_to_docx(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = package_options();
    let mut pages = Vec::new();

    archive.start_file("[Content_Types].xml", options)?;
    archive.write_all(&docx_content_types()?)?;
    archive.start_file("_rels/.rels", options)?;
    archive.write_all(&root_relationships("word/document.xml")?)?;

    pdf::render_svg_pages_with_dimensions(input, |index, width, height, svg| {
        let name = format!("word/media/image{}.svg", index + 1);
        archive.start_file(name, options)?;
        archive.write_all(svg.as_bytes())?;
        pages.push(DocxPage {
            width,
            height,
            relationship_id: format!("rId{}", index + 1),
        });
        Ok(())
    })?;

    if pages.is_empty() {
        return Err(ConvertError::Pdf("the PDF has no pages".to_owned()));
    }

    archive.start_file("word/document.xml", options)?;
    archive.write_all(&docx_document(&pages)?)?;
    archive.start_file("word/_rels/document.xml.rels", options)?;
    archive.write_all(&docx_relationships(&pages)?)?;
    Ok(archive.finish()?.into_inner())
}

fn docx_content_types() -> Result<Vec<u8>, ConvertError> {
    xml_document(|writer| {
        start(
            writer,
            "Types",
            &[(
                "xmlns",
                "http://schemas.openxmlformats.org/package/2006/content-types",
            )],
        )?;
        empty(
            writer,
            "Default",
            &[
                ("Extension", "rels"),
                (
                    "ContentType",
                    "application/vnd.openxmlformats-package.relationships+xml",
                ),
            ],
        )?;
        empty(
            writer,
            "Default",
            &[("Extension", "xml"), ("ContentType", "application/xml")],
        )?;
        empty(
            writer,
            "Default",
            &[("Extension", "svg"), ("ContentType", "image/svg+xml")],
        )?;
        empty(
            writer,
            "Override",
            &[
                ("PartName", "/word/document.xml"),
                (
                    "ContentType",
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
                ),
            ],
        )?;
        end(writer, "Types")
    })
}

fn docx_relationships(pages: &[DocxPage]) -> Result<Vec<u8>, ConvertError> {
    xml_document(|writer| {
        start(
            writer,
            "Relationships",
            &[(
                "xmlns",
                "http://schemas.openxmlformats.org/package/2006/relationships",
            )],
        )?;
        for (index, page) in pages.iter().enumerate() {
            let target = format!("media/image{}.svg", index + 1);
            empty(
                writer,
                "Relationship",
                &[
                    ("Id", page.relationship_id.as_str()),
                    (
                        "Type",
                        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image",
                    ),
                    ("Target", target.as_str()),
                ],
            )?;
        }
        end(writer, "Relationships")
    })
}

fn docx_document(pages: &[DocxPage]) -> Result<Vec<u8>, ConvertError> {
    let section_width = pages[0].width;
    let section_height = pages[0].height;
    let page_width = twips(section_width);
    let page_height = twips(section_height);
    let orientation = if section_width > section_height {
        "landscape"
    } else {
        "portrait"
    };

    xml_document(|writer| {
        start(
            writer,
            "w:document",
            &[
                (
                    "xmlns:w",
                    "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
                ),
                (
                    "xmlns:r",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
                ),
                (
                    "xmlns:wp",
                    "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
                ),
                (
                    "xmlns:a",
                    "http://schemas.openxmlformats.org/drawingml/2006/main",
                ),
                (
                    "xmlns:pic",
                    "http://schemas.openxmlformats.org/drawingml/2006/picture",
                ),
                (
                    "xmlns:asvg",
                    "http://schemas.microsoft.com/office/drawing/2016/SVG/main",
                ),
            ],
        )?;
        start(writer, "w:body", &[])?;
        for (index, page) in pages.iter().enumerate() {
            let scale = (section_width / page.width)
                .min(section_height / page.height)
                .min(1.0);
            let extent_width = emu(page.width * scale);
            let extent_height = emu(page.height * scale);
            let id = (index + 1).to_string();
            let name = format!("Page {}", index + 1);

            start(writer, "w:p", &[])?;
            start(writer, "w:pPr", &[])?;
            if index > 0 {
                empty(writer, "w:pageBreakBefore", &[])?;
            }
            empty(
                writer,
                "w:spacing",
                &[
                    ("w:before", "0"),
                    ("w:after", "0"),
                    ("w:line", "240"),
                    ("w:lineRule", "auto"),
                ],
            )?;
            empty(writer, "w:jc", &[("w:val", "center")])?;
            end(writer, "w:pPr")?;
            start(writer, "w:r", &[])?;
            start(writer, "w:drawing", &[])?;
            start(
                writer,
                "wp:inline",
                &[
                    ("distT", "0"),
                    ("distB", "0"),
                    ("distL", "0"),
                    ("distR", "0"),
                ],
            )?;
            empty(
                writer,
                "wp:extent",
                &[
                    ("cx", extent_width.as_str()),
                    ("cy", extent_height.as_str()),
                ],
            )?;
            empty(
                writer,
                "wp:effectExtent",
                &[("l", "0"), ("t", "0"), ("r", "0"), ("b", "0")],
            )?;
            empty(
                writer,
                "wp:docPr",
                &[("id", id.as_str()), ("name", name.as_str())],
            )?;
            start(writer, "wp:cNvGraphicFramePr", &[])?;
            empty(writer, "a:graphicFrameLocks", &[("noChangeAspect", "1")])?;
            end(writer, "wp:cNvGraphicFramePr")?;
            start(writer, "a:graphic", &[])?;
            start(
                writer,
                "a:graphicData",
                &[(
                    "uri",
                    "http://schemas.openxmlformats.org/drawingml/2006/picture",
                )],
            )?;
            start(writer, "pic:pic", &[])?;
            start(writer, "pic:nvPicPr", &[])?;
            empty(
                writer,
                "pic:cNvPr",
                &[("id", id.as_str()), ("name", name.as_str())],
            )?;
            empty(writer, "pic:cNvPicPr", &[])?;
            end(writer, "pic:nvPicPr")?;
            start(writer, "pic:blipFill", &[])?;
            start(
                writer,
                "a:blip",
                &[("r:embed", page.relationship_id.as_str())],
            )?;
            start(writer, "a:extLst", &[])?;
            start(
                writer,
                "a:ext",
                &[("uri", "{96DAC541-7B7A-43D3-8B79-37D633B846F1}")],
            )?;
            empty(
                writer,
                "asvg:svgBlip",
                &[("r:embed", page.relationship_id.as_str())],
            )?;
            end(writer, "a:ext")?;
            end(writer, "a:extLst")?;
            end(writer, "a:blip")?;
            start(writer, "a:stretch", &[])?;
            empty(writer, "a:fillRect", &[])?;
            end(writer, "a:stretch")?;
            end(writer, "pic:blipFill")?;
            start(writer, "pic:spPr", &[])?;
            start(writer, "a:xfrm", &[])?;
            empty(writer, "a:off", &[("x", "0"), ("y", "0")])?;
            empty(
                writer,
                "a:ext",
                &[
                    ("cx", extent_width.as_str()),
                    ("cy", extent_height.as_str()),
                ],
            )?;
            end(writer, "a:xfrm")?;
            start(writer, "a:prstGeom", &[("prst", "rect")])?;
            empty(writer, "a:avLst", &[])?;
            end(writer, "a:prstGeom")?;
            end(writer, "pic:spPr")?;
            end(writer, "pic:pic")?;
            end(writer, "a:graphicData")?;
            end(writer, "a:graphic")?;
            end(writer, "wp:inline")?;
            end(writer, "w:drawing")?;
            end(writer, "w:r")?;
            end(writer, "w:p")?;
        }
        start(writer, "w:sectPr", &[])?;
        empty(
            writer,
            "w:pgSz",
            &[
                ("w:w", page_width.as_str()),
                ("w:h", page_height.as_str()),
                ("w:orient", orientation),
            ],
        )?;
        empty(
            writer,
            "w:pgMar",
            &[
                ("w:top", "0"),
                ("w:right", "0"),
                ("w:bottom", "0"),
                ("w:left", "0"),
                ("w:header", "0"),
                ("w:footer", "0"),
                ("w:gutter", "0"),
            ],
        )?;
        end(writer, "w:sectPr")?;
        end(writer, "w:body")?;
        end(writer, "w:document")
    })
}

fn twips(points: f32) -> String {
    ((f64::from(points) * TWIPS_PER_POINT).round() as i64).to_string()
}

fn emu(points: f32) -> String {
    ((f64::from(points) * EMU_PER_POINT).round() as i64).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use crate::office::{detect, OfficeKind};
    use crate::test_support::png_fixture;
    use pdf_writer::{Content, Pdf, Rect, Ref};
    use std::io::Read;

    fn sample_pdf(pages: &[(f32, f32)]) -> Vec<u8> {
        let mut pdf = Pdf::new();
        let catalog_id = Ref::new(1);
        let pages_id = Ref::new(2);
        pdf.catalog(catalog_id).pages(pages_id);
        let kids: Vec<Ref> = (0..pages.len())
            .map(|index| Ref::new(3 + index as i32 * 2))
            .collect();
        pdf.pages(pages_id).kids(kids).count(pages.len() as i32);
        for (index, (width, height)) in pages.iter().copied().enumerate() {
            let page_id = Ref::new(3 + index as i32 * 2);
            let content_id = Ref::new(4 + index as i32 * 2);
            let mut content = Content::new();
            content.set_fill_color([0.0, 0.0, 0.0]);
            content.rect(20.0, 20.0, 40.0, 40.0);
            content.fill_nonzero();
            let content = content.finish();
            {
                let mut page = pdf.page(page_id);
                page.parent(pages_id)
                    .media_box(Rect::new(0.0, 0.0, width, height))
                    .contents(content_id);
            }
            pdf.stream(content_id, &content);
        }
        pdf.finish()
    }

    fn read_zip_entry(bytes: &[u8], name: &str) -> Vec<u8> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut entry = archive.by_name(name).unwrap();
        let mut out = Vec::new();
        entry.read_to_end(&mut out).unwrap();
        out
    }

    fn zip_names(bytes: &[u8]) -> Vec<String> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().to_owned())
            .collect()
    }

    #[test]
    fn docx_embeds_one_svg_page_per_pdf_page() {
        let pdf = sample_pdf(&[(200.0, 100.0), (100.0, 200.0)]);
        let files = convert_bytes("report.pdf", &pdf, OutputFormat::Docx).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "report.docx");
        let bytes = &files[0].bytes;
        assert!(bytes.starts_with(b"PK"));
        assert_eq!(
            detect("report.docx", bytes).unwrap(),
            Some(OfficeKind::Docx)
        );

        let names = zip_names(bytes);
        for expected in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/document.xml",
            "word/_rels/document.xml.rels",
            "word/media/image1.svg",
            "word/media/image2.svg",
        ] {
            assert!(names.iter().any(|name| name == expected), "{names:?}");
        }

        let document = String::from_utf8(read_zip_entry(bytes, "word/document.xml")).unwrap();
        assert!(document.contains("asvg:svgBlip"), "{document}");
        assert!(document.contains("r:embed=\"rId1\""), "{document}");
        assert!(document.contains("r:embed=\"rId2\""), "{document}");
        assert!(document.contains("w:pageBreakBefore"), "{document}");
        assert!(document.contains("w:pgSz"), "{document}");
        assert!(document.contains("w:pgMar"), "{document}");
        assert!(document.contains("wp:extent"), "{document}");

        let rels =
            String::from_utf8(read_zip_entry(bytes, "word/_rels/document.xml.rels")).unwrap();
        assert!(rels.contains("media/image1.svg"), "{rels}");
        assert!(rels.contains("media/image2.svg"), "{rels}");

        for index in 1..=2 {
            let svg = String::from_utf8(read_zip_entry(
                bytes,
                &format!("word/media/image{index}.svg"),
            ))
            .unwrap();
            assert!(svg.starts_with("<svg"), "{svg}");
            assert!(svg.contains("<rect"), "{svg}");
        }
    }

    #[test]
    fn docx_from_a_chrome_written_text_pdf_keeps_the_page() {
        let pdf = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-chrome.pdf"),
        )
        .unwrap();
        assert!(!crate::document::extract_pdf_text(&pdf)
            .unwrap()
            .trim()
            .is_empty());

        let files = convert_bytes("sample-chrome.pdf", &pdf, OutputFormat::Docx).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "sample-chrome.docx");
        let bytes = &files[0].bytes;
        assert_eq!(
            detect("sample-chrome.docx", bytes).unwrap(),
            Some(OfficeKind::Docx)
        );
        let names = zip_names(bytes);
        assert!(names.iter().any(|name| name == "word/media/image1.svg"));
        assert!(!names.iter().any(|name| name == "word/media/image2.svg"));
        let svg = String::from_utf8(read_zip_entry(bytes, "word/media/image1.svg")).unwrap();
        assert!(svg.starts_with("<svg"), "{svg}");
        assert!(svg.contains("<path"), "{svg}");
    }

    #[test]
    fn docx_from_an_image_only_pdf_keeps_the_scan() {
        let png = png_fixture();
        let scan_pdf = convert_bytes("scan.png", &png, OutputFormat::Pdf).unwrap();
        let scan_pdf = &scan_pdf[0].bytes;
        assert!(crate::document::extract_pdf_text(scan_pdf)
            .unwrap()
            .trim()
            .is_empty());

        let files = convert_bytes("scan.pdf", scan_pdf, OutputFormat::Docx).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "scan.docx");
        let bytes = &files[0].bytes;
        assert_eq!(detect("scan.docx", bytes).unwrap(), Some(OfficeKind::Docx));
        let svg = String::from_utf8(read_zip_entry(bytes, "word/media/image1.svg")).unwrap();
        assert!(svg.starts_with("<svg"), "{svg}");
        assert!(svg.contains("<image"), "{svg}");
    }
}

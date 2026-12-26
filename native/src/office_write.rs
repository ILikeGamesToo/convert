// SPDX-License-Identifier: GPL-2.0-or-later

//! Page-image Office writers.
//!
//! A PDF has no layout model this app can reconstruct as editable Word or
//! PowerPoint content, so each page is rendered as a picture and placed on its
//! own page or slide. The DOCX writer uses the same `hayro-svg` page SVGs the
//! standalone SVG target writes, embedded as DrawingML pictures; the PPTX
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

const PRESENTATION_NAMESPACES: [(&str, &str); 3] = [
    (
        "xmlns:a",
        "http://schemas.openxmlformats.org/drawingml/2006/main",
    ),
    (
        "xmlns:r",
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    ),
    (
        "xmlns:p",
        "http://schemas.openxmlformats.org/presentationml/2006/main",
    ),
];

struct PptxSlide {
    width: f32,
    height: f32,
}

/// Writes a PDF as a PPTX whose slides are PNG pictures, one per PDF page.
///
/// The first PDF page sets the slide size. Every page is scaled to fit inside
/// that slide while keeping its aspect ratio and centred on it. The package is
/// a minimal PresentationML tree: one master, one blank layout, one theme and
/// one slide per page.
pub(crate) fn pdf_to_pptx(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = package_options();
    let mut slides = Vec::new();
    let mut slide_width = 0.0_f32;
    let mut slide_height = 0.0_f32;

    pdf::render_pages_with_dimensions(input, |index, width, height, image| {
        if index == 0 {
            slide_width = width;
            slide_height = height;
        }
        let png = encode_png(&image)?;
        archive.start_file(format!("ppt/media/image{}.png", index + 1), options)?;
        archive.write_all(&png)?;
        slides.push(PptxSlide { width, height });
        Ok(())
    })?;

    if slides.is_empty() {
        return Err(ConvertError::Pdf("the PDF has no pages".to_owned()));
    }

    archive.start_file("[Content_Types].xml", options)?;
    archive.write_all(&pptx_content_types(slides.len())?)?;
    archive.start_file("_rels/.rels", options)?;
    archive.write_all(&root_relationships("ppt/presentation.xml")?)?;
    archive.start_file("ppt/presentation.xml", options)?;
    archive.write_all(&pptx_presentation(slides.len(), slide_width, slide_height)?)?;
    archive.start_file("ppt/_rels/presentation.xml.rels", options)?;
    archive.write_all(&pptx_presentation_relationships(slides.len())?)?;
    archive.start_file("ppt/slideMasters/slideMaster1.xml", options)?;
    archive.write_all(&pptx_slide_master()?)?;
    archive.start_file("ppt/slideMasters/_rels/slideMaster1.xml.rels", options)?;
    archive.write_all(&pptx_slide_master_relationships()?)?;
    archive.start_file("ppt/slideLayouts/slideLayout1.xml", options)?;
    archive.write_all(&pptx_slide_layout()?)?;
    archive.start_file("ppt/slideLayouts/_rels/slideLayout1.xml.rels", options)?;
    archive.write_all(&pptx_slide_layout_relationships()?)?;
    archive.start_file("ppt/theme/theme1.xml", options)?;
    archive.write_all(&pptx_theme()?)?;

    for (index, slide) in slides.iter().enumerate() {
        let number = index + 1;
        archive.start_file(format!("ppt/slides/slide{number}.xml"), options)?;
        archive.write_all(&pptx_slide(number, slide, slide_width, slide_height)?)?;
        archive.start_file(format!("ppt/slides/_rels/slide{number}.xml.rels"), options)?;
        archive.write_all(&pptx_slide_relationships(number)?)?;
    }

    Ok(archive.finish()?.into_inner())
}

fn encode_png(image: &image::DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image.to_rgb8())
        .write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

fn pptx_content_types(slide_count: usize) -> Result<Vec<u8>, ConvertError> {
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
            &[("Extension", "png"), ("ContentType", "image/png")],
        )?;
        empty(
            writer,
            "Override",
            &[
                ("PartName", "/ppt/presentation.xml"),
                (
                    "ContentType",
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
                ),
            ],
        )?;
        empty(
            writer,
            "Override",
            &[
                ("PartName", "/ppt/slideMasters/slideMaster1.xml"),
                (
                    "ContentType",
                    "application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml",
                ),
            ],
        )?;
        empty(
            writer,
            "Override",
            &[
                ("PartName", "/ppt/slideLayouts/slideLayout1.xml"),
                (
                    "ContentType",
                    "application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml",
                ),
            ],
        )?;
        empty(
            writer,
            "Override",
            &[
                ("PartName", "/ppt/theme/theme1.xml"),
                (
                    "ContentType",
                    "application/vnd.openxmlformats-officedocument.theme+xml",
                ),
            ],
        )?;
        for number in 1..=slide_count {
            let part = format!("/ppt/slides/slide{number}.xml");
            empty(
                writer,
                "Override",
                &[
                    ("PartName", part.as_str()),
                    (
                        "ContentType",
                        "application/vnd.openxmlformats-officedocument.presentationml.slide+xml",
                    ),
                ],
            )?;
        }
        end(writer, "Types")
    })
}

fn pptx_presentation(slide_count: usize, width: f32, height: f32) -> Result<Vec<u8>, ConvertError> {
    let cx = emu(width);
    let cy = emu(height);
    xml_document(|writer| {
        start(writer, "p:presentation", &PRESENTATION_NAMESPACES)?;
        start(writer, "p:sldMasterIdLst", &[])?;
        empty(
            writer,
            "p:sldMasterId",
            &[("id", "2147483648"), ("r:id", "rId1")],
        )?;
        end(writer, "p:sldMasterIdLst")?;
        start(writer, "p:sldIdLst", &[])?;
        for index in 0..slide_count {
            let id = (256 + index).to_string();
            let relationship_id = format!("rId{}", index + 2);
            empty(
                writer,
                "p:sldId",
                &[("id", id.as_str()), ("r:id", relationship_id.as_str())],
            )?;
        }
        end(writer, "p:sldIdLst")?;
        empty(
            writer,
            "p:sldSz",
            &[("cx", cx.as_str()), ("cy", cy.as_str())],
        )?;
        empty(writer, "p:notesSz", &[("cx", "6858000"), ("cy", "9144000")])?;
        end(writer, "p:presentation")
    })
}

fn pptx_presentation_relationships(slide_count: usize) -> Result<Vec<u8>, ConvertError> {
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
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster",
                ),
                ("Target", "slideMasters/slideMaster1.xml"),
            ],
        )?;
        for index in 0..slide_count {
            let id = format!("rId{}", index + 2);
            let target = format!("slides/slide{}.xml", index + 1);
            empty(
                writer,
                "Relationship",
                &[
                    ("Id", id.as_str()),
                    (
                        "Type",
                        "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide",
                    ),
                    ("Target", target.as_str()),
                ],
            )?;
        }
        let theme_id = format!("rId{}", slide_count + 2);
        empty(
            writer,
            "Relationship",
            &[
                ("Id", theme_id.as_str()),
                (
                    "Type",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme",
                ),
                ("Target", "theme/theme1.xml"),
            ],
        )?;
        end(writer, "Relationships")
    })
}

fn group_shape_tree(writer: &mut Writer<Vec<u8>>) -> Result<(), ConvertError> {
    start(writer, "p:nvGrpSpPr", &[])?;
    empty(writer, "p:cNvPr", &[("id", "1"), ("name", "")])?;
    empty(writer, "p:cNvGrpSpPr", &[])?;
    empty(writer, "p:nvPr", &[])?;
    end(writer, "p:nvGrpSpPr")?;
    start(writer, "p:grpSpPr", &[])?;
    start(writer, "a:xfrm", &[])?;
    empty(writer, "a:off", &[("x", "0"), ("y", "0")])?;
    empty(writer, "a:ext", &[("cx", "0"), ("cy", "0")])?;
    empty(writer, "a:chOff", &[("x", "0"), ("y", "0")])?;
    empty(writer, "a:chExt", &[("cx", "0"), ("cy", "0")])?;
    end(writer, "a:xfrm")?;
    end(writer, "p:grpSpPr")
}

fn pptx_slide_master() -> Result<Vec<u8>, ConvertError> {
    xml_document(|writer| {
        start(writer, "p:sldMaster", &PRESENTATION_NAMESPACES)?;
        start(writer, "p:cSld", &[])?;
        start(writer, "p:spTree", &[])?;
        group_shape_tree(writer)?;
        end(writer, "p:spTree")?;
        end(writer, "p:cSld")?;
        empty(
            writer,
            "p:clrMap",
            &[
                ("bg1", "lt1"),
                ("tx1", "dk1"),
                ("bg2", "lt2"),
                ("tx2", "dk2"),
                ("accent1", "accent1"),
                ("accent2", "accent2"),
                ("accent3", "accent3"),
                ("accent4", "accent4"),
                ("accent5", "accent5"),
                ("accent6", "accent6"),
                ("hlink", "hlink"),
                ("folHlink", "folHlink"),
            ],
        )?;
        start(writer, "p:sldLayoutIdLst", &[])?;
        empty(
            writer,
            "p:sldLayoutId",
            &[("id", "2147483649"), ("r:id", "rId1")],
        )?;
        end(writer, "p:sldLayoutIdLst")?;
        start(writer, "p:txStyles", &[])?;
        empty(writer, "p:titleStyle", &[])?;
        empty(writer, "p:bodyStyle", &[])?;
        empty(writer, "p:otherStyle", &[])?;
        end(writer, "p:txStyles")?;
        end(writer, "p:sldMaster")
    })
}

fn pptx_slide_master_relationships() -> Result<Vec<u8>, ConvertError> {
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
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout",
                ),
                ("Target", "../slideLayouts/slideLayout1.xml"),
            ],
        )?;
        empty(
            writer,
            "Relationship",
            &[
                ("Id", "rId2"),
                (
                    "Type",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme",
                ),
                ("Target", "../theme/theme1.xml"),
            ],
        )?;
        end(writer, "Relationships")
    })
}

fn pptx_slide_layout() -> Result<Vec<u8>, ConvertError> {
    xml_document(|writer| {
        start(
            writer,
            "p:sldLayout",
            &[
                PRESENTATION_NAMESPACES[0],
                PRESENTATION_NAMESPACES[1],
                PRESENTATION_NAMESPACES[2],
                ("type", "blank"),
                ("preserve", "1"),
            ],
        )?;
        start(writer, "p:cSld", &[("name", "Blank")])?;
        start(writer, "p:spTree", &[])?;
        group_shape_tree(writer)?;
        end(writer, "p:spTree")?;
        end(writer, "p:cSld")?;
        start(writer, "p:clrMapOvr", &[])?;
        empty(writer, "a:masterClrMapping", &[])?;
        end(writer, "p:clrMapOvr")?;
        end(writer, "p:sldLayout")
    })
}

fn pptx_slide_layout_relationships() -> Result<Vec<u8>, ConvertError> {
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
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster",
                ),
                ("Target", "../slideMasters/slideMaster1.xml"),
            ],
        )?;
        end(writer, "Relationships")
    })
}

fn pptx_theme() -> Result<Vec<u8>, ConvertError> {
    xml_document(|writer| {
        start(
            writer,
            "a:theme",
            &[
                (
                    "xmlns:a",
                    "http://schemas.openxmlformats.org/drawingml/2006/main",
                ),
                ("name", "Office Theme"),
            ],
        )?;
        start(writer, "a:themeElements", &[])?;
        start(writer, "a:clrScheme", &[("name", "Office")])?;
        start(writer, "a:dk1", &[])?;
        empty(
            writer,
            "a:sysClr",
            &[("val", "windowText"), ("lastClr", "000000")],
        )?;
        end(writer, "a:dk1")?;
        start(writer, "a:lt1", &[])?;
        empty(
            writer,
            "a:sysClr",
            &[("val", "window"), ("lastClr", "FFFFFF")],
        )?;
        end(writer, "a:lt1")?;
        for (name, value) in [
            ("a:dk2", "1F497D"),
            ("a:lt2", "EEECE1"),
            ("a:accent1", "4F81BD"),
            ("a:accent2", "C0504D"),
            ("a:accent3", "9BBB59"),
            ("a:accent4", "8064A2"),
            ("a:accent5", "4BACC6"),
            ("a:accent6", "F79646"),
            ("a:hlink", "0000FF"),
            ("a:folHlink", "800080"),
        ] {
            start(writer, name, &[])?;
            empty(writer, "a:srgbClr", &[("val", value)])?;
            end(writer, name)?;
        }
        end(writer, "a:clrScheme")?;
        start(writer, "a:fontScheme", &[("name", "Office")])?;
        for name in ["a:majorFont", "a:minorFont"] {
            start(writer, name, &[])?;
            empty(writer, "a:latin", &[("typeface", "Calibri")])?;
            empty(writer, "a:ea", &[("typeface", "")])?;
            empty(writer, "a:cs", &[("typeface", "")])?;
            end(writer, name)?;
        }
        end(writer, "a:fontScheme")?;
        start(writer, "a:fmtScheme", &[("name", "Office")])?;
        start(writer, "a:fillStyleLst", &[])?;
        for _ in 0..3 {
            start(writer, "a:solidFill", &[])?;
            empty(writer, "a:schemeClr", &[("val", "phClr")])?;
            end(writer, "a:solidFill")?;
        }
        end(writer, "a:fillStyleLst")?;
        start(writer, "a:lnStyleLst", &[])?;
        for width in ["9525", "25400", "38100"] {
            start(writer, "a:ln", &[("w", width)])?;
            start(writer, "a:solidFill", &[])?;
            empty(writer, "a:schemeClr", &[("val", "phClr")])?;
            end(writer, "a:solidFill")?;
            end(writer, "a:ln")?;
        }
        end(writer, "a:lnStyleLst")?;
        start(writer, "a:effectStyleLst", &[])?;
        for _ in 0..3 {
            start(writer, "a:effectStyle", &[])?;
            empty(writer, "a:effectLst", &[])?;
            end(writer, "a:effectStyle")?;
        }
        end(writer, "a:effectStyleLst")?;
        start(writer, "a:bgFillStyleLst", &[])?;
        for _ in 0..3 {
            start(writer, "a:solidFill", &[])?;
            empty(writer, "a:schemeClr", &[("val", "phClr")])?;
            end(writer, "a:solidFill")?;
        }
        end(writer, "a:bgFillStyleLst")?;
        end(writer, "a:fmtScheme")?;
        end(writer, "a:themeElements")?;
        empty(writer, "a:objectDefaults", &[])?;
        empty(writer, "a:extraClrSchemeLst", &[])?;
        end(writer, "a:theme")
    })
}

fn pptx_slide(
    number: usize,
    slide: &PptxSlide,
    slide_width: f32,
    slide_height: f32,
) -> Result<Vec<u8>, ConvertError> {
    let scale = (slide_width / slide.width).min(slide_height / slide.height);
    let extent_width = emu(slide.width * scale);
    let extent_height = emu(slide.height * scale);
    let offset_x = emu((slide_width - slide.width * scale) / 2.0);
    let offset_y = emu((slide_height - slide.height * scale) / 2.0);
    let name = format!("Page {number}");
    xml_document(|writer| {
        start(writer, "p:sld", &PRESENTATION_NAMESPACES)?;
        start(writer, "p:cSld", &[])?;
        start(writer, "p:spTree", &[])?;
        group_shape_tree(writer)?;
        start(writer, "p:pic", &[])?;
        start(writer, "p:nvPicPr", &[])?;
        empty(writer, "p:cNvPr", &[("id", "2"), ("name", name.as_str())])?;
        start(writer, "p:cNvPicPr", &[])?;
        empty(writer, "a:picLocks", &[("noChangeAspect", "1")])?;
        end(writer, "p:cNvPicPr")?;
        empty(writer, "p:nvPr", &[])?;
        end(writer, "p:nvPicPr")?;
        start(writer, "p:blipFill", &[])?;
        empty(writer, "a:blip", &[("r:embed", "rId2")])?;
        start(writer, "a:stretch", &[])?;
        empty(writer, "a:fillRect", &[])?;
        end(writer, "a:stretch")?;
        end(writer, "p:blipFill")?;
        start(writer, "p:spPr", &[])?;
        start(writer, "a:xfrm", &[])?;
        empty(
            writer,
            "a:off",
            &[("x", offset_x.as_str()), ("y", offset_y.as_str())],
        )?;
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
        end(writer, "p:spPr")?;
        end(writer, "p:pic")?;
        end(writer, "p:spTree")?;
        end(writer, "p:cSld")?;
        start(writer, "p:clrMapOvr", &[])?;
        empty(writer, "a:masterClrMapping", &[])?;
        end(writer, "p:clrMapOvr")?;
        end(writer, "p:sld")
    })
}

fn pptx_slide_relationships(number: usize) -> Result<Vec<u8>, ConvertError> {
    let target = format!("../media/image{number}.png");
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
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout",
                ),
                ("Target", "../slideLayouts/slideLayout1.xml"),
            ],
        )?;
        empty(
            writer,
            "Relationship",
            &[
                ("Id", "rId2"),
                (
                    "Type",
                    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image",
                ),
                ("Target", target.as_str()),
            ],
        )?;
        end(writer, "Relationships")
    })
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

    fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
        let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).unwrap();
        (image.width(), image.height())
    }

    #[test]
    fn pptx_embeds_one_png_slide_per_pdf_page() {
        let pdf = sample_pdf(&[(200.0, 100.0), (100.0, 200.0)]);
        let files = convert_bytes("report.pdf", &pdf, OutputFormat::Pptx).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "report.pptx");
        let bytes = &files[0].bytes;
        assert!(bytes.starts_with(b"PK"));
        assert_eq!(
            detect("report.pptx", bytes).unwrap(),
            Some(OfficeKind::Pptx)
        );

        let names = zip_names(bytes);
        for expected in [
            "[Content_Types].xml",
            "_rels/.rels",
            "ppt/presentation.xml",
            "ppt/_rels/presentation.xml.rels",
            "ppt/slideMasters/slideMaster1.xml",
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            "ppt/slideLayouts/slideLayout1.xml",
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            "ppt/theme/theme1.xml",
            "ppt/slides/slide1.xml",
            "ppt/slides/slide2.xml",
            "ppt/slides/_rels/slide1.xml.rels",
            "ppt/slides/_rels/slide2.xml.rels",
            "ppt/media/image1.png",
            "ppt/media/image2.png",
        ] {
            assert!(names.iter().any(|name| name == expected), "{names:?}");
        }

        let presentation =
            String::from_utf8(read_zip_entry(bytes, "ppt/presentation.xml")).unwrap();
        assert_eq!(
            presentation.matches("<p:sldId ").count(),
            2,
            "{presentation}"
        );
        assert!(
            presentation.contains("p:sldSz cx=\"2540000\" cy=\"1270000\""),
            "{presentation}"
        );

        let slide1 = String::from_utf8(read_zip_entry(bytes, "ppt/slides/slide1.xml")).unwrap();
        assert!(slide1.contains("r:embed=\"rId2\""), "{slide1}");
        assert!(slide1.contains("a:off x=\"0\" y=\"0\""), "{slide1}");
        assert!(
            slide1.contains("a:ext cx=\"2540000\" cy=\"1270000\""),
            "{slide1}"
        );
        let slide2 = String::from_utf8(read_zip_entry(bytes, "ppt/slides/slide2.xml")).unwrap();
        assert!(slide2.contains("a:off x=\"952500\" y=\"0\""), "{slide2}");
        assert!(
            slide2.contains("a:ext cx=\"635000\" cy=\"1270000\""),
            "{slide2}"
        );

        let rels1 =
            String::from_utf8(read_zip_entry(bytes, "ppt/slides/_rels/slide1.xml.rels")).unwrap();
        assert!(rels1.contains("../media/image1.png"), "{rels1}");
        let rels2 =
            String::from_utf8(read_zip_entry(bytes, "ppt/slides/_rels/slide2.xml.rels")).unwrap();
        assert!(rels2.contains("../media/image2.png"), "{rels2}");

        let png1 = read_zip_entry(bytes, "ppt/media/image1.png");
        let png2 = read_zip_entry(bytes, "ppt/media/image2.png");
        assert!(png1.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png2.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(png_dimensions(&png1), (200, 100));
        assert_eq!(png_dimensions(&png2), (100, 200));
    }

    #[test]
    fn pptx_from_a_chrome_written_text_pdf_keeps_the_page() {
        let pdf = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-chrome.pdf"),
        )
        .unwrap();
        assert!(!crate::document::extract_pdf_text(&pdf)
            .unwrap()
            .trim()
            .is_empty());

        let files = convert_bytes("sample-chrome.pdf", &pdf, OutputFormat::Pptx).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "sample-chrome.pptx");
        let bytes = &files[0].bytes;
        assert_eq!(
            detect("sample-chrome.pptx", bytes).unwrap(),
            Some(OfficeKind::Pptx)
        );
        let names = zip_names(bytes);
        assert!(names.iter().any(|name| name == "ppt/slides/slide1.xml"));
        assert!(!names.iter().any(|name| name == "ppt/slides/slide2.xml"));
        let png = read_zip_entry(bytes, "ppt/media/image1.png");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(png_dimensions(&png), (594, 841));
    }

    #[test]
    fn images_become_one_slide_pptx() {
        let png = png_fixture();
        let files = convert_bytes("photo.png", &png, OutputFormat::Pptx).unwrap();
        assert_eq!(files[0].name.to_string_lossy(), "photo.pptx");
        assert_eq!(
            detect("photo.pptx", &files[0].bytes).unwrap(),
            Some(OfficeKind::Pptx)
        );
        let names = zip_names(&files[0].bytes);
        assert!(names.iter().any(|name| name == "ppt/slides/slide1.xml"));
        let image = read_zip_entry(&files[0].bytes, "ppt/media/image1.png");
        assert!(image.starts_with(b"\x89PNG\r\n\x1a\n"));

        let jpeg = convert_bytes("photo.png", &png, OutputFormat::Jpeg).unwrap();
        let files = convert_bytes("photo.jpg", &jpeg[0].bytes, OutputFormat::Pptx).unwrap();
        assert_eq!(files[0].name.to_string_lossy(), "photo.pptx");
        assert_eq!(
            detect("photo.pptx", &files[0].bytes).unwrap(),
            Some(OfficeKind::Pptx)
        );
    }

    #[test]
    fn pptx_from_an_image_only_pdf_keeps_the_scan() {
        let png = png_fixture();
        let scan_pdf = convert_bytes("scan.png", &png, OutputFormat::Pdf).unwrap();
        let scan_pdf = &scan_pdf[0].bytes;
        assert!(crate::document::extract_pdf_text(scan_pdf)
            .unwrap()
            .trim()
            .is_empty());

        let files = convert_bytes("scan.pdf", scan_pdf, OutputFormat::Pptx).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "scan.pptx");
        let bytes = &files[0].bytes;
        assert_eq!(detect("scan.pptx", bytes).unwrap(), Some(OfficeKind::Pptx));
        let png = read_zip_entry(bytes, "ppt/media/image1.png");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let (width, height) = png_dimensions(&png);
        assert!(width >= 500 && height >= 700, "{width} x {height}");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! PCLm (Printer Command Language Mobile) raster documents.
//!
//! A PCLm file is a PDF 1.4 subset: the header carries a `%PCLm-1.0` comment,
//! and each page places one or more RGB or grayscale image strips on a page
//! whose MediaBox is in points. MuPDF writes strips of 16 rows, Flate-compressed
//! or raw, with a page content stream that draws each strip at its own offset.
//! This module writes the same structure from an image or from the pages of a
//! PDF, and the PDF reader reads it back because it is a valid PDF.

use crate::error::ConvertError;
use crate::options::ConversionOptions;
use image::DynamicImage;

/// Rows per image strip. MuPDF's default is 16.
const STRIP_HEIGHT: usize = 16;

struct Page {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

/// Writes a single image as a one-page PCLm document at 72 dpi, so one pixel is
/// one point.
pub(crate) fn from_image(
    image: &DynamicImage,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Err(ConvertError::Pdf(
            "the image has no pixels to write to PCLm".to_owned(),
        ));
    }
    let rgb = crate::document::flatten_to_rgb(image, options.image_background);
    write_pages(&[Page { width, height, rgb }])
}

/// Renders every page of a PDF and writes them as one PCLm document.
pub(crate) fn from_pdf(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let mut pages = Vec::new();
    crate::pdf::render_pages_with_dimensions(input, |_index, _width, _height, image| {
        let page_width = image.width().max(1);
        let page_height = image.height().max(1);
        let rgb = crate::document::flatten_to_rgb(&image, [255, 255, 255]);
        pages.push(Page {
            width: page_width,
            height: page_height,
            rgb,
        });
        Ok(())
    })?;
    if pages.is_empty() {
        return Err(ConvertError::Pdf(
            "the PDF has no pages to write to PCLm".to_owned(),
        ));
    }
    write_pages(&pages)
}

struct Writer {
    out: Vec<u8>,
    xref: Vec<usize>,
}

impl Writer {
    fn new() -> Self {
        Self {
            out: b"%PDF-1.4\n%PCLm-1.0\n".to_vec(),
            // Object 0 is the free entry, and objects 1 and 2 are reserved for
            // the catalog and the page tree, which are written last.
            xref: vec![0, 0, 0],
        }
    }

    fn new_object(&mut self) -> usize {
        self.xref.push(self.out.len());
        self.xref.len() - 1
    }

    fn write(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        self.out.extend_from_slice(bytes);
    }
}

fn write_pages(pages: &[Page]) -> Result<Vec<u8>, ConvertError> {
    let mut writer = Writer::new();
    let mut page_objects = Vec::with_capacity(pages.len());
    for page in pages {
        let strips = page.height.div_ceil(STRIP_HEIGHT as u32) as usize;
        let page_object = writer.new_object();
        page_objects.push(page_object);
        let first_image = writer.xref.len() + 1;
        let mut page_text = format!(
            "{page_object} 0 obj\n<<\n/Type /Page\n/Parent 2 0 R\n/Resources <<\n/XObject <<\n"
        );
        for index in 0..strips {
            page_text.push_str(&format!("/Image{index} {} 0 R\n", first_image + index));
        }
        page_text.push_str(&format!(
            ">>\n>>\n/MediaBox [0 0 {} {}]\n/Contents [ {} 0 R ]\n>>\nendobj\n",
            page.width,
            page.height,
            writer.xref.len()
        ));
        writer.write(&page_text);

        let content_object = writer.new_object();
        let mut content = String::new();
        content.push_str("q\n1 0 0 1 0 0 cm\n");
        for index in 0..strips {
            let mut at = page.height as i64 - (index as i64 + 1) * STRIP_HEIGHT as i64;
            let mut strip_height = STRIP_HEIGHT as i64;
            if at < 0 {
                strip_height += at;
                at = 0;
            }
            content.push_str(&format!(
                "/P <</MCID 0>> BDC\nq\n{} 0 0 {} 0 {} cm\n/Image{index} Do\nQ\nEMC\n",
                page.width, strip_height, at
            ));
        }
        content.push_str("Q\n");
        writer.write(&format!(
            "{content_object} 0 obj\n<<\n/Length {}\n>>\nstream\n",
            content.len()
        ));
        writer.write(&content);
        writer.write("\nendstream\nendobj\n");

        for index in 0..strips {
            let mut at = page.height as i64 - (index as i64 + 1) * STRIP_HEIGHT as i64;
            let mut strip_height = STRIP_HEIGHT as i64;
            if at < 0 {
                strip_height += at;
                at = 0;
            }
            let start = at as usize * page.width as usize * 3;
            let end = start + strip_height as usize * page.width as usize * 3;
            let strip = page.rgb.get(start..end).ok_or_else(|| {
                ConvertError::Pdf("a PCLm strip lies outside the page pixels".to_owned())
            })?;
            let compressed = crate::document::deflate_bytes(strip)?;
            let image_object = writer.new_object();
            debug_assert_eq!(image_object, first_image + index);
            writer.write(&format!(
                "{image_object} 0 obj\n<<\n/Width {}\n/ColorSpace /DeviceRGB\n/Height {}\n/Filter /FlateDecode\n/Length {}\n/Type /XObject\n/Subtype /Image\n/BitsPerComponent 8\n>>\nstream\n",
                page.width,
                strip_height,
                compressed.len()
            ));
            writer.write_bytes(&compressed);
            writer.write("\nendstream\nendobj\n");
        }
    }

    writer.xref[1] = writer.out.len();
    writer.write("1 0 obj\n<<\n/Type /Catalog\n/Pages 2 0 R\n>>\nendobj\n");
    writer.xref[2] = writer.out.len();
    let mut pages_text = format!("2 0 obj\n<<\n/Count {}\n/Kids [ ", page_objects.len());
    for page in &page_objects {
        pages_text.push_str(&format!("{page} 0 R "));
    }
    pages_text.push_str("]\n/Type /Pages\n>>\nendobj\n");
    writer.write(&pages_text);

    let xref_position = writer.out.len();
    let size = writer.xref.len();
    writer.write(&format!("xref\n0 {size}\n0000000000 65535 f \n"));
    for index in 1..writer.xref.len() {
        let offset = writer.xref[index];
        writer.write(&format!("{offset:010} 00000 n \n"));
    }
    writer.write(&format!(
        "trailer\n<<\n/Size {size}\n/Root 1 0 R\n>>\nstartxref\n{xref_position}\n%%EOF\n"
    ));
    Ok(writer.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use std::path::PathBuf;

    #[test]
    fn writes_pclm_header_and_strips() {
        let image =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30])));
        let bytes = from_image(&image, ConversionOptions::default()).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4\n%PCLm-1.0\n"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/MediaBox [0 0 4 4]"), "{text}");
        assert!(text.contains("/Width 4"), "{text}");
        assert!(text.contains("/Height 4"), "{text}");
        assert!(text.contains("/Filter /FlateDecode"), "{text}");
    }

    #[test]
    fn converts_png_to_pclm_and_back() {
        let png = crate::test_support::png_fixture();
        let pclm = convert_bytes("photo.png", &png, OutputFormat::Pclm).unwrap();
        assert_eq!(pclm[0].name, PathBuf::from("photo.pclm"));
        assert!(pclm[0].bytes.starts_with(b"%PDF-1.4\n%PCLm-1.0\n"));
        let back = convert_bytes("photo.pclm", &pclm[0].bytes, OutputFormat::Png).unwrap();
        assert_eq!(back[0].name, PathBuf::from("photo_0.png"));
        let image = image::load_from_memory(&back[0].bytes).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
    }

    #[test]
    fn converts_pdf_pages_to_pclm() {
        let pdf = convert_bytes("note.txt", b"hello pclm", OutputFormat::Pdf).unwrap();
        let pclm = convert_bytes("note.pdf", &pdf[0].bytes, OutputFormat::Pclm).unwrap();
        assert_eq!(pclm[0].name, PathBuf::from("note.pclm"));
        assert!(pclm[0].bytes.starts_with(b"%PDF-1.4\n%PCLm-1.0\n"));
        let text = String::from_utf8_lossy(&pclm[0].bytes);
        assert!(text.contains("/Count 1"), "{text}");
    }
}

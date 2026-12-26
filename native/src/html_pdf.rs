// SPDX-License-Identifier: GPL-2.0-or-later

//! Shared HTML-to-PDF layout engine.
//!
//! Office documents and HTML/Markdown documents both turn their content into a
//! small, well-formed XHTML document and hand it to `printpdf`'s pure-Rust
//! HTML/CSS layout engine (azul-layout), which paginates it into a PDF. The
//! fonts are vendored under `assets/fonts` (Liberation, OFL; Droid Sans
//! Fallback, Apache-2.0), so the output does not depend on the machine's
//! installed fonts and nothing is downloaded at conversion time.

use crate::document::PdfOrientation;
use crate::options::ConversionOptions;
use printpdf::html::{build_font_pool, SharedFontPool};
use printpdf::{Base64OrRaw, GeneratePdfOptions, PdfDocument, PdfSaveOptions};
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::OnceLock;

/// The largest HTML document the layout engine will be handed.
pub(crate) const MAX_HTML_BYTES: usize = 64 * 1024 * 1024;

/// The largest number of embedded images one document may carry into the PDF.
pub(crate) const MAX_IMAGES: usize = 512;

/// The largest single image part read out of a document.
pub(crate) const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// The vendored faces, keyed by the family name the generated CSS uses.
const FONT_FACES: [(&str, &[u8]); 11] = [
    (
        "Liberation Sans",
        include_bytes!("../assets/fonts/LiberationSans-Regular.ttf"),
    ),
    (
        "Liberation Sans Bold",
        include_bytes!("../assets/fonts/LiberationSans-Bold.ttf"),
    ),
    (
        "Liberation Sans Italic",
        include_bytes!("../assets/fonts/LiberationSans-Italic.ttf"),
    ),
    (
        "Liberation Sans Bold Italic",
        include_bytes!("../assets/fonts/LiberationSans-BoldItalic.ttf"),
    ),
    (
        "Liberation Serif",
        include_bytes!("../assets/fonts/LiberationSerif-Regular.ttf"),
    ),
    (
        "Liberation Serif Bold",
        include_bytes!("../assets/fonts/LiberationSerif-Bold.ttf"),
    ),
    (
        "Liberation Serif Italic",
        include_bytes!("../assets/fonts/LiberationSerif-Italic.ttf"),
    ),
    (
        "Liberation Serif Bold Italic",
        include_bytes!("../assets/fonts/LiberationSerif-BoldItalic.ttf"),
    ),
    (
        "Liberation Mono",
        include_bytes!("../assets/fonts/LiberationMono-Regular.ttf"),
    ),
    (
        "Liberation Mono Bold",
        include_bytes!("../assets/fonts/LiberationMono-Bold.ttf"),
    ),
    (
        "Droid Sans Fallback",
        include_bytes!("../assets/fonts/DroidSansFallbackFull.ttf"),
    ),
];

fn vendored_fonts() -> &'static BTreeMap<String, Base64OrRaw> {
    static FONTS: OnceLock<BTreeMap<String, Base64OrRaw>> = OnceLock::new();
    FONTS.get_or_init(|| {
        FONT_FACES
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), Base64OrRaw::Raw(bytes.to_vec())))
            .collect()
    })
}

fn font_pool() -> &'static SharedFontPool {
    static POOL: OnceLock<SharedFontPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let raw: BTreeMap<String, Vec<u8>> = FONT_FACES
            .iter()
            .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
            .collect();
        build_font_pool(&raw, Some(&[]))
    })
}

/// The page geometry the layout engine is given, in millimetres.
#[derive(Clone, Copy)]
pub(crate) struct PageSetup {
    pub(crate) width_mm: f32,
    pub(crate) height_mm: f32,
    pub(crate) margin_mm: f32,
}

impl PageSetup {
    /// The width of the area inside the margins, in CSS pixels.
    pub(crate) fn content_width_px(self) -> f64 {
        f64::from((self.width_mm - 2.0 * self.margin_mm).max(0.0)) * 96.0 / 25.4
    }

    /// The height of the area inside the margins, in CSS pixels.
    pub(crate) fn content_height_px(self) -> f64 {
        f64::from((self.height_mm - 2.0 * self.margin_mm).max(0.0)) * 96.0 / 25.4
    }
}

/// Why the layout engine did not produce a PDF.
pub(crate) enum RenderError {
    Failed(String),
    TooManyPages { pages: usize, max: usize },
}

pub(crate) fn page_setup(options: &ConversionOptions) -> PageSetup {
    let (width_pt, height_pt) = options.pdf_page_size.dimensions();
    let (width_pt, height_pt) = match options.pdf_orientation {
        PdfOrientation::Portrait => (width_pt, height_pt),
        PdfOrientation::Landscape => (height_pt, width_pt),
    };
    let width_mm = width_pt * 25.4 / 72.0;
    let height_mm = height_pt * 25.4 / 72.0;
    let margin_mm = (options.pdf_margin as f32 * 25.4 / 72.0)
        .min(width_mm.min(height_mm) * 0.4)
        .max(0.0);
    PageSetup {
        width_mm,
        height_mm,
        margin_mm,
    }
}

pub(crate) fn render_html(
    html: &str,
    images: BTreeMap<String, Base64OrRaw>,
    setup: PageSetup,
    title: &str,
) -> Result<Vec<u8>, RenderError> {
    let fonts = vendored_fonts().clone();
    let pool = font_pool().clone();
    let options = GeneratePdfOptions {
        page_width: Some(setup.width_mm),
        page_height: Some(setup.height_mm),
        margin_top: Some(setup.margin_mm),
        margin_right: Some(setup.margin_mm),
        margin_bottom: Some(setup.margin_mm),
        margin_left: Some(setup.margin_mm),
        show_page_numbers: Some(false),
        tagged: Some(true),
        ..Default::default()
    };
    let html = html.to_owned();
    let title = title.to_owned();
    // printpdf 0.14 and azul-layout 0.0.x are young; a panic on a malformed
    // document must become a typed error rather than take the app down.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut warnings = Vec::new();
        let mut document = PdfDocument::from_html_with_cache(
            &html,
            &images,
            &fonts,
            &options,
            &mut warnings,
            Some(pool),
        )
        .map_err(RenderError::Failed)?;
        if document.pages.len() > crate::document::MAX_PDF_PAGES {
            return Err(RenderError::TooManyPages {
                pages: document.pages.len(),
                max: crate::document::MAX_PDF_PAGES,
            });
        }
        document.metadata.info.document_title = title;
        Ok::<Vec<u8>, RenderError>(document.save(&PdfSaveOptions::default(), &mut warnings))
    }));
    match result {
        Ok(result) => result,
        Err(_) => Err(RenderError::Failed(
            "the PDF renderer stopped on a malformed document".to_owned(),
        )),
    }
}

pub(crate) fn escape_xml(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#160;&#160;&#160;&#160;"),
            '\n' | '\r' => out.push(' '),
            character if (character as u32) < 0x20 => {}
            character if matches!(character as u32, 0xFFFE | 0xFFFF) => {}
            character => out.push(character),
        }
    }
    out
}

pub(crate) type PreparedImage = (Vec<u8>, Option<(f64, f64)>);

pub(crate) fn prepare_image(bytes: &[u8]) -> Option<PreparedImage> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((bytes.to_vec(), png_dimensions(bytes)));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        let dimensions = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
            .map(|(width, height)| (width as f64, height as f64));
        return Some((bytes.to_vec(), dimensions));
    }
    if looks_like_svg(bytes) {
        let image = crate::images::rasterize_svg(bytes).ok()?;
        let dimensions = Some((image.width() as f64, image.height() as f64));
        return Some((encode_png(image)?, dimensions));
    }
    let image = crate::images::load_image(bytes, ConversionOptions::default()).ok()?;
    let dimensions = Some((image.width() as f64, image.height() as f64));
    Some((encode_png(image)?, dimensions))
}

pub(crate) fn encode_png(image: image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some(out)
}

fn png_dimensions(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.len() < 24 {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        None
    } else {
        Some((width as f64, height as f64))
    }
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head);
    text.contains("<svg")
}

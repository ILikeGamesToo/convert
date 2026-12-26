// SPDX-License-Identifier: GPL-2.0-or-later

//! PDF page rasterisation.
//!
//! `hayro` interprets a PDF and rasterises each page on the CPU. It is pure
//! Rust with no C library and no external binary, and its default features
//! bundle permissively licensed substitutes for the 14 standard fonts and the
//! predefined CMaps, so a document that embeds no fonts still draws real
//! glyphs.
//!
//! The web app's pdfjs handler renders every page and names the results
//! `<stem>_<page>.<ext>`, zero-based. This module renders in page order and
//! hands each page to the caller, which does the same naming. A page is drawn
//! at one pixel per point, which is the scale pdfjs uses by default.
//!
//! `hayro` cannot decrypt, so an encrypted document is reported as an error
//! rather than rendered.

use crate::error::ConvertError;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::hayro_syntax::object::{Dict, String as PdfString};
use hayro::hayro_interpret::hayro_syntax::page::Page;
use hayro::hayro_interpret::hayro_syntax::{LoadPdfError, Pdf};
use hayro::hayro_interpret::{
    interpret_page, BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image,
    ImageData, ImageDrawProps, InterpreterCache, InterpreterSettings, LumaData, Paint, SoftMask,
    TransformExt,
};
use hayro::kurbo::{BezPath, Point, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::vello_cpu::peniko::ImageAlphaType;
use hayro::vello_cpu::Pixmap;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use hayro_svg::{RenderCache as SvgRenderCache, SvgRenderSettings};
use image::DynamicImage;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The largest page edge this app will rasterise, in pixels. The rasteriser
/// addresses a page with 16-bit coordinates, so a longer edge would be
/// truncated; 8192 points is also 113 inches, far past any real page.
pub(crate) const MAX_PAGE_EDGE: u32 = 8192;

/// The largest page area this app will rasterise, in pixels: 4096 x 4096, or
/// 64 MiB as RGBA. A page is rendered at one pixel per point, so an A0 sheet
/// (841 x 1189) and a 2 m poster both fit comfortably; only a deliberately
/// oversized page hits the limit.
pub(crate) const MAX_PAGE_PIXELS: u64 = 4096 * 4096;

/// Renders every page of a PDF to an RGBA image, one page at a time.
///
/// `emit` receives the zero-based page index and the page image, in page order.
/// It exists so a long document is encoded and released page by page instead of
/// being held in memory as a whole. Returning an error from `emit` stops the
/// render and propagates that error.
pub(crate) fn render_pages<F>(bytes: &[u8], mut emit: F) -> Result<(), ConvertError>
where
    F: FnMut(usize, DynamicImage) -> Result<(), ConvertError>,
{
    render_pages_with_dimensions(bytes, |index, _width, _height, image| emit(index, image))
}

/// Renders every page of a PDF to an RGBA image, also handing the caller the
/// page's own size in points. A package writer needs that size to place the
/// page on a slide; the per-page image targets ignore it.
pub(crate) fn render_pages_with_dimensions<F>(bytes: &[u8], mut emit: F) -> Result<(), ConvertError>
where
    F: FnMut(usize, f32, f32, DynamicImage) -> Result<(), ConvertError>,
{
    let render = || {
        let document = open(bytes)?;
        let cache = RenderCache::new();
        let settings = InterpreterSettings::default();
        let render_settings = RenderSettings::default();
        for (index, page) in document.pages().iter().enumerate() {
            check_page_size(page, index)?;
            let (width, height) = page.render_dimensions();
            let pixmap = hayro::render(
                page,
                &cache,
                &settings,
                &render_settings,
                &PixmapSettings {
                    x_scale: 1.0,
                    y_scale: 1.0,
                    bg_color: WHITE,
                },
            );
            emit(index, width, height, to_image(pixmap)?)?;
        }
        Ok(())
    };
    // The renderer documents panics on malformed input as a known robustness
    // gap. A panic must not take the whole app down, so it is caught here the
    // same way PDF text extraction catches its own.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(render)) {
        Ok(result) => result,
        Err(_) => Err(ConvertError::Pdf(
            "the PDF renderer stopped on a malformed document".to_owned(),
        )),
    }
}

/// The largest side an image embedded in an EPUB may have. A PDF can carry a
/// print-resolution scan; an ebook reader does not need more than this.
const MAX_EBOOK_IMAGE_SIDE: u32 = 1600;

/// The largest decoded image, in pixels, that will be embedded in an EPUB.
const MAX_EBOOK_IMAGE_PIXELS: usize = 16_000_000;

/// One raster image drawn on a PDF page, with its placement in page points
/// (origin at the top-left, y growing downward) and its PNG bytes.
#[derive(Clone)]
pub(crate) struct PdfImage {
    pub(crate) page: usize,
    pub(crate) top: f64,
    pub(crate) left: f64,
    pub(crate) cache_key: u128,
    pub(crate) png: Arc<Vec<u8>>,
}

/// Extracts every raster image drawn on every page of a PDF, in page order.
///
/// The interpreter's `Device` receives the same image draws the rasteriser
/// paints, so a scanned page's picture and an inline logo are both found
/// without re-parsing the content stream. Images are decoded to RGBA and
/// encoded as PNG; an image whose cache key repeats reuses the first PNG.
pub(crate) fn extract_images(bytes: &[u8]) -> Result<Vec<PdfImage>, ConvertError> {
    let extract = || {
        let document = open(bytes)?;
        let cache = InterpreterCache::new();
        let settings = InterpreterSettings::default();
        let mut images = Vec::new();
        let mut encoded: HashMap<u128, Arc<Vec<u8>>> = HashMap::new();
        for (page_index, page) in document.pages().iter().enumerate() {
            let (width, height) = page.render_dimensions();
            let transform = page.initial_transform(true).to_kurbo();
            let mut context = Context::new(
                transform,
                Rect::new(0.0, 0.0, width as f64, height as f64),
                &cache,
                page.xref(),
                settings.clone(),
            );
            let mut device = ImageDevice {
                page: page_index,
                images: &mut images,
                encoded: &mut encoded,
            };
            interpret_page(page, &mut context, &mut device);
        }
        Ok(images)
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(extract)) {
        Ok(result) => result,
        Err(_) => Err(ConvertError::Pdf(
            "the PDF image extractor stopped on a malformed document".to_owned(),
        )),
    }
}

/// One positioned glyph collected from a tagged PDF's marked content.
pub(crate) struct TaggedGlyph {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) font_size: f64,
    pub(crate) advance: f64,
    pub(crate) color: Option<[u8; 4]>,
    pub(crate) text: String,
}

/// The marked-content text and images of one PDF page, keyed by MCID.
#[derive(Default)]
pub(crate) struct TaggedPage {
    pub(crate) glyphs: HashMap<i32, Vec<TaggedGlyph>>,
    pub(crate) images: HashMap<i32, Vec<PdfImage>>,
    pub(crate) actual_text: HashMap<i32, String>,
}

/// Extracts text and images per marked-content ID from every page.
///
/// The structure tree in a tagged PDF points at MCIDs; this collector gives
/// the EPUB writer the content those IDs refer to without re-parsing the
/// content stream. Pages without marked content come back empty.
pub(crate) fn extract_tagged_content(bytes: &[u8]) -> Result<Vec<TaggedPage>, ConvertError> {
    let extract = || {
        let document = open(bytes)?;
        let cache = InterpreterCache::new();
        let settings = InterpreterSettings::default();
        let mut pages: Vec<TaggedPage> = Vec::new();
        let mut encoded: HashMap<u128, Arc<Vec<u8>>> = HashMap::new();
        for (page_index, page) in document.pages().iter().enumerate() {
            let (width, height) = page.render_dimensions();
            let transform = page.initial_transform(true).to_kurbo();
            let mut context = Context::new(
                transform,
                Rect::new(0.0, 0.0, width as f64, height as f64),
                &cache,
                page.xref(),
                settings.clone(),
            );
            pages.push(TaggedPage::default());
            let mut device = TaggedDevice {
                page: page_index,
                pages: &mut pages,
                encoded: &mut encoded,
                mcid_stack: Vec::new(),
                seen: HashSet::new(),
            };
            interpret_page(page, &mut context, &mut device);
        }
        Ok(pages)
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(extract)) {
        Ok(result) => result,
        Err(_) => Err(ConvertError::Pdf(
            "the PDF text extractor stopped on a malformed document".to_owned(),
        )),
    }
}

struct TaggedDevice<'a> {
    page: usize,
    pages: &'a mut Vec<TaggedPage>,
    encoded: &'a mut HashMap<u128, Arc<Vec<u8>>>,
    mcid_stack: Vec<Option<i32>>,
    seen: HashSet<(i32, i64, i64, String)>,
}

impl TaggedDevice<'_> {
    fn current_mcid(&self) -> Option<i32> {
        self.mcid_stack.last().copied().flatten()
    }
}

impl<'pdf> Device<'pdf> for TaggedDevice<'_> {
    fn draw_path(&mut self, _path: &BezPath, _props: DrawProps<'pdf>, _draw_mode: &DrawMode) {}

    fn push_clip_path(&mut self, _clip_path: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _opacity: f32,
        _mask: Option<SoftMask<'pdf>>,
        _blend_mode: BlendMode,
    ) {
    }

    fn draw_glyph_run(
        &mut self,
        glyph_run: &GlyphRun<'_, 'pdf>,
        props: DrawProps<'pdf>,
        _draw_mode: &DrawMode,
    ) {
        let Some(mcid) = self.current_mcid() else {
            return;
        };
        let color = match &props.paint {
            Paint::Color(color) => Some(color.to_rgba().to_rgba8()),
            Paint::Pattern(_) => None,
        };
        for glyph in glyph_run.glyphs() {
            let Some(unicode) = glyph.as_unicode() else {
                continue;
            };
            let text = match unicode {
                BfString::Char(character) => character.to_string(),
                BfString::String(value) => value,
            };
            if text.is_empty() {
                continue;
            }
            let full = props.transform * glyph.transform();
            let origin = full * Point::new(0.0, 0.0);
            let y_axis = full * Point::new(0.0, 1.0);
            let font_size =
                ((y_axis.x - origin.x).powi(2) + (y_axis.y - origin.y).powi(2)).sqrt() * 1000.0;
            let font_size = if font_size.is_finite() && font_size > 0.0 {
                font_size
            } else {
                1.0
            };
            let advance = match &**glyph {
                Glyph::Outline(outline) => outline.advance_width(),
                Glyph::Type3(type3) => type3.advance_width(),
            }
            .map(|width| width as f64 / 1000.0 * font_size)
            .unwrap_or(0.0);
            let key = (
                mcid,
                (origin.x * 100.0).round() as i64,
                (origin.y * 100.0).round() as i64,
                text.clone(),
            );
            if !self.seen.insert(key) {
                continue;
            }
            self.pages[self.page]
                .glyphs
                .entry(mcid)
                .or_default()
                .push(TaggedGlyph {
                    x: origin.x,
                    y: origin.y,
                    font_size,
                    advance,
                    color,
                    text,
                });
        }
    }

    fn draw_image(&mut self, image: Image<'pdf, '_>, props: ImageDrawProps<'pdf>) {
        let Some(mcid) = self.current_mcid() else {
            return;
        };
        let key = image.cache_key();
        let local = Rect::new(0.0, 0.0, image.width() as f64, image.height() as f64);
        let bbox = props.transform.transform_rect_bbox(local);
        if !(bbox.width().is_finite() && bbox.height().is_finite())
            || bbox.width() <= 0.0
            || bbox.height() <= 0.0
        {
            return;
        }
        let page = &mut self.pages[self.page];
        if page
            .images
            .get(&mcid)
            .is_some_and(|images| images.iter().any(|existing| existing.cache_key == key))
        {
            return;
        }
        let png = if let Some(png) = self.encoded.get(&key) {
            Arc::clone(png)
        } else {
            let Some(png) = encode_image(&image) else {
                return;
            };
            let png = Arc::new(png);
            self.encoded.insert(key, Arc::clone(&png));
            png
        };
        page.images.entry(mcid).or_default().push(PdfImage {
            page: self.page,
            top: bbox.y0,
            left: bbox.x0,
            cache_key: key,
            png,
        });
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}

    fn begin_marked_content(&mut self, tag: &[u8], properties: Option<&Dict<'_>>) {
        let mcid = properties.and_then(|properties| properties.get::<i32>(b"MCID"));
        if let (Some(mcid), Some(properties)) = (mcid, properties) {
            if let Some(actual) = properties.get::<PdfString>(b"ActualText") {
                let text = decode_pdf_text(actual.as_bytes());
                if !text.is_empty() {
                    self.pages[self.page].actual_text.insert(mcid, text);
                }
            }
        }
        let inherited = self.current_mcid();
        let current = if tag == b"Artifact" {
            None
        } else {
            mcid.or(inherited)
        };
        self.mcid_stack.push(current);
    }

    fn end_marked_content(&mut self) {
        self.mcid_stack.pop();
    }
}

/// Decodes a PDF text string, honouring the UTF-16 byte-order marks.
pub(crate) fn decode_pdf_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

struct ImageDevice<'a> {
    page: usize,
    images: &'a mut Vec<PdfImage>,
    encoded: &'a mut HashMap<u128, Arc<Vec<u8>>>,
}

impl<'pdf> Device<'pdf> for ImageDevice<'_> {
    fn draw_path(&mut self, _path: &BezPath, _props: DrawProps<'pdf>, _draw_mode: &DrawMode) {}

    fn push_clip_path(&mut self, _clip_path: &ClipPath) {}

    fn push_transparency_group(
        &mut self,
        _opacity: f32,
        _mask: Option<SoftMask<'pdf>>,
        _blend_mode: BlendMode,
    ) {
    }

    fn draw_glyph_run(
        &mut self,
        _glyph_run: &GlyphRun<'_, 'pdf>,
        _props: DrawProps<'pdf>,
        _draw_mode: &DrawMode,
    ) {
    }

    fn draw_image(&mut self, image: Image<'pdf, '_>, props: ImageDrawProps<'pdf>) {
        if self.images.len() >= crate::html_pdf::MAX_IMAGES {
            return;
        }
        let key = image.cache_key();
        let local = Rect::new(0.0, 0.0, image.width() as f64, image.height() as f64);
        let bbox = props.transform.transform_rect_bbox(local);
        if !(bbox.width().is_finite() && bbox.height().is_finite())
            || bbox.width() <= 0.0
            || bbox.height() <= 0.0
        {
            return;
        }
        let png = if let Some(png) = self.encoded.get(&key) {
            Arc::clone(png)
        } else {
            let Some(png) = encode_image(&image) else {
                return;
            };
            let png = Arc::new(png);
            self.encoded.insert(key, Arc::clone(&png));
            png
        };
        self.images.push(PdfImage {
            page: self.page,
            top: bbox.y0,
            left: bbox.x0,
            cache_key: key,
            png,
        });
    }

    fn pop_clip(&mut self) {}

    fn pop_transparency_group(&mut self) {}
}

fn encode_image(image: &Image<'_, '_>) -> Option<Vec<u8>> {
    let rgba = match image {
        Image::Raster(raster) => {
            let mut rgba = None;
            raster.with_rgba(
                |data, alpha| {
                    rgba = raster_to_rgba(&data, alpha.as_ref());
                },
                Some((MAX_EBOOK_IMAGE_SIDE, MAX_EBOOK_IMAGE_SIDE)),
            );
            rgba?
        }
        Image::Stencil(stencil) => {
            let mut rgba = None;
            stencil.with_stencil(
                |luma, paint| {
                    if let Paint::Color(color) = paint {
                        rgba = stencil_to_rgba(&luma, color.to_rgba().to_rgba8());
                    }
                },
                Some((MAX_EBOOK_IMAGE_SIDE, MAX_EBOOK_IMAGE_SIDE)),
            );
            rgba?
        }
    };
    let dynamic = DynamicImage::ImageRgba8(rgba);
    let dynamic = if dynamic.width().max(dynamic.height()) > MAX_EBOOK_IMAGE_SIDE {
        dynamic.resize(
            MAX_EBOOK_IMAGE_SIDE,
            MAX_EBOOK_IMAGE_SIDE,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        dynamic
    };
    crate::html_pdf::encode_png(dynamic)
}

fn raster_to_rgba(data: &ImageData, alpha: Option<&LumaData>) -> Option<image::RgbaImage> {
    let (width, height) = match data {
        ImageData::Rgb(rgb) => (rgb.width, rgb.height),
        ImageData::Luma(luma) => (luma.width, luma.height),
    };
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if pixel_count > MAX_EBOOK_IMAGE_PIXELS {
        return None;
    }
    let alpha_data = alpha
        .filter(|alpha| alpha.width == width && alpha.height == height)
        .map(|alpha| alpha.data.as_slice());
    let mut pixels = Vec::with_capacity(pixel_count * 4);
    match data {
        ImageData::Rgb(rgb) => {
            if rgb.data.len() < pixel_count * 3 {
                return None;
            }
            for index in 0..pixel_count {
                let base = index * 3;
                pixels.extend_from_slice(&[
                    rgb.data[base],
                    rgb.data[base + 1],
                    rgb.data[base + 2],
                    alpha_data.map_or(255, |alpha| alpha[index]),
                ]);
            }
        }
        ImageData::Luma(luma) => {
            if luma.data.len() < pixel_count {
                return None;
            }
            for index in 0..pixel_count {
                let value = luma.data[index];
                pixels.extend_from_slice(&[
                    value,
                    value,
                    value,
                    alpha_data.map_or(255, |alpha| alpha[index]),
                ]);
            }
        }
    }
    image::RgbaImage::from_raw(width, height, pixels)
}

fn stencil_to_rgba(luma: &LumaData, color: [u8; 4]) -> Option<image::RgbaImage> {
    let (width, height) = (luma.width, luma.height);
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = (width as usize).checked_mul(height as usize)?;
    if pixel_count > MAX_EBOOK_IMAGE_PIXELS || luma.data.len() < pixel_count {
        return None;
    }
    let mut pixels = Vec::with_capacity(pixel_count * 4);
    for &mask in &luma.data[..pixel_count] {
        let alpha = ((u16::from(mask) * u16::from(color[3])) / 255) as u8;
        pixels.extend_from_slice(&[color[0], color[1], color[2], alpha]);
    }
    image::RgbaImage::from_raw(width, height, pixels)
}

/// The number of pages in a PDF, without rendering any of them.
///
/// Reading the page tree costs far less than drawing a page, so a caller can
/// size a progress bar before the first page is rendered. An encrypted or
/// unreadable document reports the same error `render_pages` would.
pub(crate) fn page_count(bytes: &[u8]) -> Result<usize, ConvertError> {
    Ok(open(bytes)?.pages().len())
}

/// Writes every page of a PDF as a standalone SVG document, one page at a time.
///
/// `emit` receives the zero-based page index and the SVG text, in page order.
/// Returning an error from `emit` stops the conversion and propagates that
/// error. The page is drawn on an opaque white background, matching the raster
/// path, so a page that leans on transparency still reads as paper.
pub(crate) fn render_svg_pages<F>(bytes: &[u8], mut emit: F) -> Result<(), ConvertError>
where
    F: FnMut(usize, String) -> Result<(), ConvertError>,
{
    render_svg_pages_with_dimensions(bytes, |index, _width, _height, svg| emit(index, svg))
}

/// Writes every page of a PDF as a standalone SVG document, also handing the
/// caller the page's own size in points. A package writer needs that size to
/// place the page on a sheet; the standalone SVG target ignores it.
pub(crate) fn render_svg_pages_with_dimensions<F>(
    bytes: &[u8],
    mut emit: F,
) -> Result<(), ConvertError>
where
    F: FnMut(usize, f32, f32, String) -> Result<(), ConvertError>,
{
    let render = || {
        let document = open(bytes)?;
        let cache = SvgRenderCache::new();
        let settings = InterpreterSettings::default();
        let render_settings = SvgRenderSettings {
            bg_color: [255, 255, 255, 255],
        };
        for (index, page) in document.pages().iter().enumerate() {
            let (width, height) = page.render_dimensions();
            if !(width.is_finite() && height.is_finite()) || width < 1.0 || height < 1.0 {
                return Err(ConvertError::Pdf(format!(
                    "page {} has no usable size ({width} x {height})",
                    index + 1
                )));
            }
            emit(
                index,
                width,
                height,
                hayro_svg::convert(page, &cache, &settings, &render_settings),
            )?;
        }
        Ok(())
    };
    // The SVG backend documents panics on malformed input as a known gap, the
    // same as the rasteriser, so it is caught at the same boundary.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(render)) {
        Ok(result) => result,
        Err(_) => Err(ConvertError::Pdf(
            "the SVG renderer stopped on a malformed document".to_owned(),
        )),
    }
}

fn open(bytes: &[u8]) -> Result<Pdf, ConvertError> {
    Pdf::new(bytes.to_vec()).map_err(|error| match error {
        LoadPdfError::Decryption(_) => ConvertError::PdfEncrypted,
        LoadPdfError::Invalid => {
            ConvertError::Pdf("the file is not a PDF this app can read".to_owned())
        }
    })
}

/// Rejects a page the rasteriser cannot address before it is rendered.
fn check_page_size(page: &Page<'_>, index: usize) -> Result<(), ConvertError> {
    let (width, height) = page.render_dimensions();
    let too_large = !(width.is_finite() && height.is_finite())
        || width < 1.0
        || height < 1.0
        || width > MAX_PAGE_EDGE as f32
        || height > MAX_PAGE_EDGE as f32
        || width as f64 * height as f64 > MAX_PAGE_PIXELS as f64;
    if too_large {
        return Err(ConvertError::PdfPageTooLarge {
            page: index + 1,
            width,
            height,
        });
    }
    Ok(())
}

/// Turns a rendered page into an image. The page was drawn onto an opaque white
/// background, so the alpha channel is 255 everywhere and the image is opaque.
fn to_image(pixmap: Pixmap) -> Result<DynamicImage, ConvertError> {
    let width = u32::from(pixmap.width());
    let height = u32::from(pixmap.height());
    let pixels = pixmap.take_rgba8(ImageAlphaType::Alpha);
    image::RgbaImage::from_raw(width, height, pixels)
        .map(DynamicImage::ImageRgba8)
        .ok_or_else(|| {
            ConvertError::Pdf(format!(
                "the renderer returned a {width} x {height} page with the wrong pixel count"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::OutputFormat;
    use pdf_writer::{Content, Pdf, Rect, Ref};

    /// A PDF with one page per size, each page carrying a 40 x 40 point black
    /// rectangle whose lower-left corner sits at (20, 20). Small enough to
    /// assert on individual pixels and large enough to survive anti-aliasing.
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

    /// A password-protected PDF with the standard 40-bit security handler. The
    /// owner and user strings are zeroed, so no password matches and hayro
    /// reports the document as password-protected rather than corrupt. The
    /// cross-reference table is written by hand so its offsets stay exact.
    fn encrypted_pdf() -> Vec<u8> {
        let mut out = Vec::new();
        let mut offsets = Vec::new();
        out.extend_from_slice(b"%PDF-1.7\n");
        let objects: [&[u8]; 4] = [
            b"<< /Type /Catalog /Pages 2 0 R >>",
            b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] >>",
            b"<< /Filter /Standard /V 1 /R 2 /O <0000000000000000000000000000000000000000000000000000000000000000> /U <0000000000000000000000000000000000000000000000000000000000000000> /P -1 >>",
        ];
        for (index, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n", index + 1).as_bytes());
            out.extend_from_slice(body);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
        out.extend_from_slice(b"0000000000 65535 f \n");
        for offset in &offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R /Encrypt 4 0 R /ID [<00> <00>] >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    fn render_all(bytes: &[u8]) -> Result<Vec<DynamicImage>, ConvertError> {
        let mut pages = Vec::new();
        render_pages(bytes, |_, image| {
            pages.push(image);
            Ok(())
        })?;
        Ok(pages)
    }

    #[test]
    fn renders_a_page_to_an_image() {
        let pages = render_all(&sample_pdf(&[(200.0, 100.0)])).unwrap();
        assert_eq!(pages.len(), 1);
        let image = &pages[0];
        assert_eq!((image.width(), image.height()), (200, 100));
        let rgba = image.to_rgba8();
        // PDF coordinates put the rectangle at (20, 20) to (60, 60), so in the
        // image it spans columns 20..60 and rows 40..80 counted from the top.
        assert_eq!(rgba.get_pixel(40, 60).0, [0, 0, 0, 255]);
        assert_eq!(rgba.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }

    #[test]
    fn renders_every_page_of_a_multi_page_pdf() {
        let mut indices = Vec::new();
        let mut sizes = Vec::new();
        render_pages(
            &sample_pdf(&[(200.0, 100.0), (100.0, 50.0)]),
            |index, image| {
                indices.push(index);
                sizes.push((image.width(), image.height()));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(indices, [0, 1]);
        assert_eq!(sizes, [(200, 100), (100, 50)]);
    }

    #[test]
    fn rasterises_a_pdf_this_app_wrote() {
        // The text writer uses Courier without embedding it, so this also
        // proves the bundled standard-font substitute renders real glyphs.
        let pdf = crate::document::text_to_pdf(
            b"Hello, rasteriser.",
            crate::options::ConversionOptions::default(),
        )
        .unwrap();
        let files = crate::convert::convert_bytes("notes.pdf", &pdf, OutputFormat::Png).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.to_string_lossy(), "notes_0.png");
        assert!(files[0].bytes.starts_with(b"\x89PNG"));
    }

    /// A page written by Chrome's PDF backend from `testdata/pdf-source.html`:
    /// an A4 page of subset-embedded Abel text, a coloured inline SVG and a
    /// bordered table. Chrome's writer is the shape of PDF real users hand this
    /// app, so this pins glyph rendering against a document no code in this
    /// crate produced.
    #[test]
    fn rasters_a_chrome_written_pdf() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-chrome.pdf");
        let bytes = std::fs::read(path).unwrap();
        let pages = render_all(&bytes).unwrap();
        assert_eq!(pages.len(), 1);
        let image = &pages[0];
        // A4 is 594.96 x 841.92 points, and both pdfjs and this module floor the
        // page size to whole pixels, so the render is 594 x 841.
        assert_eq!((image.width(), image.height()), (594, 841));
        let rgba = image.to_rgba8();
        let (mut ink, mut accent, mut distinct) = (0u32, 0u32, std::collections::HashSet::new());
        for pixel in rgba.pixels() {
            let [r, g, b, a] = pixel.0;
            assert_eq!(a, 255, "the page background must be opaque");
            if r < 240 || g < 240 || b < 240 {
                ink += 1;
            }
            if r.abs_diff(0xb3) <= 2 && g.abs_diff(0x26) <= 2 && b.abs_diff(0x1e) <= 2 {
                accent += 1;
            }
            distinct.insert(pixel.0);
        }
        let total = image.width() * image.height();
        assert!(
            ink * 20 > total,
            "expected the page to carry text and vector ink, found {ink} of {total} pixels"
        );
        assert!(
            accent > 100,
            "expected the accent red to survive, found {accent} pixels"
        );
        assert!(
            distinct.len() > 50,
            "expected anti-aliased glyphs, found only {} colours",
            distinct.len()
        );
    }

    #[test]
    fn names_rasterised_pages_like_the_web_handler() {
        let files = crate::convert::convert_bytes(
            "report.pdf",
            &sample_pdf(&[(200.0, 100.0), (100.0, 50.0)]),
            OutputFormat::Png,
        )
        .unwrap();
        let names: Vec<String> = files
            .iter()
            .map(|file| file.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["report_0.png", "report_1.png"]);
        assert!(files.iter().all(|file| file.bytes.starts_with(b"\x89PNG")));
    }

    fn render_svg_all(bytes: &[u8]) -> Result<Vec<String>, ConvertError> {
        let mut pages = Vec::new();
        render_svg_pages(bytes, |_, svg| {
            pages.push(svg);
            Ok(())
        })?;
        Ok(pages)
    }

    #[test]
    fn counts_the_pages_of_a_multi_page_pdf() {
        let bytes = sample_pdf(&[(200.0, 100.0), (100.0, 50.0)]);
        assert_eq!(page_count(&bytes).unwrap(), 2);
        assert!(matches!(
            page_count(&encrypted_pdf()),
            Err(ConvertError::PdfEncrypted)
        ));
    }

    #[test]
    fn writes_an_svg_page_per_pdf_page() {
        let bytes = sample_pdf(&[(200.0, 100.0), (100.0, 50.0)]);
        let files =
            crate::convert::convert_bytes("report.pdf", &bytes, OutputFormat::SvgPage).unwrap();
        let names: Vec<String> = files
            .iter()
            .map(|file| file.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["report_0.svg", "report_1.svg"]);

        let pages = render_svg_all(&bytes).unwrap();
        assert_eq!(pages.len(), 2);
        for (page, expected) in pages.iter().zip(["0 0 200 100", "0 0 100 50"]) {
            assert!(page.starts_with("<svg"), "expected an SVG document: {page}");
            assert!(
                page.contains(&format!("viewBox=\"{expected}\"")),
                "expected the page's own point size as the viewBox: {page}"
            );
            // The rectangle stays geometry: the source's black fill is written
            // as a colour, not sampled into a bitmap.
            assert!(
                page.contains("fill=\"#000000\""),
                "expected vector ink: {page}"
            );
            assert!(
                !page.contains("<image"),
                "expected no raster fallback: {page}"
            );
        }
    }

    #[test]
    fn rejects_an_encrypted_pdf() {
        let error = render_all(&encrypted_pdf()).unwrap_err();
        assert!(
            matches!(error, ConvertError::PdfEncrypted),
            "expected PdfEncrypted, got {error:?}"
        );
    }

    #[test]
    fn rejects_a_truncated_pdf() {
        let error = render_all(b"%PDF-1.7\nthis is not a pdf").unwrap_err();
        assert!(
            matches!(error, ConvertError::Pdf(_)),
            "expected Pdf, got {error:?}"
        );
    }

    #[test]
    fn rejects_an_oversized_page() {
        let error = render_all(&sample_pdf(&[(5000.0, 5000.0)])).unwrap_err();
        assert!(
            matches!(
                error,
                ConvertError::PdfPageTooLarge {
                    page: 1,
                    width: 5000.0,
                    height: 5000.0
                }
            ),
            "expected PdfPageTooLarge, got {error:?}"
        );
    }
}

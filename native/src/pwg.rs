// SPDX-License-Identifier: GPL-2.0-or-later

//! PWG raster printer documents, matching MuPDF's `output-pwg.c`.
//!
//! A PWG raster file starts with the 4-byte `RaS2` signature and then holds one
//! 1796-byte page header per page followed by the compressed raster rows. The
//! header is the CUPS raster v3 page header; the fields MuPDF leaves zero stay
//! zero here because the site's `mupdf` handler calls `DocumentWriter(..., "pwg",
//! "")` with no options, and MuPDF 1.28 writes the same header. Pages are
//! rendered at 72 dpi in sRGB (24 bits per pixel) and each row is encoded with
//! the PackBits-like scheme MuPDF's band writer uses: a repeat count byte for
//! the number of equal rows, then runs of repeated or literal pixels.

use crate::error::ConvertError;
use crate::options::ConversionOptions;
use image::DynamicImage;

const FILE_SIGNATURE: &[u8; 4] = b"RaS2";
const PAGE_HEADER_SIZE: usize = 1796;
const RESOLUTION: i32 = 72;
/// CUPS color space code 19: sRGB, 24 bits per pixel.
const COLOR_SPACE_SRGB: i32 = 19;
const BITS_PER_COLOR: i32 = 8;
const BITS_PER_PIXEL: i32 = 24;
const BYTES_PER_PIXEL: usize = 3;

struct Page {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

/// Writes a single image as a one-page PWG raster at 72 dpi, so one pixel is
/// one point, flattened onto the configured image background.
pub(crate) fn from_image(
    image: &DynamicImage,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return Err(ConvertError::Pdf(
            "the image has no pixels to write to PWG".to_owned(),
        ));
    }
    let rgb = crate::document::flatten_to_rgb(image, options.image_background);
    write_pages(&[Page { width, height, rgb }])
}

/// Renders every page of a PDF and writes them as one multi-page PWG raster.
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
            "the PDF has no pages to write to PWG".to_owned(),
        ));
    }
    write_pages(&pages)
}

fn write_pages(pages: &[Page]) -> Result<Vec<u8>, ConvertError> {
    let mut out = Vec::new();
    out.extend_from_slice(FILE_SIGNATURE);
    for page in pages {
        let header = page_header(page.width, page.height)?;
        let expected = (page.width as usize)
            .checked_mul(page.height as usize)
            .and_then(|pixels| pixels.checked_mul(BYTES_PER_PIXEL))
            .ok_or_else(|| ConvertError::Pdf("the PWG page is too large".to_owned()))?;
        if page.rgb.len() < expected {
            return Err(ConvertError::Pdf(
                "a PWG page has fewer pixels than its size".to_owned(),
            ));
        }
        out.extend_from_slice(&header);
        write_raster(&mut out, page);
    }
    Ok(out)
}

fn page_header(width: u32, height: u32) -> Result<[u8; PAGE_HEADER_SIZE], ConvertError> {
    let width_i32 = i32::try_from(width)
        .map_err(|_| ConvertError::Pdf("the PWG page is too wide".to_owned()))?;
    let height_i32 = i32::try_from(height)
        .map_err(|_| ConvertError::Pdf("the PWG page is too tall".to_owned()))?;
    let bytes_per_line = width_i32
        .checked_mul(BITS_PER_PIXEL)
        .and_then(|bits| bits.checked_add(7))
        .map(|bits| bits / 8)
        .ok_or_else(|| ConvertError::Pdf("the PWG row is too wide".to_owned()))?;
    fn put(header: &mut [u8; PAGE_HEADER_SIZE], offset: usize, value: i32) {
        header[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let mut header = [0_u8; PAGE_HEADER_SIZE];
    // Horizontal and vertical resolution in dpi.
    put(&mut header, 276, RESOLUTION);
    put(&mut header, 280, RESOLUTION);
    // Page size in points: pixels * 72 / resolution, which is the pixel size
    // at 72 dpi.
    put(&mut header, 352, width_i32 * 72 / RESOLUTION);
    put(&mut header, 356, height_i32 * 72 / RESOLUTION);
    // Page image in pixels.
    put(&mut header, 372, width_i32);
    put(&mut header, 376, height_i32);
    put(&mut header, 380, 0); // media type number
    put(&mut header, 384, BITS_PER_COLOR);
    put(&mut header, 388, BITS_PER_PIXEL);
    put(&mut header, 392, bytes_per_line);
    put(&mut header, 396, 0); // chunky pixels
    put(&mut header, 400, COLOR_SPACE_SRGB);
    put(&mut header, 404, 0); // compression
    put(&mut header, 408, 0); // row count
    put(&mut header, 412, 0); // row feed
    put(&mut header, 416, 0); // row step
                              // MuPDF 1.28 writes `bpp >> 8` here, which is zero for 24-bit RGB; the
                              // site's PWG output carries the same value.
    put(&mut header, 420, 0); // number of colors
    put(&mut header, 452, 1); // total page count
    put(&mut header, 456, 1); // cross-feed transform
    put(&mut header, 460, 1); // feed transform
    put(&mut header, 464, 0); // image box left
    put(&mut header, 468, 0); // image box top
    put(&mut header, 472, width_i32); // image box right
    put(&mut header, 476, height_i32); // image box bottom
    Ok(header)
}

fn write_raster(out: &mut Vec<u8>, page: &Page) {
    let width = page.width as usize;
    let height = page.height as usize;
    let row_bytes = width * BYTES_PER_PIXEL;
    let row = |y: usize| &page.rgb[y * row_bytes..(y + 1) * row_bytes];
    let mut y = 0;
    while y < height {
        let mut yrep = 1;
        while yrep < 256 && y + yrep < height && row(y) == row(y + yrep) {
            yrep += 1;
        }
        out.push((yrep - 1) as u8);
        write_row(out, row(y), width);
        y += yrep;
    }
}

/// Encodes one row the way MuPDF's `pwg_write_band` does. Control bytes 0..127
/// start a run of that many plus one repeated pixels, and 130..255 start a
/// literal run of `257 - control` pixels.
fn write_row(out: &mut Vec<u8>, row: &[u8], width: usize) {
    let pixel = |x: usize| &row[x * BYTES_PER_PIXEL..(x + 1) * BYTES_PER_PIXEL];
    let mut x = 0;
    while x < width {
        let mut d = 1;
        while d < 128 && x + d < width && pixel(x + d - 1) != pixel(x + d) {
            d += 1;
        }
        if d == 1 {
            let mut xrep = 1;
            while xrep < 128 && x + xrep < width && pixel(x) == pixel(x + xrep) {
                xrep += 1;
            }
            out.push((xrep - 1) as u8);
            out.extend_from_slice(pixel(x));
            x += xrep;
        } else {
            out.push((257 - d) as u8);
            out.extend_from_slice(&row[x * BYTES_PER_PIXEL..(x + d) * BYTES_PER_PIXEL]);
            x += d;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use std::path::PathBuf;

    fn read_i32(header: &[u8], offset: usize) -> i32 {
        i32::from_be_bytes(header[offset..offset + 4].try_into().unwrap())
    }

    /// Decodes the PWG pages back into RGB rasters, checking the same layout
    /// the writer produces.
    fn decode(bytes: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
        assert_eq!(&bytes[..4], FILE_SIGNATURE);
        let mut offset = 4;
        let mut pages = Vec::new();
        while offset < bytes.len() {
            let header = &bytes[offset..offset + PAGE_HEADER_SIZE];
            offset += PAGE_HEADER_SIZE;
            let width = read_i32(header, 372) as usize;
            let height = read_i32(header, 376) as usize;
            let row_bytes = width * BYTES_PER_PIXEL;
            let mut rgb = Vec::with_capacity(row_bytes * height);
            let mut y = 0;
            while y < height {
                let yrep = usize::from(bytes[offset]) + 1;
                offset += 1;
                let mut row = Vec::with_capacity(row_bytes);
                while row.len() < row_bytes {
                    let control = bytes[offset];
                    offset += 1;
                    if control < 128 {
                        let count = usize::from(control) + 1;
                        let pixel = &bytes[offset..offset + BYTES_PER_PIXEL];
                        offset += BYTES_PER_PIXEL;
                        for _ in 0..count {
                            row.extend_from_slice(pixel);
                        }
                    } else {
                        let count = 257 - usize::from(control);
                        row.extend_from_slice(&bytes[offset..offset + count * BYTES_PER_PIXEL]);
                        offset += count * BYTES_PER_PIXEL;
                    }
                }
                assert_eq!(row.len(), row_bytes);
                for _ in 0..yrep {
                    rgb.extend_from_slice(&row);
                }
                y += yrep;
            }
            pages.push((width as u32, height as u32, rgb));
        }
        pages
    }

    #[test]
    fn writes_the_mupdf_header_and_packbits_raster() {
        let pixels = vec![
            255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 0, // red red blue green
            255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 255, 0, // repeated row
            255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, // white black black black
        ];
        let image =
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(4, 3, pixels.clone()).unwrap());
        let bytes = from_image(&image, ConversionOptions::default()).unwrap();
        assert_eq!(&bytes[..4], b"RaS2");
        let header = &bytes[4..4 + PAGE_HEADER_SIZE];
        assert_eq!(read_i32(header, 276), 72);
        assert_eq!(read_i32(header, 280), 72);
        assert_eq!(read_i32(header, 352), 4);
        assert_eq!(read_i32(header, 356), 3);
        assert_eq!(read_i32(header, 372), 4);
        assert_eq!(read_i32(header, 376), 3);
        assert_eq!(read_i32(header, 384), 8);
        assert_eq!(read_i32(header, 388), 24);
        assert_eq!(read_i32(header, 392), 12);
        assert_eq!(read_i32(header, 396), 0);
        assert_eq!(read_i32(header, 400), 19);
        assert_eq!(read_i32(header, 404), 0);
        assert_eq!(read_i32(header, 420), 0);
        assert_eq!(read_i32(header, 452), 1);
        assert_eq!(read_i32(header, 456), 1);
        assert_eq!(read_i32(header, 460), 1);
        assert_eq!(read_i32(header, 472), 4);
        assert_eq!(read_i32(header, 476), 3);
        // The first two rows repeat, so their repeat byte is 1; the third row
        // is different and carries repeat byte 0.
        assert_eq!(bytes[4 + PAGE_HEADER_SIZE], 1);
        let pages = decode(&bytes);
        assert_eq!(pages.len(), 1);
        assert_eq!((pages[0].0, pages[0].1), (4, 3));
        assert_eq!(pages[0].2, pixels);
    }

    #[test]
    fn flattens_alpha_onto_the_image_background() {
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            1,
            image::Rgba([200, 100, 50, 0]),
        ));
        let options = ConversionOptions {
            image_background: [10, 20, 30],
            ..ConversionOptions::default()
        };
        let bytes = from_image(&image, options).unwrap();
        let pages = decode(&bytes);
        assert_eq!(pages[0].2, vec![10, 20, 30, 10, 20, 30]);
    }

    #[test]
    fn converts_png_to_pwg() {
        let png = crate::test_support::png_fixture();
        let pwg = convert_bytes("photo.png", &png, OutputFormat::Pwg).unwrap();
        assert_eq!(pwg[0].name, PathBuf::from("photo.pwg"));
        let pages = decode(&pwg[0].bytes);
        assert_eq!(pages.len(), 1);
        assert_eq!((pages[0].0, pages[0].1), (2, 2));
        assert_eq!(pages[0].2, [20, 40, 60].repeat(4));
    }

    #[test]
    fn converts_each_pdf_page_into_one_pwg_file() {
        use pdf_writer::{Content, Pdf, Rect, Ref};
        let mut pdf = Pdf::new();
        let catalog_id = Ref::new(1);
        let pages_id = Ref::new(2);
        pdf.catalog(catalog_id).pages(pages_id);
        pdf.pages(pages_id)
            .kids([Ref::new(3), Ref::new(5)])
            .count(2);
        for (page_id, content_id, width, height) in [
            (Ref::new(3), Ref::new(4), 20.0_f32, 10.0_f32),
            (Ref::new(5), Ref::new(6), 10.0_f32, 20.0_f32),
        ] {
            let mut content = Content::new();
            content.set_fill_color([0.0, 0.0, 0.0]);
            content.rect(2.0, 2.0, 4.0, 4.0);
            content.fill_nonzero();
            let content = content.finish();
            pdf.page(page_id)
                .parent(pages_id)
                .media_box(Rect::new(0.0, 0.0, width, height))
                .contents(content_id);
            pdf.stream(content_id, &content);
        }
        let bytes = pdf.finish();
        let pwg = convert_bytes("report.pdf", &bytes, OutputFormat::Pwg).unwrap();
        assert_eq!(pwg[0].name, PathBuf::from("report.pwg"));
        let pages = decode(&pwg[0].bytes);
        assert_eq!(pages.len(), 2);
        assert_eq!((pages[0].0, pages[0].1), (20, 10));
        assert_eq!((pages[1].0, pages[1].1), (10, 20));
        // The filled rectangle is black, the page around it is white.
        assert_eq!(&pages[0].2[..3], &[255, 255, 255]);
    }
}

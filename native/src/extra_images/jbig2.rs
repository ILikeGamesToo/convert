// SPDX-License-Identifier: GPL-2.0-or-later

//! Standalone JBIG2 (`.jb2`) bi-level images, decoded by `hayro-jbig2`.
//!
//! JBIG2 is the bi-level codec PDF uses for scanned text. A standalone file
//! starts with the eight-byte file header and holds one or more pages; this
//! decoder reads the first page and expands its black/white pixels into an
//! 8-bit grayscale image, which every image target then handles like any other
//! raster input.

use super::{check_dimensions, decode_error};
use crate::error::ConvertError;
use image::{DynamicImage, GrayImage};

const MAGIC: [u8; 8] = [0x97, 0x4A, 0x42, 0x32, 0x0D, 0x0A, 0x1A, 0x0A];

pub(super) fn is_jbig2(bytes: &[u8]) -> bool {
    bytes.starts_with(&MAGIC)
}

pub(super) fn decode(
    input: &[u8],
    extension: Option<&str>,
) -> Result<Option<DynamicImage>, ConvertError> {
    if !is_jbig2(input) && extension != Some("jb2") {
        return Ok(None);
    }
    if !is_jbig2(input) {
        return Err(decode_error(
            "jb2",
            "the file does not start with the JBIG2 file header",
        ));
    }
    let file = hayro_jbig2::File::new(input, &hayro_jbig2::DecodeSettings::default())
        .map_err(|error| decode_error("jb2", error.to_string()))?;
    let page = file
        .page(0)
        .ok_or_else(|| decode_error("jb2", "the JBIG2 file has no pages"))?;
    let width = page.width();
    let height = page.height();
    check_dimensions("jb2", width, height)?;
    let mut pixels = vec![255u8; width as usize * height as usize];

    struct LumaDecoder<'a> {
        pixels: &'a mut [u8],
        position: usize,
    }

    impl hayro_jbig2::Decoder for LumaDecoder<'_> {
        fn push_pixel(&mut self, black: bool) {
            if self.position < self.pixels.len() {
                self.pixels[self.position] = if black { 0 } else { 255 };
                self.position += 1;
            }
        }

        fn push_pixel_chunk(&mut self, black: bool, chunk_count: u32) {
            let count = (chunk_count as usize).saturating_mul(8);
            let end = self.position.saturating_add(count).min(self.pixels.len());
            if self.position < end {
                self.pixels[self.position..end].fill(if black { 0 } else { 255 });
                self.position = end;
            }
        }

        fn next_line(&mut self) {}
    }

    let mut decoder = LumaDecoder {
        pixels: &mut pixels,
        position: 0,
    };
    page.decode(&mut decoder)
        .map_err(|error| decode_error("jb2", error.to_string()))?;
    let image = GrayImage::from_raw(width, height, pixels)
        .ok_or_else(|| decode_error("jb2", "the decoded JBIG2 bitmap does not match its size"))?;
    Ok(Some(DynamicImage::ImageLuma8(image)))
}

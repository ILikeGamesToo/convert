// SPDX-License-Identifier: GPL-2.0-or-later

//! Pure-Rust codecs for the ImageMagick-listed image formats that the `image`
//! crate does not cover.
//!
//! The website reads these through ImageMagick's WASM build. Each decoder here
//! is either a small pure-Rust crate or a direct parser for the format, so the
//! native app stays offline and adds no C dependency. The dispatch is split by
//! kind: `crates` wraps the published codecs, `containers` handles the
//! container formats (icons, cursors, Krita archives, camera raw previews),
//! `raw` holds the flat raster formats, and `text` holds the text-based ones.

use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::images::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use crate::input_format::InputFormat;
use crate::options::ConversionOptions;
use image::DynamicImage;

mod bruh;
mod containers;
mod crates;
mod goldsrc;
mod jbig2;
mod mpc;
mod pcl;
mod postscript;
mod raw;
#[cfg(test)]
mod tests;
mod text;
mod vtf;
mod xps;

/// Decodes one of the extra formats, or returns `None` when the bytes are not
/// one of them. `extension` is consulted for formats without a magic number.
pub(crate) fn decode(
    input: &[u8],
    extension: Option<&str>,
) -> Result<Option<DynamicImage>, ConvertError> {
    if extension == Some("piskel") || crate::piskel::is_piskel(input) {
        return crate::piskel::decode(input).map(Some);
    }
    if extension == Some("bruh") {
        return bruh::decode(input).map(Some);
    }
    if let Some(image) = jbig2::decode(input, extension)? {
        return Ok(Some(image));
    }
    if let Some(image) = crates::decode(input, extension)? {
        return Ok(Some(image));
    }
    if let Some(image) = containers::decode(input, extension)? {
        return Ok(Some(image));
    }
    if let Some(image) = raw::decode(input, extension)? {
        return Ok(Some(image));
    }
    if let Some(image) = text::decode(input, extension)? {
        return Ok(Some(image));
    }
    if matches!(extension, Some("eps" | "ps" | "epi")) {
        return postscript::decode_ps(input, extension.unwrap_or("ps")).map(Some);
    }
    if matches!(extension, Some("pfa" | "pfb")) || postscript::is_type1(input) {
        return postscript::decode_type1(input, extension.unwrap_or("pfa")).map(Some);
    }
    if extension == Some("xps") || xps::is_xps(input) {
        return xps::decode(input).map(Some);
    }
    if extension == Some("pcl") || pcl::is_pcl(input) {
        return pcl::decode(input).map(Some);
    }
    if input.starts_with(b"VTF\0") {
        return vtf::decode(input).map(Some);
    }
    Ok(None)
}

/// Encodes one of the extra output formats, or returns `None` when `target` is
/// handled by the existing image encoders.
pub(crate) fn encode(
    image: &DynamicImage,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    if !is_extra_output(target) {
        return Ok(None);
    }
    let image = if target.uses_image_background() {
        crate::images::flatten_image(image.clone(), options.image_background)
    } else {
        image.clone()
    };
    if let Some(bytes) = crates::encode(&image, target, options)? {
        return Ok(Some(bytes));
    }
    if let Some(bytes) = containers::encode(&image, target, options)? {
        return Ok(Some(bytes));
    }
    if let Some(bytes) = raw::encode(&image, target, options)? {
        return Ok(Some(bytes));
    }
    if let Some(bytes) = text::encode(&image, target, options)? {
        return Ok(Some(bytes));
    }
    if target == OutputFormat::Pcl {
        return Ok(Some(pcl::encode(&image)));
    }
    if target == OutputFormat::Bruh {
        return Ok(Some(bruh::encode(&image)));
    }
    if target == OutputFormat::GoldSrcBmp {
        return goldsrc::encode(&image).map(Some);
    }
    Ok(None)
}

/// Whether `target` is one of the formats this module writes.
pub(crate) fn is_extra_output(target: OutputFormat) -> bool {
    matches!(
        target,
        OutputFormat::Exr
            | OutputFormat::Jp2
            | OutputFormat::J2k
            | OutputFormat::J2c
            | OutputFormat::Jpc
            | OutputFormat::Jpm
            | OutputFormat::Jpt
            | OutputFormat::Jps
            | OutputFormat::Pcx
            | OutputFormat::Xpm
            | OutputFormat::Xbm
            | OutputFormat::Wbmp
            | OutputFormat::Vst
            | OutputFormat::Sgi
            | OutputFormat::Sf3
            | OutputFormat::Rgb
            | OutputFormat::Ras
            | OutputFormat::Ptif
            | OutputFormat::Psb
            | OutputFormat::Pfm
            | OutputFormat::Pdb
            | OutputFormat::Pct
            | OutputFormat::G3
            | OutputFormat::Group4
            | OutputFormat::Dpx
            | OutputFormat::Aseprite
            | OutputFormat::Ase
            | OutputFormat::Fits
            | OutputFormat::Ani
            | OutputFormat::Pcl
            | OutputFormat::Pkm
            | OutputFormat::Rgba
            | OutputFormat::Apf
            | OutputFormat::Otb
            | OutputFormat::Bruh
            | OutputFormat::GoldSrcBmp
    )
}

/// Magic-number detection for the extra formats. Formats without a signature
/// (raw RGB, WBMP, G3/G4, TGA/VST) are resolved from the extension instead.
pub(crate) fn sniff(bytes: &[u8]) -> Option<InputFormat> {
    if bytes.len() >= 4 && bytes[0..4] == [0x76, 0x2F, 0x31, 0x01] {
        return Some(InputFormat::Exr);
    }
    if bytes.starts_with(&[0x49, 0x49, 0xBC]) {
        return Some(InputFormat::Jxr);
    }
    if bytes.len() >= 132 && &bytes[128..132] == b"DICM" {
        return Some(InputFormat::Dcm);
    }
    if bytes.starts_with(&[
        0x00, 0x00, 0x00, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ]) {
        return Some(InputFormat::Jp2);
    }
    if bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
        return Some(InputFormat::J2k);
    }
    if is_pcx(bytes) {
        return Some(InputFormat::Pcx);
    }
    if is_xpm(bytes) {
        return Some(InputFormat::Xpm);
    }
    if is_xbm(bytes) {
        return Some(InputFormat::Xbm);
    }
    if bytes.starts_with(&[0x01, 0xDA]) {
        return Some(InputFormat::Sgi);
    }
    if bytes.starts_with(&[0x59, 0xA6, 0x6A, 0x95]) {
        return Some(InputFormat::Ras);
    }
    if bytes.starts_with(&[
        0x81, b'S', b'F', b'3', 0x00, 0xE0, 0xD0, 0x0D, 0x0A, 0x0A, 0x03,
    ]) {
        return Some(InputFormat::Sf3);
    }
    if is_pfm(bytes) {
        return Some(InputFormat::Pfm);
    }
    if bytes.len() >= 68 && &bytes[60..68] == b"vIMGView" {
        return Some(InputFormat::Pdb);
    }
    if oxideav_pict::probe(bytes) {
        return Some(InputFormat::Pct);
    }
    if bytes.starts_with(b"SDPX") || bytes.starts_with(b"XPDS") {
        return Some(InputFormat::Dpx);
    }
    if bytes.len() >= 6 && bytes[4] == 0xE0 && bytes[5] == 0xA5 {
        return Some(InputFormat::Aseprite);
    }
    if is_fits(bytes) {
        return Some(InputFormat::Fits);
    }
    if bytes.starts_with(b"8BPS") && bytes.get(4..6) == Some(&[0, 2]) {
        return Some(InputFormat::Psb);
    }
    if bytes.starts_with(b"gimp xcf ") {
        return Some(InputFormat::Xcf);
    }
    if bytes.starts_with(b"icns") {
        return Some(InputFormat::Icns);
    }
    if bytes.len() >= 6
        && bytes[0] == 0
        && bytes[1] == 0
        && matches!(bytes[2], 1 | 2)
        && bytes[3] == 0
        && u16::from_le_bytes([bytes[4], bytes[5]]) >= 1
    {
        return Some(InputFormat::Cur);
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"ACON" {
        return Some(InputFormat::Ani);
    }
    if postscript::is_type1(bytes) {
        return Some(if bytes.starts_with(&[0x80, 0x01]) {
            InputFormat::Pfb
        } else {
            InputFormat::Pfa
        });
    }
    if bytes.starts_with(b"%!") {
        let head = &bytes[..bytes.len().min(1024)];
        let eps = head.windows(4).any(|window| window == b"EPSF");
        return Some(if eps {
            InputFormat::Eps
        } else {
            InputFormat::Ps
        });
    }
    if is_xps(bytes) {
        return Some(InputFormat::Xps);
    }
    if pcl::is_pcl(bytes) {
        return Some(InputFormat::Pcl);
    }
    if raw::is_pkm(bytes) {
        return Some(InputFormat::Pkm);
    }
    if crate::piskel::is_piskel(bytes) {
        return Some(InputFormat::Piskel);
    }
    if jbig2::is_jbig2(bytes) {
        return Some(InputFormat::Jb2);
    }
    if bytes.starts_with(b"VTF\0") {
        return Some(InputFormat::Vtf);
    }
    if bytes.starts_with(b"APERTURE IMAGE FORMAT (c) 1985") {
        return Some(InputFormat::Apf);
    }
    None
}

/// Renders every page of a PostScript, EPS or EPI document at 72 dpi.
pub(crate) fn decode_ps_pages(
    input: &[u8],
    format: &str,
) -> Result<Vec<DynamicImage>, ConvertError> {
    postscript::decode_ps_pages(input, format)
}

/// Converts a PostScript, EPS or EPI document to PDF through `stet`.
pub(crate) fn ps_to_pdf(input: &[u8], format: &str) -> Result<Vec<u8>, ConvertError> {
    postscript::ps_to_pdf(input, format)
}

/// Encodes an image as an ImageMagick MPC header and its companion pixel cache.
pub(crate) fn encode_mpc(image: &DynamicImage) -> Result<(Vec<u8>, Vec<u8>), ConvertError> {
    mpc::encode(image)
}

/// Whether the bytes look like a Type 1 font (PFA or PFB).
pub(crate) fn is_type1(input: &[u8]) -> bool {
    postscript::is_type1(input)
}

/// Whether the bytes look like an XPS package.
pub(crate) fn is_xps(input: &[u8]) -> bool {
    xps::is_xps(input)
}

/// Whether the bytes look like a PCL 5 job.
pub(crate) fn is_pcl(input: &[u8]) -> bool {
    pcl::is_pcl(input)
}

pub(super) fn is_jp2(bytes: &[u8]) -> bool {
    bytes.starts_with(&[
        0x00, 0x00, 0x00, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
    ]) || bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51])
}

pub(super) fn is_pcx(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && bytes[0] == 0x0A
        && matches!(bytes[1], 0 | 2 | 3 | 4 | 5)
        && matches!(bytes[2], 0 | 1)
        && matches!(bytes[3], 1 | 2 | 4 | 8)
}

pub(super) fn is_xpm(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(64)];
    let text = String::from_utf8_lossy(head);
    text.trim_start().starts_with("/* XPM */")
}

pub(super) fn is_xbm(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(256)];
    let text = String::from_utf8_lossy(head);
    let trimmed = text.trim_start();
    trimmed.starts_with("#define") && trimmed.contains("_bits")
}

pub(super) fn is_pfm(bytes: &[u8]) -> bool {
    bytes.len() >= 3
        && (bytes.starts_with(b"PF") || bytes.starts_with(b"Pf"))
        && bytes[2].is_ascii_whitespace()
}

pub(super) fn is_fits(bytes: &[u8]) -> bool {
    bytes.starts_with(b"SIMPLE  =")
}

pub(super) fn check_dimensions(format: &str, width: u32, height: u32) -> Result<(), ConvertError> {
    if width == 0 || height == 0 {
        return Err(decode_error(
            format,
            format!("{format} image has zero width or height"),
        ));
    }
    if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(decode_error(
            format,
            format!(
                "{format} image is {width} x {height}, over the {MAX_IMAGE_DIMENSION}-pixel limit"
            ),
        ));
    }
    if (u64::from(width) * u64::from(height) * 4) > MAX_IMAGE_ALLOC {
        return Err(decode_error(
            format,
            format!("{format} image is too large to decode in memory"),
        ));
    }
    Ok(())
}

pub(super) fn decode_error(format: &str, message: impl Into<String>) -> ConvertError {
    ConvertError::Image(image::ImageError::Decoding(
        image::error::DecodingError::new(
            image::error::ImageFormatHint::Name(format.to_owned()),
            message.into(),
        ),
    ))
}

pub(super) fn encode_error(format: &str, message: impl Into<String>) -> ConvertError {
    ConvertError::Image(image::ImageError::Encoding(
        image::error::EncodingError::new(
            image::error::ImageFormatHint::Name(format.to_owned()),
            message.into(),
        ),
    ))
}

pub(super) fn rgba_image(
    format: &str,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
) -> Result<DynamicImage, ConvertError> {
    check_dimensions(format, width, height)?;
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| decode_error(format, "the decoded pixel buffer has the wrong size"))?;
    Ok(DynamicImage::ImageRgba8(image))
}

pub(super) fn rgb_image(
    format: &str,
    width: u32,
    height: u32,
    rgb: Vec<u8>,
) -> Result<DynamicImage, ConvertError> {
    check_dimensions(format, width, height)?;
    let image = image::RgbImage::from_raw(width, height, rgb)
        .ok_or_else(|| decode_error(format, "the decoded pixel buffer has the wrong size"))?;
    Ok(DynamicImage::ImageRgb8(image))
}

pub(super) fn luma_image(
    format: &str,
    width: u32,
    height: u32,
    luma: Vec<u8>,
) -> Result<DynamicImage, ConvertError> {
    check_dimensions(format, width, height)?;
    let image = image::GrayImage::from_raw(width, height, luma)
        .ok_or_else(|| decode_error(format, "the decoded pixel buffer has the wrong size"))?;
    Ok(DynamicImage::ImageLuma8(image))
}

pub(super) fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

pub(super) fn read_u16_be(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

pub(super) fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

pub(super) fn read_u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

pub(super) fn read_i32_be(bytes: &[u8], offset: usize) -> Option<i32> {
    Some(i32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

pub(super) fn read_i16_be(bytes: &[u8], offset: usize) -> Option<i16> {
    Some(i16::from_be_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! PostScript-family inputs and outputs: EPS, PS and EPI through the pure-Rust
//! `stet` interpreter, and Type 1 fonts (`.pfa`/`.pfb`) through `stet-fonts`
//! rendered as a specimen.

use super::{check_dimensions, decode_error, rgba_image};
use crate::error::ConvertError;
use image::DynamicImage;

/// Renders the first page of a PostScript, EPS or EPI document at 72 dpi.
pub(super) fn decode_ps(input: &[u8], format: &str) -> Result<DynamicImage, ConvertError> {
    let mut interpreter = stet::Interpreter::builder()
        .safer()
        .suppress_output()
        .build();
    let pages = interpreter
        .render(input, 72.0)
        .map_err(|error| decode_error(format, error.to_string()))?;
    let page = pages
        .into_iter()
        .next()
        .ok_or_else(|| decode_error(format, "the PostScript document has no pages"))?;
    check_dimensions(format, page.width, page.height)?;
    rgba_image(format, page.width, page.height, page.rgba)
}

/// Renders every page of a PostScript, EPS or EPI document at 72 dpi.
pub(super) fn decode_ps_pages(
    input: &[u8],
    format: &str,
) -> Result<Vec<DynamicImage>, ConvertError> {
    let mut interpreter = stet::Interpreter::builder()
        .safer()
        .suppress_output()
        .build();
    let pages = interpreter
        .render(input, 72.0)
        .map_err(|error| decode_error(format, error.to_string()))?;
    if pages.is_empty() {
        return Err(decode_error(format, "the PostScript document has no pages"));
    }
    pages
        .into_iter()
        .map(|page| {
            check_dimensions(format, page.width, page.height)?;
            rgba_image(format, page.width, page.height, page.rgba)
        })
        .collect()
}

/// Converts a PostScript, EPS or EPI document to PDF through `stet`.
pub(super) fn ps_to_pdf(input: &[u8], format: &str) -> Result<Vec<u8>, ConvertError> {
    let mut interpreter = stet::Interpreter::builder()
        .safer()
        .suppress_output()
        .build();
    interpreter
        .render_to_pdf(input, 72.0)
        .map_err(|error| decode_error(format, error.to_string()))
}

/// Whether the bytes look like a Type 1 font (PFA or PFB).
pub(super) fn is_type1(input: &[u8]) -> bool {
    input.starts_with(b"%!PS-AdobeFont")
        || input.starts_with(b"%!FontType1")
        || input.starts_with(&[0x80, 0x01])
}

/// Converts a PFB container to the ASCII PFA form `stet-fonts` parses.
fn pfb_to_pfa(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    if !input.starts_with(&[0x80, 0x01]) {
        return Ok(input.to_vec());
    }
    let mut output = Vec::new();
    let mut position = 0;
    while position + 6 <= input.len() {
        if input[position] != 0x80 {
            return Err(decode_error("pfb", "the PFB segment marker is invalid"));
        }
        let kind = input[position + 1];
        let length = u32::from_le_bytes([
            input[position + 2],
            input[position + 3],
            input[position + 4],
            input[position + 5],
        ]) as usize;
        let start = position + 6;
        let end = start
            .checked_add(length)
            .ok_or_else(|| decode_error("pfb", "the PFB segment length overflows"))?;
        let data = input
            .get(start..end)
            .ok_or_else(|| decode_error("pfb", "the PFB segment is truncated"))?;
        match kind {
            1 | 3 => output.extend_from_slice(data),
            2 => {
                if !output.ends_with(b"\n") {
                    output.push(b'\n');
                }
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                for (index, byte) in data.iter().enumerate() {
                    output.push(HEX[(byte >> 4) as usize]);
                    output.push(HEX[(byte & 0x0f) as usize]);
                    if index % 32 == 31 {
                        output.push(b'\n');
                    }
                }
                if data.len() % 32 != 0 {
                    output.push(b'\n');
                }
            }
            _ => return Err(decode_error("pfb", "the PFB segment type is invalid")),
        }
        position = end;
        if kind == 3 {
            break;
        }
    }
    Ok(output)
}

fn type1_font(input: &[u8]) -> Result<stet_fonts::type1_parser::Type1Font, ConvertError> {
    let pfa = pfb_to_pfa(input)?;
    stet_fonts::type1_parser::parse_type1(&pfa).map_err(|error| decode_error("pfa", error))
}

fn path_data(path: &stet_fonts::PsPath) -> String {
    use stet_fonts::PathSegment;
    let mut data = String::new();
    for segment in &path.segments {
        match *segment {
            PathSegment::MoveTo(x, y) => {
                data.push_str(&format!("M {x:.2} {y:.2} "));
            }
            PathSegment::LineTo(x, y) => {
                data.push_str(&format!("L {x:.2} {y:.2} "));
            }
            PathSegment::CurveTo {
                x1,
                y1,
                x2,
                y2,
                x3,
                y3,
            } => {
                data.push_str(&format!(
                    "C {x1:.2} {y1:.2} {x2:.2} {y2:.2} {x3:.2} {y3:.2} "
                ));
            }
            PathSegment::ClosePath => data.push_str("Z "),
        }
    }
    data
}

/// Builds the SVG specimen for a Type 1 font: every printable ASCII glyph in a
/// 16-column grid, using the font's own charstrings.
pub(super) fn type1_svg(input: &[u8]) -> Result<String, ConvertError> {
    let font = type1_font(input)?;
    let mut svg = String::new();
    svg.push_str(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"800\" height=\"480\" viewBox=\"0 0 800 480\">\n",
    );
    svg.push_str("  <rect width=\"800\" height=\"480\" fill=\"#ffffff\"/>\n");
    svg.push_str("  <g fill=\"#000000\">\n");
    for code in 32_u8..=126 {
        let index = usize::from(code - 32);
        let column = index % 16;
        let row = index / 16;
        let x = 10.0 + column as f64 * 50.0;
        let y = 10.0 + row as f64 * 80.0 + 60.0;
        let name = font
            .encoding
            .get(usize::from(code))
            .map(String::as_str)
            .unwrap_or(".notdef");
        let Some(charstring) = font.charstrings.get(name) else {
            continue;
        };
        let lookup = |glyph: &str| font.charstrings.get(glyph).cloned();
        let result = stet_fonts::charstring::execute_charstring_ex(
            charstring,
            &font.subrs,
            font.len_iv,
            false,
            Some(&lookup),
        )
        .map_err(|error| decode_error("pfa", error))?;
        if result.path.is_empty() {
            continue;
        }
        let data = path_data(&result.path);
        if data.is_empty() {
            continue;
        }
        svg.push_str(&format!(
            "    <path transform=\"translate({x:.2} {y:.2}) scale(0.048 -0.048)\" d=\"{}\"/>\n",
            data.trim()
        ));
    }
    svg.push_str("  </g>\n</svg>\n");
    Ok(svg)
}

/// Renders a Type 1 font as a specimen image.
pub(super) fn decode_type1(input: &[u8], format: &str) -> Result<DynamicImage, ConvertError> {
    let svg = type1_svg(input).map_err(|error| decode_error(format, error.to_string()))?;
    crate::images::rasterize_svg(svg.as_bytes())
}

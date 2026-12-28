// SPDX-License-Identifier: GPL-2.0-or-later

//! Encapsulated PostScript writer for raster images.
//!
//! Writes a single-page EPSF-3.0 document whose body is a Level 2
//! `colorimage` operator fed by a hex-encoded RGB raster. The result is a
//! valid EPS file that Ghostscript, ImageMagick and Illustrator can open.

use image::DynamicImage;
use std::fmt::Write as _;

pub(crate) fn encode(image: &DynamicImage) -> Vec<u8> {
    encode_document(image, DocumentKind::Eps)
}

pub(crate) fn encode_ps(image: &DynamicImage) -> Vec<u8> {
    encode_document(image, DocumentKind::Ps)
}

pub(crate) fn encode_epi(image: &DynamicImage) -> Vec<u8> {
    encode_document(image, DocumentKind::Epi)
}

#[derive(Clone, Copy)]
enum DocumentKind {
    Eps,
    Ps,
    Epi,
}

fn encode_document(image: &DynamicImage, kind: DocumentKind) -> Vec<u8> {
    let rgb = image.to_rgb8();
    let width = rgb.width();
    let height = rgb.height();
    let mut output = String::new();
    match kind {
        DocumentKind::Ps => {
            let _ = writeln!(output, "%!PS-Adobe-3.0");
        }
        DocumentKind::Eps | DocumentKind::Epi => {
            let _ = writeln!(output, "%!PS-Adobe-3.0 EPSF-3.0");
        }
    }
    let _ = writeln!(output, "%%BoundingBox: 0 0 {width} {height}");
    let _ = writeln!(output, "%%HiResBoundingBox: 0 0 {width} {height}");
    let _ = writeln!(output, "%%Pages: 1");
    let _ = writeln!(output, "%%EndComments");
    if matches!(kind, DocumentKind::Ps) {
        let _ = writeln!(output, "<< /PageSize [{width} {height}] >> setpagedevice");
    }
    if matches!(kind, DocumentKind::Epi) {
        write_preview(&mut output, &rgb);
    }
    let _ = writeln!(output, "gsave");
    let _ = writeln!(output, "{width} {height} scale");
    let _ = writeln!(
        output,
        "{width} {height} 8 [{width} 0 0 -{height} 0 {height}] {{currentfile {width} 3 mul string readhexstring pop}} false 3 colorimage"
    );
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut column = 0usize;
    for byte in rgb.as_raw() {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
        column += 2;
        if column >= 72 {
            output.push('\n');
            column = 0;
        }
    }
    if column != 0 {
        output.push('\n');
    }
    let _ = writeln!(output, "grestore");
    let _ = writeln!(output, "showpage");
    let _ = writeln!(output, "%%EOF");
    output.into_bytes()
}

fn write_preview(output: &mut String, rgb: &image::RgbImage) {
    let width = rgb.width();
    let height = rgb.height();
    let row_bytes = (width as usize).div_ceil(8);
    let _ = writeln!(output, "%%BeginPreview: {width} {height} 1 1");
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for y in 0..height {
        output.push('%');
        output.push(' ');
        for byte_index in 0..row_bytes {
            let mut byte = 0_u8;
            for bit in 0..8 {
                let x = byte_index * 8 + bit;
                if x >= width as usize {
                    break;
                }
                let pixel = rgb.get_pixel(x as u32, y);
                let luma = (u16::from(pixel[0]) * 77
                    + u16::from(pixel[1]) * 150
                    + u16::from(pixel[2]) * 29)
                    / 256;
                if luma >= 128 {
                    byte |= 1 << (7 - bit);
                }
            }
            output.push(HEX[(byte >> 4) as usize] as char);
            output.push(HEX[(byte & 0x0f) as usize] as char);
        }
        output.push('\n');
    }
    let _ = writeln!(output, "%%EndPreview");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_an_eps_with_a_hex_rgb_raster() {
        let image = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            2,
            1,
            image::Rgb([0x12, 0x34, 0x56]),
        ));
        let eps = String::from_utf8(encode(&image)).unwrap();
        assert!(eps.starts_with("%!PS-Adobe-3.0 EPSF-3.0\n"), "{eps}");
        assert!(eps.contains("%%BoundingBox: 0 0 2 1"), "{eps}");
        assert!(eps.contains("2 1 8 [2 0 0 -1 0 1]"), "{eps}");
        assert!(eps.contains("false 3 colorimage"), "{eps}");
        assert!(eps.contains("123456123456"), "{eps}");
        assert!(eps.ends_with("%%EOF\n"), "{eps}");
    }

    #[test]
    fn converts_png_and_pdf_to_eps() {
        let png = crate::test_support::png_fixture();
        let files =
            crate::convert::convert_bytes("photo.png", &png, crate::format::OutputFormat::Eps)
                .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("photo.eps"));
        assert!(files[0].bytes.starts_with(b"%!PS-Adobe-3.0 EPSF-3.0"));

        let pdf =
            crate::document::text_to_pdf(b"hello", crate::options::ConversionOptions::default())
                .unwrap();
        let files =
            crate::convert::convert_bytes("report.pdf", &pdf, crate::format::OutputFormat::Eps)
                .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("report_0.eps"));
        assert!(files[0].bytes.starts_with(b"%!PS-Adobe-3.0 EPSF-3.0"));
    }
}

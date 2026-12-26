// SPDX-License-Identifier: GPL-2.0-or-later

//! JPEG Network Graphics (JNG) decoding and encoding.
//!
//! JNG is a PNG-style chunk container around a JPEG datastream (`JDAT`) with
//! an optional alpha mask stored either as a PNG grayscale image (`IDAT`) or
//! as a JPEG grayscale datastream (`JDAA`). The JPEG is decoded by the `image`
//! crate; the alpha mask is decoded by wrapping the `IDAT` payload in a
//! synthetic grayscale PNG so the PNG decoder handles every bit depth, filter
//! and interlace mode. Encoding writes a baseline JPEG and, when the image has
//! transparency, an 8-bit PNG-style `IDAT` alpha mask.

use crate::error::ConvertError;
use crate::image_metadata::ImageMetadata;
use crate::images::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use crate::options::ConversionOptions;
use std::io::Write;

const SIGNATURE: &[u8; 8] = b"\x8bJNG\r\n\x1a\n";

fn error(message: &str) -> ConvertError {
    ConvertError::Jng(message.to_owned())
}

struct Header {
    width: u32,
    height: u32,
    color_type: u8,
    alpha_sample_depth: u8,
    alpha_compression_method: u8,
    alpha_interlace_method: u8,
}

fn parse_header(data: &[u8]) -> Result<Header, ConvertError> {
    if data.len() < 16 {
        return Err(error("the JNG JHDR chunk is truncated"));
    }
    let width = u32::from_be_bytes(data[0..4].try_into().expect("four bytes"));
    let height = u32::from_be_bytes(data[4..8].try_into().expect("four bytes"));
    if width == 0
        || height == 0
        || width > MAX_IMAGE_DIMENSION
        || height > MAX_IMAGE_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_IMAGE_ALLOC / 4
    {
        return Err(error("the JNG dimensions are out of range"));
    }
    let color_type = data[8];
    if !matches!(color_type, 8 | 10 | 12 | 14) {
        return Err(error("unsupported JNG colour type"));
    }
    let image_sample_depth = data[9];
    if !matches!(image_sample_depth, 8 | 20) {
        return Err(error("12-bit JNG is not supported"));
    }
    if data[10] != 8 {
        return Err(error("unsupported JNG image compression method"));
    }
    let alpha_sample_depth = data[12];
    let alpha_compression_method = data[13];
    let alpha_interlace_method = data[15];
    Ok(Header {
        width,
        height,
        color_type,
        alpha_sample_depth,
        alpha_compression_method,
        alpha_interlace_method,
    })
}

/// Decodes a JNG file to RGBA.
pub(crate) fn decode(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    if !input.starts_with(SIGNATURE) {
        return Err(error("the file has no JNG signature"));
    }
    let mut position = 8usize;
    let mut header = None;
    let mut jdat = Vec::new();
    let mut idat = Vec::new();
    let mut jdaa = Vec::new();
    let mut seen_jsep = false;
    while position + 12 <= input.len() {
        let length = u32::from_be_bytes(
            input[position..position + 4]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        let kind = &input[position + 4..position + 8];
        let data_start = position + 8;
        let data_end = data_start
            .checked_add(length)
            .filter(|&end| end + 4 <= input.len())
            .ok_or_else(|| error("a JNG chunk is truncated"))?;
        let data = &input[data_start..data_end];
        match kind {
            b"JHDR" => header = Some(parse_header(data)?),
            b"JDAT" if !seen_jsep => jdat.extend_from_slice(data),
            b"IDAT" if !seen_jsep => idat.extend_from_slice(data),
            b"JDAA" if !seen_jsep => jdaa.extend_from_slice(data),
            b"JSEP" => seen_jsep = true,
            b"IEND" => break,
            _ => {}
        }
        position = data_end + 4;
    }
    let header = header.ok_or_else(|| error("the JNG file has no JHDR chunk"))?;
    if jdat.is_empty() {
        return Err(error("the JNG file has no JDAT chunk"));
    }
    let color = image::load_from_memory_with_format(&jdat, image::ImageFormat::Jpeg)?;
    let mut rgba = color.to_rgba8();
    if rgba.width() != header.width || rgba.height() != header.height {
        return Err(error("the JNG JPEG does not match the JHDR dimensions"));
    }
    let has_alpha = matches!(header.color_type, 12 | 14);
    if has_alpha {
        let alpha = if header.alpha_compression_method == 0 {
            decode_png_alpha(
                &idat,
                header.width,
                header.height,
                header.alpha_sample_depth,
                header.alpha_interlace_method,
            )?
        } else if header.alpha_compression_method == 8 {
            decode_jdaa_alpha(&jdaa, header.width, header.height)?
        } else {
            return Err(error("unsupported JNG alpha compression method"));
        };
        if alpha.len() != rgba.width() as usize * rgba.height() as usize {
            return Err(error(
                "the JNG alpha mask does not match the image dimensions",
            ));
        }
        for (pixel, &a) in rgba.pixels_mut().zip(alpha.iter()) {
            pixel[3] = a;
        }
    }
    Ok(image::DynamicImage::ImageRgba8(rgba))
}

fn decode_png_alpha(
    idat: &[u8],
    width: u32,
    height: u32,
    bit_depth: u8,
    interlace: u8,
) -> Result<Vec<u8>, ConvertError> {
    if idat.is_empty() {
        return Err(error("the JNG alpha mask is empty"));
    }
    if !matches!(bit_depth, 1 | 2 | 4 | 8 | 16) {
        return Err(error("unsupported JNG alpha sample depth"));
    }
    if interlace > 1 {
        return Err(error("unsupported JNG alpha interlace method"));
    }
    let mut png = Vec::with_capacity(idat.len() + 64);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(bit_depth);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(interlace);
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", idat);
    write_chunk(&mut png, b"IEND", &[]);
    let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png)?;
    Ok(decoded.to_luma8().into_raw())
}

fn decode_jdaa_alpha(jdaa: &[u8], width: u32, height: u32) -> Result<Vec<u8>, ConvertError> {
    if jdaa.is_empty() {
        return Err(error("the JNG JDAA alpha mask is empty"));
    }
    let decoded = image::load_from_memory_with_format(jdaa, image::ImageFormat::Jpeg)?;
    let luma = decoded.to_luma8();
    if luma.width() != width || luma.height() != height {
        return Err(error(
            "the JNG JDAA alpha mask does not match the image dimensions",
        ));
    }
    Ok(luma.into_raw())
}

/// Encodes an image as JNG. Opaque images are a plain JPEG datastream; images
/// with transparency carry an 8-bit PNG-style `IDAT` alpha mask.
pub(crate) fn encode(
    image: &image::DynamicImage,
    _metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return Err(error("the JNG dimensions are out of range"));
    }
    let rgba = image.to_rgba8();
    let has_alpha = rgba.pixels().any(|pixel| pixel[3] != 255);
    let mut out = Vec::new();
    out.extend_from_slice(SIGNATURE);
    let mut jhdr = Vec::with_capacity(16);
    jhdr.extend_from_slice(&width.to_be_bytes());
    jhdr.extend_from_slice(&height.to_be_bytes());
    jhdr.push(if has_alpha { 14 } else { 10 });
    jhdr.push(8);
    jhdr.push(8);
    jhdr.push(0);
    jhdr.push(if has_alpha { 8 } else { 0 });
    jhdr.push(0);
    jhdr.push(0);
    jhdr.push(0);
    write_chunk(&mut out, b"JHDR", &jhdr);
    write_chunk(&mut out, b"sRGB", &[0]);
    if has_alpha {
        let mut raw = Vec::with_capacity((width as usize + 1) * height as usize);
        for row in rgba.rows() {
            raw.push(0);
            for pixel in row {
                raw.push(pixel[3]);
            }
        }
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder
            .write_all(&raw)
            .map_err(|err| error(&err.to_string()))?;
        let compressed = encoder.finish().map_err(|err| error(&err.to_string()))?;
        write_chunk(&mut out, b"IDAT", &compressed);
    }
    let rgb = image::DynamicImage::ImageRgb8(image.to_rgb8());
    let quality = options
        .jpeg_quality
        .unwrap_or(ConversionOptions::DEFAULT_JPEG_QUALITY)
        .clamp(1, 100);
    let mut jpeg = Vec::new();
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, quality);
    rgb.write_with_encoder(encoder)?;
    write_chunk(&mut out, b"JDAT", &jpeg);
    write_chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = flate2::Crc::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

#[cfg(test)]
mod tests {
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use crate::test_support::{fixture_path, png_fixture};
    use std::io::Cursor;
    use std::path::PathBuf;

    fn decode_to_rgba(name: &str) -> image::RgbaImage {
        let input = std::fs::read(fixture_path(name)).unwrap();
        let converted = convert_bytes(name, &input, OutputFormat::Png).unwrap();
        image::load_from_memory(&converted[0].bytes)
            .unwrap()
            .to_rgba8()
    }

    #[test]
    fn decodes_an_opaque_jng_fixture() {
        let decoded = decode_to_rgba("sample.jng");
        assert_eq!(decoded.dimensions(), (64, 64));
        for (x, y, expected) in [
            (16, 16, [255, 0, 0, 255]),
            (48, 16, [0, 128, 0, 255]),
            (16, 48, [0, 0, 255, 255]),
            (48, 48, [255, 255, 255, 255]),
        ] {
            let pixel = decoded.get_pixel(x, y).0;
            for channel in 0..3 {
                assert!(
                    pixel[channel].abs_diff(expected[channel]) <= 4,
                    "pixel ({x},{y}) is {pixel:?}, expected {expected:?}"
                );
            }
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn decodes_an_idat_alpha_jng_fixture() {
        let decoded = decode_to_rgba("sample-alpha.jng");
        assert_eq!(decoded.dimensions(), (16, 16));
        assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
        let center = decoded.get_pixel(8, 8).0;
        assert_eq!(center[3], 128);
        assert!(
            center[0] > 200 && center[1] < 40 && center[2] < 40,
            "center is {center:?}"
        );
    }

    #[test]
    fn decodes_a_jdaa_alpha_jng_fixture() {
        let decoded = decode_to_rgba("sample-jdaa.jng");
        assert_eq!(decoded.dimensions(), (16, 16));
        assert_eq!(decoded.get_pixel(0, 0).0[3], 0);
        let center = decoded.get_pixel(8, 8).0;
        assert!(
            (120..=140).contains(&center[3]),
            "the JDAA alpha should be near 128, got {}",
            center[3]
        );
        assert!(
            center[0] > 200 && center[1] < 40 && center[2] < 40,
            "center is {center:?}"
        );
    }

    #[test]
    fn decodes_a_grayscale_jng_fixture() {
        let decoded = decode_to_rgba("sample-gray.jng");
        assert_eq!(decoded.dimensions(), (16, 16));
        let top = decoded.get_pixel(8, 0).0;
        let bottom = decoded.get_pixel(8, 15).0;
        assert!(top[0] < 40, "the top of the gradient is {top:?}");
        assert!(bottom[0] > 215, "the bottom of the gradient is {bottom:?}");
        assert_eq!(top[0], top[1]);
        assert_eq!(top[1], top[2]);
        assert_eq!(top[3], 255);
    }

    #[test]
    fn still_png_converts_to_jng_and_back() {
        let converted = convert_bytes("sample.png", &png_fixture(), OutputFormat::Jng).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("sample.jng"));
        assert!(crate::shared::is_jng_input(&converted[0].bytes));
        let png = convert_bytes("sample.jng", &converted[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        let pixel = decoded.get_pixel(0, 0).0;
        for (channel, expected) in pixel[..3].iter().zip([20u8, 40, 60]) {
            assert!(channel.abs_diff(expected) <= 4, "pixel is {pixel:?}");
        }
        assert_eq!(pixel[3], 255);
    }

    #[test]
    fn transparent_png_to_jng_keeps_alpha() {
        let mut rgba = image::RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 0, 0]));
        for y in 0..8 {
            for x in 0..8 {
                rgba.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        for y in 0..8 {
            for x in 8..16 {
                rgba.put_pixel(x, y, image::Rgba([0, 255, 0, 128]));
            }
        }
        let mut cursor = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let converted = convert_bytes("alpha.png", cursor.get_ref(), OutputFormat::Jng).unwrap();
        let png = convert_bytes("alpha.jng", &converted[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(4, 4).0[3], 255);
        assert_eq!(decoded.get_pixel(12, 4).0[3], 128);
        assert_eq!(decoded.get_pixel(4, 12).0[3], 0);
        let red = decoded.get_pixel(4, 4).0;
        assert!(red[0] > 200 && red[1] < 40 && red[2] < 40, "red is {red:?}");
        let green = decoded.get_pixel(12, 4).0;
        assert!(
            green[1] > 200 && green[0] < 40 && green[2] < 40,
            "green is {green:?}"
        );
    }

    #[test]
    fn animated_gif_to_jng_writes_the_first_frame() {
        use image::codecs::gif::GifEncoder;
        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        encoder
            .encode_frames([
                image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba([255, 0, 0, 255]),
                )),
                image::Frame::new(image::RgbaImage::from_pixel(
                    2,
                    2,
                    image::Rgba([0, 0, 255, 255]),
                )),
            ])
            .unwrap();
        drop(encoder);
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Jng).unwrap();
        let png = convert_bytes("animated.jng", &converted[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        let pixel = decoded.get_pixel(0, 0).0;
        assert!(pixel[0].abs_diff(255) <= 8 && pixel[1] <= 8 && pixel[2] <= 8);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! GIF87a output.
//!
//! GIF87a is the original GIF version: a single still image with no graphic
//! control, application or comment extensions. The `image` crate's GIF encoder
//! writes GIF89a, so the still image is encoded through it and the container is
//! rewritten: the header becomes `GIF87a` and every extension block is dropped.
//! Transparency has no GIF87a representation, so the caller flattens alpha onto
//! the background before encoding.

use crate::error::ConvertError;
use crate::options::ConversionOptions;

/// Encodes a still image as GIF87a, flattening transparency onto the
/// configured background.
pub(crate) fn encode_still(
    image: &image::DynamicImage,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    let flattened = crate::images::flatten_image(image.clone(), options.image_background);
    let rgba = flattened.to_rgba8();
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        encoder.encode(
            rgba.as_raw(),
            rgba.width(),
            rgba.height(),
            image::ExtendedColorType::Rgba8,
        )?;
    }
    to_gif87(&gif)
}

/// Rewrites a single-frame GIF89a stream as GIF87a, dropping every extension
/// block and keeping the logical screen descriptor, colour tables and image
/// data.
pub(crate) fn to_gif87(gif: &[u8]) -> Result<Vec<u8>, ConvertError> {
    if gif.len() < 13 || !(gif.starts_with(b"GIF89a") || gif.starts_with(b"GIF87a")) {
        return Err(ConvertError::Gif87(
            "the encoded GIF has no GIF header".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(gif.len());
    out.extend_from_slice(b"GIF87a");
    out.extend_from_slice(&gif[6..13]);
    let mut position = 13usize;
    let screen_packed = gif[10];
    if screen_packed & 0x80 != 0 {
        let table_bytes = (1usize << ((screen_packed & 0x07) + 1)) * 3;
        let end = position
            .checked_add(table_bytes)
            .filter(|&end| end <= gif.len())
            .ok_or_else(|| ConvertError::Gif87("the GIF colour table is truncated".to_owned()))?;
        out.extend_from_slice(&gif[position..end]);
        position = end;
    }
    while position < gif.len() {
        match gif[position] {
            0x3B => {
                out.push(0x3B);
                break;
            }
            0x21 => {
                position += 1;
                if position >= gif.len() {
                    return Err(ConvertError::Gif87(
                        "the GIF extension block is truncated".to_owned(),
                    ));
                }
                position += 1;
                position = skip_sub_blocks(gif, position)?;
            }
            0x2C => {
                let end = position
                    .checked_add(10)
                    .filter(|&end| end <= gif.len())
                    .ok_or_else(|| {
                        ConvertError::Gif87("the GIF image descriptor is truncated".to_owned())
                    })?;
                out.extend_from_slice(&gif[position..end]);
                let image_packed = gif[position + 9];
                position = end;
                if image_packed & 0x80 != 0 {
                    let table_bytes = (1usize << ((image_packed & 0x07) + 1)) * 3;
                    let table_end = position
                        .checked_add(table_bytes)
                        .filter(|&end| end <= gif.len())
                        .ok_or_else(|| {
                            ConvertError::Gif87(
                                "the GIF local colour table is truncated".to_owned(),
                            )
                        })?;
                    out.extend_from_slice(&gif[position..table_end]);
                    position = table_end;
                }
                if position >= gif.len() {
                    return Err(ConvertError::Gif87(
                        "the GIF image data is truncated".to_owned(),
                    ));
                }
                out.push(gif[position]);
                position += 1;
                let start = position;
                position = skip_sub_blocks(gif, position)?;
                out.extend_from_slice(&gif[start..position]);
            }
            _ => {
                return Err(ConvertError::Gif87(
                    "the encoded GIF has an unexpected block".to_owned(),
                ));
            }
        }
    }
    Ok(out)
}

fn skip_sub_blocks(data: &[u8], mut position: usize) -> Result<usize, ConvertError> {
    loop {
        let length = *data.get(position).ok_or_else(|| {
            ConvertError::Gif87("the GIF sub-block length is truncated".to_owned())
        })? as usize;
        position += 1;
        if length == 0 {
            return Ok(position);
        }
        position = position
            .checked_add(length)
            .filter(|&end| end <= data.len())
            .ok_or_else(|| ConvertError::Gif87("the GIF sub-block is truncated".to_owned()))?;
    }
}

#[cfg(test)]
mod tests {
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use crate::test_support::png_fixture;
    use image::AnimationDecoder;
    use std::io::Cursor;
    use std::path::PathBuf;

    #[test]
    fn still_png_converts_to_gif87a_without_extensions() {
        let converted = convert_bytes("sample.png", &png_fixture(), OutputFormat::Gif87).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("sample.gif87"));
        assert!(converted[0].bytes.starts_with(b"GIF87a"));
        assert!(
            !converted[0]
                .bytes
                .windows(2)
                .any(|window| window == [0x21, 0xF9]),
            "GIF87a output must not carry a graphic control extension"
        );
        assert!(
            !converted[0]
                .bytes
                .windows(11)
                .any(|window| window == b"NETSCAPE2.0"),
            "GIF87a output must not carry a loop extension"
        );
        let decoded = image::load_from_memory(&converted[0].bytes)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0).0, [20, 40, 60, 255]);
    }

    #[test]
    fn transparent_png_flattens_onto_the_background_in_gif87a() {
        let mut rgba = image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        rgba.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut cursor = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let converted = convert_bytes("alpha.png", cursor.get_ref(), OutputFormat::Gif87).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 1).0, [255, 255, 255, 255]);
        assert!(decoded.pixels().all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn animated_gif_to_gif87a_writes_a_single_frame() {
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
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Gif87).unwrap();
        assert!(converted[0].bytes.starts_with(b"GIF87a"));
        let decoder =
            image::codecs::gif::GifDecoder::new(Cursor::new(&converted[0].bytes)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn gif87a_input_decodes_as_gif() {
        let gif87 = convert_bytes("sample.png", &png_fixture(), OutputFormat::Gif87).unwrap();
        let png = convert_bytes("sample.gif87", &gif87[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [20, 40, 60, 255]);
    }
}

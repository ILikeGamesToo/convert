// SPDX-License-Identifier: GPL-2.0-or-later

//! Piskel sprite files: a JSON document whose layers are base64 PNG data URLs.
//!
//! A Piskel save is one JSON object with `modelVersion` 2, the sprite size and
//! an array of layer strings. Each layer string is itself JSON holding an
//! opacity and a chunk whose `base64PNG` is the layer's sprite sheet. The
//! layers are composited in order onto a transparent canvas, which is the
//! sprite sheet the PNG target writes; the ZIP target slices that sheet into
//! one PNG per frame, matching the website's `piskel` handler.

use crate::error::ConvertError;
use crate::images::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use image::{DynamicImage, RgbaImage};
use serde_json::Value;

fn piskel_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Image(image::ImageError::Decoding(
        image::error::DecodingError::new(
            image::error::ImageFormatHint::Name("piskel".to_owned()),
            message.into(),
        ),
    ))
}

/// Whether `bytes` look like a Piskel save: JSON with the `modelVersion` and
/// `piskel` keys the format always writes. Ordinary JSON data does not carry
/// both, so the sniff is safe for the JSON input path.
pub(crate) fn is_piskel(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') {
        return false;
    }
    text.contains("\"modelVersion\"") && text.contains("\"piskel\"")
}

struct Layer {
    opacity: f32,
    png: Vec<u8>,
}

fn parse_layers(input: &[u8]) -> Result<(u32, u32, u32, Vec<Layer>), ConvertError> {
    let root: Value =
        serde_json::from_slice(input).map_err(|error| piskel_error(error.to_string()))?;
    let version = root
        .get("modelVersion")
        .and_then(Value::as_u64)
        .ok_or_else(|| piskel_error("the Piskel file has no modelVersion"))?;
    if version != 2 {
        return Err(piskel_error(format!(
            "only version 2 Piskel files are supported; found version {version}"
        )));
    }
    let piskel = root
        .get("piskel")
        .ok_or_else(|| piskel_error("the Piskel file has no piskel object"))?;
    let width = piskel
        .get("width")
        .and_then(Value::as_u64)
        .ok_or_else(|| piskel_error("the Piskel sprite has no width"))?;
    let height = piskel
        .get("height")
        .and_then(Value::as_u64)
        .ok_or_else(|| piskel_error("the Piskel sprite has no height"))?;
    let width = u32::try_from(width).map_err(|_| piskel_error("the sprite width is too large"))?;
    let height =
        u32::try_from(height).map_err(|_| piskel_error("the sprite height is too large"))?;
    if width == 0 || height == 0 {
        return Err(piskel_error("the Piskel sprite has zero width or height"));
    }
    let layers = piskel
        .get("layers")
        .and_then(Value::as_array)
        .ok_or_else(|| piskel_error("the Piskel sprite has no layers"))?;
    if layers.is_empty() {
        return Err(piskel_error("the Piskel sprite has no layers"));
    }
    let mut parsed = Vec::with_capacity(layers.len());
    let mut frame_count = None;
    for layer in layers {
        let raw = layer
            .as_str()
            .ok_or_else(|| piskel_error("a Piskel layer is not a JSON string"))?;
        let layer: Value =
            serde_json::from_str(raw).map_err(|error| piskel_error(error.to_string()))?;
        let opacity = layer
            .get("opacity")
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0) as f32;
        let frames = layer
            .get("frameCount")
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0);
        if let Some(frames) = frames {
            match frame_count {
                Some(existing) if existing != frames => {
                    return Err(piskel_error(
                        "the Piskel layers disagree on the frame count",
                    ));
                }
                None => frame_count = Some(frames),
                _ => {}
            }
        }
        let png = layer
            .get("chunks")
            .and_then(Value::as_array)
            .and_then(|chunks| chunks.first())
            .and_then(|chunk| chunk.get("base64PNG"))
            .and_then(Value::as_str)
            .ok_or_else(|| piskel_error("a Piskel layer has no base64PNG chunk"))?;
        let encoded = png
            .split_once(',')
            .map(|(_, data)| data)
            .unwrap_or(png)
            .trim();
        let bytes = base64_decode(encoded)
            .ok_or_else(|| piskel_error("a Piskel layer's base64PNG is not valid base64"))?;
        parsed.push(Layer {
            opacity,
            png: bytes,
        });
    }
    let frame_count = frame_count.unwrap_or(1);
    Ok((width, height, frame_count, parsed))
}

/// Decodes the sprite sheet, compositing every layer in order.
pub(crate) fn decode(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    decode_with_meta(input).map(|(_, _, _, image)| image)
}

fn decode_with_meta(input: &[u8]) -> Result<(u32, u32, u32, DynamicImage), ConvertError> {
    let (width, height, frame_count, layers) = parse_layers(input)?;
    let canvas_width = width
        .checked_mul(frame_count)
        .ok_or_else(|| piskel_error("the sprite sheet dimensions overflow"))?;
    if canvas_width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(piskel_error(format!(
            "the sprite sheet is {canvas_width} x {height}, over the {MAX_IMAGE_DIMENSION}-pixel limit"
        )));
    }
    let pixel_count = (canvas_width as u64)
        .checked_mul(u64::from(height))
        .ok_or_else(|| piskel_error("the sprite sheet dimensions overflow"))?;
    if pixel_count.saturating_mul(4) > MAX_IMAGE_ALLOC {
        return Err(piskel_error("the sprite sheet is too large to decode"));
    }
    let mut canvas = vec![0_u8; (canvas_width as usize) * (height as usize) * 4];
    for layer in layers {
        let image = image::load_from_memory_with_format(&layer.png, image::ImageFormat::Png)
            .map_err(|error| piskel_error(error.to_string()))?
            .to_rgba8();
        composite(&mut canvas, canvas_width, height, &image, layer.opacity);
    }
    let image = RgbaImage::from_raw(canvas_width, height, canvas)
        .ok_or_else(|| piskel_error("the composited sprite sheet has the wrong size"))?;
    Ok((width, height, frame_count, DynamicImage::ImageRgba8(image)))
}

/// Slices the composited sprite sheet into one PNG per frame, named the way
/// the website names them: `<stem>_Frame0.png`, `<stem>_Frame1.png`, ...
pub(crate) fn frame_pngs(input: &[u8]) -> Result<(u32, u32, Vec<Vec<u8>>), ConvertError> {
    let (width, height, frame_count, sheet) = decode_with_meta(input)?;
    let sheet = sheet.to_rgba8();
    let mut frames = Vec::with_capacity(frame_count as usize);
    for index in 0..frame_count {
        let frame = image::imageops::crop_imm(&sheet, index * width, 0, width, height).to_image();
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(frame)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .map_err(|error| piskel_error(error.to_string()))?;
        frames.push(bytes.into_inner());
    }
    Ok((width, height, frames))
}

fn composite(
    canvas: &mut [u8],
    canvas_width: u32,
    canvas_height: u32,
    layer: &RgbaImage,
    opacity: f32,
) {
    if opacity <= 0.0 {
        return;
    }
    let layer_width = layer.width().min(canvas_width);
    let layer_height = layer.height().min(canvas_height);
    for y in 0..layer_height {
        for x in 0..layer_width {
            let source = layer.get_pixel(x, y).0;
            let source_alpha = f32::from(source[3]) / 255.0 * opacity;
            if source_alpha <= 0.0 {
                continue;
            }
            let index = ((y * canvas_width + x) * 4) as usize;
            let destination_alpha = f32::from(canvas[index + 3]) / 255.0;
            let out_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
            if out_alpha <= 0.0 {
                continue;
            }
            for channel in 0..3 {
                let source_value = f32::from(source[channel]) / 255.0;
                let destination_value = f32::from(canvas[index + channel]) / 255.0;
                let value = (source_value * source_alpha
                    + destination_value * destination_alpha * (1.0 - source_alpha))
                    / out_alpha;
                canvas[index + channel] = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            canvas[index + 3] = (out_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut output = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.as_chunks::<4>().0 {
        let mut values = [0_u8; 4];
        let mut padding = 0;
        for (index, byte) in chunk.iter().enumerate() {
            values[index] = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => {
                    padding += 1;
                    0
                }
                _ => return None,
            };
        }
        if padding > 2 {
            return None;
        }
        output.push((values[0] << 2) | (values[1] >> 4));
        if padding < 2 {
            output.push((values[1] << 4) | (values[2] >> 2));
        }
        if padding < 1 {
            output.push((values[2] << 6) | values[3]);
        }
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;

    fn png_data_url(width: u32, height: u32, pixels: &[(u32, u32, [u8; 4])]) -> String {
        let mut image = RgbaImage::new(width, height);
        for (x, y, pixel) in pixels {
            image.put_pixel(*x, *y, image::Rgba(*pixel));
        }
        let mut bytes = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        format!(
            "data:image/png;base64,{}",
            crate::shared::base64_encode(&bytes.into_inner())
        )
    }

    fn piskel_fixture() -> Vec<u8> {
        let bottom = png_data_url(4, 2, &[(0, 0, [255, 0, 0, 255]), (2, 0, [0, 255, 0, 255])]);
        let top = png_data_url(4, 2, &[(0, 0, [0, 0, 255, 128])]);
        let layer_bottom = serde_json::json!({
            "frameCount": 2,
            "opacity": 1.0,
            "chunks": [{ "base64PNG": bottom }]
        })
        .to_string();
        let layer_top = serde_json::json!({
            "frameCount": 2,
            "opacity": 0.5,
            "chunks": [{ "base64PNG": top }]
        })
        .to_string();
        serde_json::json!({
            "modelVersion": 2,
            "piskel": {
                "width": 2,
                "height": 2,
                "layers": [layer_bottom, layer_top]
            }
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn decodes_layers_into_a_sprite_sheet() {
        let bytes = piskel_fixture();
        assert!(is_piskel(&bytes));
        let image = decode(&bytes).unwrap();
        assert_eq!((image.width(), image.height()), (4, 2));
        let rgba = image.to_rgba8();
        assert_eq!(rgba.get_pixel(0, 0).0, [191, 0, 64, 255]);
        assert_eq!(rgba.get_pixel(2, 0).0, [0, 255, 0, 255]);
        assert_eq!(rgba.get_pixel(1, 0).0, [0, 0, 0, 0]);
    }

    #[test]
    fn converts_piskel_to_png_and_frame_zip() {
        let bytes = piskel_fixture();
        let png = convert_bytes("sprite.piskel", &bytes, OutputFormat::Png).unwrap();
        assert_eq!(png[0].name, std::path::PathBuf::from("sprite.png"));
        assert!(png[0].bytes.starts_with(b"\x89PNG"));
        let zip = convert_bytes("sprite.piskel", &bytes, OutputFormat::Zip).unwrap();
        assert_eq!(zip[0].name, std::path::PathBuf::from("sprite.zip"));
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip[0].bytes)).unwrap();
        assert_eq!(archive.len(), 2);
        assert!(archive.by_name("sprite_Frame0.png").is_ok());
        assert!(archive.by_name("sprite_Frame1.png").is_ok());
    }

    #[test]
    fn rejects_other_piskel_versions() {
        let bytes = br#"{"modelVersion":1,"piskel":{"width":1,"height":1,"layers":[]}}"#;
        assert!(decode(bytes).is_err());
    }
}

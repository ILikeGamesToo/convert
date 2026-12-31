// SPDX-License-Identifier: GPL-2.0-or-later

//! Codecs backed by pure-Rust crates: EXR, DICOM, JPEG 2000, PCX, Aseprite,
//! PICT, raw G3/G4 fax, PTIF, PSB, VST and the JPEG-based JPS/MPO pair.

use super::{check_dimensions, decode_error, encode_error, luma_image, rgb_image, rgba_image};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use image::DynamicImage;
use std::io::Cursor;

const FAX_WIDTH: u32 = 2592;

pub(super) fn decode(
    input: &[u8],
    extension: Option<&str>,
) -> Result<Option<DynamicImage>, ConvertError> {
    if input.len() >= 4 && input[0..4] == [0x76, 0x2F, 0x31, 0x01] {
        return decode_exr(input).map(Some);
    }
    if input.starts_with(&[0x49, 0x49, 0xBC]) {
        return decode_jxr(input).map(Some);
    }
    if input.len() >= 132 && &input[128..132] == b"DICM" {
        return decode_dcm(input).map(Some);
    }
    if super::is_jp2(input) {
        return decode_jp2(input).map(Some);
    }
    if super::is_pcx(input) {
        return decode_pcx(input).map(Some);
    }
    if input.len() >= 6 && input[4] == 0xE0 && input[5] == 0xA5 {
        return decode_aseprite(input).map(Some);
    }
    if oxideav_pict::probe(input) {
        return decode_pct(input).map(Some);
    }
    if input.starts_with(b"8BPS") && input.get(4..6) == Some(&[0, 2]) {
        return crate::psd::decode_psb(input).map(Some);
    }
    match extension {
        Some("psb") => crate::psd::decode_psb(input).map(Some),
        Some("vst") => decode_tga(input).map(Some),
        Some("g3") => decode_g3(input).map(Some),
        Some("group4") => decode_g4(input).map(Some),
        Some("ptif") => decode_tiff(input).map(Some),
        Some("jps") | Some("mpo") => decode_jpeg(input).map(Some),
        _ => Ok(None),
    }
}

pub(super) fn encode(
    image: &DynamicImage,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    match target {
        OutputFormat::Exr => encode_exr(image).map(Some),
        OutputFormat::Jp2
        | OutputFormat::J2k
        | OutputFormat::J2c
        | OutputFormat::Jpc
        | OutputFormat::Jpm
        | OutputFormat::Jpt => encode_jp2(image, target).map(Some),
        OutputFormat::Pcx => encode_pcx(image).map(Some),
        OutputFormat::Aseprite | OutputFormat::Ase => encode_aseprite(image).map(Some),
        OutputFormat::Pct => encode_pct(image).map(Some),
        OutputFormat::G3 => encode_g3(image).map(Some),
        OutputFormat::Group4 => encode_g4(image).map(Some),
        OutputFormat::Ptif => encode_ptif(image).map(Some),
        OutputFormat::Psb => Ok(Some(crate::psd::encode_psb(image))),
        OutputFormat::Vst => encode_tga(image).map(Some),
        OutputFormat::Jps => encode_jpeg(image, options).map(Some),
        _ => Ok(None),
    }
}

fn decode_exr(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    use exr::prelude::*;

    struct ExrPixels {
        width: usize,
        data: Vec<f32>,
    }

    let image = read()
        .no_deep_data()
        .largest_resolution_level()
        .rgba_channels(
            |size: Vec2<usize>, _: &RgbaChannels| ExrPixels {
                width: size.width(),
                data: vec![0.0_f32; size.width() * size.height() * 4],
            },
            |pixels: &mut ExrPixels,
             position: Vec2<usize>,
             (red, green, blue, alpha): (f32, f32, f32, f32)| {
                let index = (position.y() * pixels.width + position.x()) * 4;
                if index + 3 < pixels.data.len() {
                    pixels.data[index] = red;
                    pixels.data[index + 1] = green;
                    pixels.data[index + 2] = blue;
                    pixels.data[index + 3] = alpha;
                }
            },
        )
        .first_valid_layer()
        .all_attributes()
        .from_buffered(Cursor::new(input))
        .map_err(|error| decode_error("exr", error.to_string()))?;
    let layer = &image.layer_data;
    let width = layer.size.width() as u32;
    let height = layer.size.height() as u32;
    check_dimensions("exr", width, height)?;
    let pixels = &layer.channel_data.pixels;
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for chunk in pixels.data.as_chunks::<4>().0 {
        for value in chunk {
            rgba.push((value.clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    rgba_image("exr", width, height, rgba)
}

fn encode_exr(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    use exr::prelude::*;

    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let channels = SpecificChannels::rgba(|Vec2(x, y): Vec2<usize>| {
        let pixel = rgba.get_pixel(x as u32, y as u32);
        (
            f32::from(pixel[0]) / 255.0,
            f32::from(pixel[1]) / 255.0,
            f32::from(pixel[2]) / 255.0,
            f32::from(pixel[3]) / 255.0,
        )
    });
    let exr_image = Image::from_channels((width as usize, height as usize), channels);
    let mut cursor = Cursor::new(Vec::new());
    exr_image
        .write()
        .to_buffered(&mut cursor)
        .map_err(|error| encode_error("exr", error.to_string()))?;
    Ok(cursor.into_inner())
}

fn decode_jxr(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let image = jpeg_xr::decode_rgba8(input, &jpeg_xr::Limits::default())
        .map_err(|error| decode_error("jxr", error.to_string()))?;
    check_dimensions("jxr", image.width, image.height)?;
    let mut data = image.data;
    if image.premultiplied {
        for pixel in data.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 + alpha / 2)
                    .checked_div(alpha)
                    .unwrap_or(0)
                    .min(255) as u8;
            }
        }
    }
    if !data.is_empty() && data.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
    }
    let (data, width, height) =
        apply_jxr_orientation(data, image.width, image.height, image.orientation);
    rgba_image("jxr", width, height, data)
}

fn apply_jxr_orientation(
    data: Vec<u8>,
    width: u32,
    height: u32,
    orientation: u8,
) -> (Vec<u8>, u32, u32) {
    if orientation <= 1 || orientation > 8 {
        return (data, width, height);
    }
    let (out_width, out_height) = if orientation >= 5 {
        (height, width)
    } else {
        (width, height)
    };
    let mut output = vec![0u8; data.len()];
    for y in 0..height {
        for x in 0..width {
            let (target_x, target_y) = match orientation {
                2 => (width - 1 - x, y),
                3 => (width - 1 - x, height - 1 - y),
                4 => (x, height - 1 - y),
                5 => (y, x),
                6 => (height - 1 - y, x),
                7 => (height - 1 - y, width - 1 - x),
                8 => (y, width - 1 - x),
                _ => (x, y),
            };
            let source = ((y * width + x) * 4) as usize;
            let target = ((target_y * out_width + target_x) * 4) as usize;
            output[target..target + 4].copy_from_slice(&data[source..source + 4]);
        }
    }
    (output, out_width, out_height)
}

fn decode_dcm(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    use dicom_pixeldata::PixelDecoder;

    let object = dicom_object::from_reader(Cursor::new(input))
        .map_err(|error| decode_error("dcm", error.to_string()))?;
    let pixels = object
        .decode_pixel_data()
        .map_err(|error| decode_error("dcm", error.to_string()))?;
    let image = pixels
        .to_dynamic_image(0)
        .map_err(|error| decode_error("dcm", error.to_string()))?;
    check_dimensions("dcm", image.width(), image.height())?;
    Ok(image)
}

fn decode_jp2(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let image = oxideav_jpeg2000::decode_rgba8(input)
        .map_err(|error| decode_error("jp2", error.to_string()))?;
    rgba_image("jp2", image.width, image.height, image.data)
}

fn encode_jp2(image: &DynamicImage, target: OutputFormat) -> Result<Vec<u8>, ConvertError> {
    use oxideav_jpeg2000::{Container, EncodeOptions};

    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let container = match target {
        OutputFormat::J2k | OutputFormat::J2c | OutputFormat::Jpc => Container::J2k,
        _ => Container::Jp2,
    };
    let options = EncodeOptions::new().with_container(container);
    oxideav_jpeg2000::encode_rgba8(width, height, rgba.as_raw(), &options)
        .map_err(|error| encode_error("jp2", error.to_string()))
}

fn decode_pcx(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut reader =
        pcx::Reader::from_mem(input).map_err(|error| decode_error("pcx", error.to_string()))?;
    let (width, height) = reader.dimensions();
    check_dimensions("pcx", u32::from(width), u32::from(height))?;
    let mut rgb = vec![0_u8; usize::from(width) * usize::from(height) * 3];
    reader
        .read_rgb_pixels(&mut rgb)
        .map_err(|error| decode_error("pcx", error.to_string()))?;
    rgb_image("pcx", u32::from(width), u32::from(height), rgb)
}

fn encode_pcx(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let width = u16::try_from(width).map_err(|_| encode_error("pcx", "the image is too wide"))?;
    let height = u16::try_from(height).map_err(|_| encode_error("pcx", "the image is too tall"))?;
    let mut output = Vec::new();
    let mut writer = pcx::WriterRgb::new(&mut output, (width, height), (72, 72))
        .map_err(|error| encode_error("pcx", error.to_string()))?;
    let raw = rgb.as_raw();
    let row_bytes = usize::from(width) * 3;
    for y in 0..usize::from(height) {
        writer
            .write_row(&raw[y * row_bytes..(y + 1) * row_bytes])
            .map_err(|error| encode_error("pcx", error.to_string()))?;
    }
    writer
        .finish()
        .map_err(|error| encode_error("pcx", error.to_string()))?;
    Ok(output)
}

fn decode_aseprite(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    use aseprite::{AsepriteFile, CelKind, ColorMode, LayerKind};

    let file = AsepriteFile::from_reader(Cursor::new(input))
        .map_err(|error| decode_error("aseprite", error.to_string()))?;
    let width = u32::from(file.width());
    let height = u32::from(file.height());
    check_dimensions("aseprite", width, height)?;
    let mut canvas = vec![0_u8; (width as usize) * (height as usize) * 4];
    let palette = file.palette();
    let transparent = file.transparent_index();
    let frame = 0;
    for index in 0..file.layers().len() {
        let layer = &file.layers()[index];
        if layer.kind == LayerKind::Group || !layer.visible {
            continue;
        }
        let Some(layer_ref) = file.layer_ref(index) else {
            continue;
        };
        let Some(cel) = file.resolve_cel(layer_ref, frame) else {
            continue;
        };
        let (pixels, offset_x, offset_y) = match &cel.kind {
            CelKind::Raw { pixels, x, y } | CelKind::Compressed { pixels, x, y, .. } => {
                (pixels, *x, *y)
            }
            _ => continue,
        };
        let cel_width = usize::from(pixels.width);
        let cel_height = usize::from(pixels.height);
        let layer_opacity = f32::from(layer.opacity) / 255.0;
        let cel_opacity = f32::from(cel.opacity) / 255.0;
        let opacity = layer_opacity * cel_opacity;
        for y in 0..cel_height {
            let destination_y = i32::from(offset_y) + y as i32;
            if destination_y < 0 || destination_y >= height as i32 {
                continue;
            }
            for x in 0..cel_width {
                let destination_x = i32::from(offset_x) + x as i32;
                if destination_x < 0 || destination_x >= width as i32 {
                    continue;
                }
                let source = (y * cel_width + x) * file.color_mode().bytes_per_pixel();
                let (red, green, blue, alpha) = match file.color_mode() {
                    ColorMode::Rgba => (
                        pixels.data[source],
                        pixels.data[source + 1],
                        pixels.data[source + 2],
                        pixels.data[source + 3],
                    ),
                    ColorMode::Grayscale => {
                        let gray = pixels.data[source];
                        (gray, gray, gray, pixels.data[source + 1])
                    }
                    ColorMode::Indexed => {
                        let entry = usize::from(pixels.data[source]);
                        let color = palette.get(entry);
                        match color {
                            Some(color) => (
                                color.r,
                                color.g,
                                color.b,
                                if entry == usize::from(transparent) {
                                    0
                                } else {
                                    color.a
                                },
                            ),
                            None => (0, 0, 0, 0),
                        }
                    }
                    _ => (0, 0, 0, 0),
                };
                let source_alpha = f32::from(alpha) / 255.0 * opacity;
                if source_alpha <= 0.0 {
                    continue;
                }
                let destination =
                    ((destination_y as usize) * (width as usize) + destination_x as usize) * 4;
                let destination_alpha = f32::from(canvas[destination + 3]) / 255.0;
                let out_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
                if out_alpha <= 0.0 {
                    continue;
                }
                let blend = |source: u8, destination: u8| -> u8 {
                    let source = f32::from(source) / 255.0;
                    let destination = f32::from(destination) / 255.0;
                    let value = (source * source_alpha
                        + destination * destination_alpha * (1.0 - source_alpha))
                        / out_alpha;
                    (value.clamp(0.0, 1.0) * 255.0).round() as u8
                };
                canvas[destination] = blend(red, canvas[destination]);
                canvas[destination + 1] = blend(green, canvas[destination + 1]);
                canvas[destination + 2] = blend(blue, canvas[destination + 2]);
                canvas[destination + 3] = (out_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    rgba_image("aseprite", width, height, canvas)
}

fn encode_aseprite(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    use aseprite::{AsepriteFile, ColorMode, Pixels};

    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let width = u16::try_from(width)
        .map_err(|_| encode_error("aseprite", "the image is too wide for Aseprite"))?;
    let height = u16::try_from(height)
        .map_err(|_| encode_error("aseprite", "the image is too tall for Aseprite"))?;
    let mut file = AsepriteFile::new(width, height, ColorMode::Rgba);
    let layer = file.add_layer("Layer 1");
    let frame = file.add_frame(100);
    let pixels = Pixels::new(rgba.into_raw(), width, height, ColorMode::Rgba)
        .map_err(|error| encode_error("aseprite", error.to_string()))?;
    file.set_cel(layer, frame, pixels, 0, 0)
        .map_err(|error| encode_error("aseprite", error.to_string()))?;
    let mut output = Vec::new();
    file.write_to(&mut output)
        .map_err(|error| encode_error("aseprite", error.to_string()))?;
    Ok(output)
}

fn decode_pct(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let image = oxideav_pict::decode_rgba8(input)
        .map_err(|error| decode_error("pct", error.to_string()))?;
    rgba_image("pct", image.width, image.height, image.data)
}

fn encode_pct(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    oxideav_pict::encode_rgb8(
        width,
        height,
        rgb.as_raw(),
        &oxideav_pict::EncodeOptions::new(),
    )
    .map_err(|error| encode_error("pct", error.to_string()))
}

fn fax_luma(image: &DynamicImage) -> (Vec<u8>, u32, u32) {
    let luma = image.to_luma8();
    let (width, height) = luma.dimensions();
    let mut rows = vec![255_u8; (FAX_WIDTH as usize) * (height as usize)];
    let copy_width = (width as usize).min(FAX_WIDTH as usize);
    for y in 0..height as usize {
        for x in 0..copy_width {
            rows[y * FAX_WIDTH as usize + x] = luma.get_pixel(x as u32, y as u32)[0];
        }
    }
    (rows, FAX_WIDTH, height)
}

fn decode_g3(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut rows: Vec<Vec<u8>> = Vec::new();
    let result = fax::decoder::decode_g3(input.iter().copied(), |transitions| {
        let row: Vec<u8> = fax::decoder::pels(transitions, FAX_WIDTH)
            .map(|color| match color {
                fax::Color::White => 255,
                fax::Color::Black => 0,
            })
            .collect();
        rows.push(row);
    });
    if result.is_none() || rows.is_empty() {
        return Err(decode_error("g3", "the G3 fax data could not be decoded"));
    }
    let height = rows.len() as u32;
    check_dimensions("g3", FAX_WIDTH, height)?;
    let luma: Vec<u8> = rows.into_iter().flatten().collect();
    luma_image("g3", FAX_WIDTH, height, luma)
}

fn decode_g4(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut rows: Vec<Vec<u8>> = Vec::new();
    let result = fax::decoder::decode_g4(input.iter().copied(), FAX_WIDTH, None, |transitions| {
        let row: Vec<u8> = fax::decoder::pels(transitions, FAX_WIDTH)
            .map(|color| match color {
                fax::Color::White => 255,
                fax::Color::Black => 0,
            })
            .collect();
        rows.push(row);
    });
    if result.is_none() || rows.is_empty() {
        return Err(decode_error(
            "group4",
            "the Group 4 fax data could not be decoded",
        ));
    }
    let height = rows.len() as u32;
    check_dimensions("group4", FAX_WIDTH, height)?;
    let luma: Vec<u8> = rows.into_iter().flatten().collect();
    luma_image("group4", FAX_WIDTH, height, luma)
}

fn write_fax_run(
    writer: &mut fax::VecWriter,
    color: fax::Color,
    mut length: u32,
) -> Result<(), ConvertError> {
    use fax::BitWriter;

    let mut encode = |value: u16| -> Result<(), ConvertError> {
        let bits = match color {
            fax::Color::White => fax::maps::white::encode(value),
            fax::Color::Black => fax::maps::black::encode(value),
        }
        .ok_or_else(|| encode_error("g3", format!("no fax code for run length {value}")))?;
        writer.write(bits).expect("writing to a Vec cannot fail");
        Ok(())
    };
    while length >= 2560 {
        encode(2560)?;
        length -= 2560;
    }
    if length >= 64 {
        let chunk = length & !63;
        encode(chunk as u16)?;
        length -= chunk;
    }
    if length > 0 {
        encode(length as u16)?;
    }
    Ok(())
}

fn encode_g3(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    use fax::BitWriter;

    let (rows, width, height) = fax_luma(image);
    let mut writer = fax::VecWriter::new();
    let eol = fax::maps::EOL;
    for y in 0..height as usize {
        writer.write(eol).expect("writing to a Vec cannot fail");
        let row = &rows[y * width as usize..(y + 1) * width as usize];
        let mut color = fax::Color::White;
        let mut run = 0_u32;
        for &value in row {
            let pixel = if value < 128 {
                fax::Color::Black
            } else {
                fax::Color::White
            };
            if pixel == color {
                run += 1;
            } else {
                write_fax_run(&mut writer, color, run)?;
                color = pixel;
                run = 1;
            }
        }
        if run > 0 {
            write_fax_run(&mut writer, color, run)?;
        }
    }
    for _ in 0..6 {
        writer.write(eol).expect("writing to a Vec cannot fail");
    }
    Ok(writer.finish())
}

fn encode_g4(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let (rows, width, height) = fax_luma(image);
    let mut encoder = fax::encoder::Encoder::new(fax::VecWriter::new());
    for y in 0..height as usize {
        let row = &rows[y * width as usize..(y + 1) * width as usize];
        let pels = row.iter().map(|&value| {
            if value < 128 {
                fax::Color::Black
            } else {
                fax::Color::White
            }
        });
        encoder
            .encode_line(pels, width)
            .expect("writing to a Vec cannot fail");
    }
    let writer = encoder.finish().expect("writing to a Vec cannot fail");
    Ok(writer.finish())
}

fn decode_tiff(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let image = image::load_from_memory_with_format(input, image::ImageFormat::Tiff)
        .map_err(|error| decode_error("ptif", error.to_string()))?;
    check_dimensions("ptif", image.width(), image.height())?;
    Ok(image)
}

fn encode_ptif(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    use tiff::encoder::colortype::RGBA8;

    let mut cursor = Cursor::new(Vec::new());
    let mut encoder = tiff::encoder::TiffEncoder::new(&mut cursor)
        .map_err(|error| encode_error("ptif", error.to_string()))?;
    let mut level = image.to_rgba8();
    loop {
        let (width, height) = level.dimensions();
        encoder
            .write_image::<RGBA8>(width, height, level.as_raw())
            .map_err(|error| encode_error("ptif", error.to_string()))?;
        if width <= 64 && height <= 64 {
            break;
        }
        let next_width = (width / 2).max(1);
        let next_height = (height / 2).max(1);
        level = image::imageops::resize(
            &level,
            next_width,
            next_height,
            image::imageops::FilterType::Triangle,
        );
    }
    Ok(cursor.into_inner())
}

fn decode_tga(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let image = image::load_from_memory_with_format(input, image::ImageFormat::Tga)
        .map_err(|error| decode_error("vst", error.to_string()))?;
    check_dimensions("vst", image.width(), image.height())?;
    Ok(image)
}

fn encode_tga(image: &DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let rgba = image.to_rgba8();
    let mut output = Cursor::new(Vec::new());
    rgba.write_to(&mut output, image::ImageFormat::Tga)
        .map_err(|error| encode_error("vst", error.to_string()))?;
    Ok(output.into_inner())
}

fn decode_jpeg(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let image = image::load_from_memory_with_format(input, image::ImageFormat::Jpeg)
        .map_err(|error| decode_error("jpeg", error.to_string()))?;
    check_dimensions("jpeg", image.width(), image.height())?;
    Ok(image)
}

fn encode_jpeg(image: &DynamicImage, options: ConversionOptions) -> Result<Vec<u8>, ConvertError> {
    let quality = options
        .jpeg_quality
        .unwrap_or(ConversionOptions::DEFAULT_JPEG_QUALITY)
        .clamp(1, 100);
    let rgb = image.to_rgb8();
    let mut output = Cursor::new(Vec::new());
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality);
    encoder
        .encode_image(&rgb)
        .map_err(|error| encode_error("jpeg", error.to_string()))?;
    Ok(output.into_inner())
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Image decoding, EXIF orientation, compositing and encoding.

use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::image_metadata::{ExifField, ExifValue, ImageMetadata};
use crate::options::ConversionOptions;
use image::ImageEncoder;
use std::io::Cursor;

pub(crate) mod anim;
pub(crate) mod apng;
pub(crate) mod avif;
pub(crate) mod avif_anim;
pub(crate) mod gif87;
pub(crate) mod gif_anim;
pub(crate) mod heic;
pub(crate) mod jng;
pub(crate) mod jxl;
pub(crate) mod webp_anim;

pub(crate) const MAX_SVG_DIMENSION: u32 = 8_192;

pub(crate) const MAX_SVG_PIXELS: u64 = 32_000_000;

pub(crate) const MAX_IMAGE_DIMENSION: u32 = 32_768;

pub(crate) const MAX_IMAGE_ALLOC: u64 = 512 * 1024 * 1024;

/// Decoder limits shared by the animated-image paths.
pub(crate) fn animation_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    limits
}

/// Maps the `image` crate's loop count to the 16-bit WebP/GIF loop field,
/// where `0` means infinite.
pub(crate) fn loop_count_u16(loop_count: image::metadata::LoopCount) -> u16 {
    match loop_count {
        image::metadata::LoopCount::Infinite => 0,
        image::metadata::LoopCount::Finite(count) => u16::try_from(count.get()).unwrap_or(u16::MAX),
    }
}

/// Whether the bytes start with a GIF signature.
pub(crate) fn is_gif_bytes(input: &[u8]) -> bool {
    input.starts_with(b"GIF87a") || input.starts_with(b"GIF89a")
}

/// Whether the bytes start with a WebP RIFF container.
pub(crate) fn is_webp_bytes(input: &[u8]) -> bool {
    input.starts_with(b"RIFF") && input.get(8..12) == Some(b"WEBP")
}

/// Decodes every frame of an animated input, or returns `None` when the input
/// is not one of the animated-capable formats.
pub(crate) fn decode_animation(input: &[u8]) -> Result<Option<anim::Animation>, ConvertError> {
    anim::decode(input)
}

/// Encodes a decoded animation as an animated GIF. A single frame keeps its
/// delay and gets no loop extension.
pub(crate) fn encode_animation_gif(animation: &anim::Animation) -> Result<Vec<u8>, ConvertError> {
    gif_anim::encode_animation(animation)
}

/// Encodes a decoded animation as an animated WebP, or returns `None` when it
/// has a single frame and the still-image path should handle it.
pub(crate) fn encode_animation_webp(
    animation: &anim::Animation,
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Option<Vec<u8>>, ConvertError> {
    webp_anim::encode_animation(animation, metadata, options)
}

/// Encodes a decoded animation as an APNG. A single frame becomes a still PNG
/// with no `acTL` chunk.
pub(crate) fn encode_animation_apng(animation: &anim::Animation) -> Result<Vec<u8>, ConvertError> {
    apng::encode(animation)
}

/// Encodes a decoded animation as an AVIF image sequence.
pub(crate) fn encode_animation_avif(
    animation: &anim::Animation,
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    avif::encode_animation(animation, metadata, options)
}

pub(crate) fn load_image(
    input: &[u8],
    options: ConversionOptions,
) -> Result<image::DynamicImage, ConvertError> {
    load_image_with_extension(input, None, options)
}

pub(crate) fn load_image_with_extension(
    input: &[u8],
    extension: Option<&str>,
    options: ConversionOptions,
) -> Result<image::DynamicImage, ConvertError> {
    let image = if let Some(image) = crate::extra_images::decode(input, extension)? {
        image
    } else if crate::shared::is_avif_input(input) {
        avif::decode(input)?
    } else if crate::shared::is_heic_input(input) {
        heic::decode(input)?
    } else if crate::shared::is_jxl_input(input) {
        jxl::decode_still(input)?
    } else if crate::shared::is_jng_input(input) {
        jng::decode(input)?
    } else if input.starts_with(b"8BPS") {
        crate::psd::decode(input)?
    } else if input.starts_with(b"DDS ") {
        crate::dds::decode(input)?
    } else if crate::shared::is_apng_input(input) {
        // A still PNG target takes the first animation frame, not a separate
        // default image that APNG uses as a thumbnail.
        match apng::decode(input) {
            Ok(Some(animation)) if !animation.frames.is_empty() => image::DynamicImage::ImageRgba8(
                animation
                    .frames
                    .into_iter()
                    .next()
                    .expect("checked non-empty")
                    .image,
            ),
            _ => decode_guessed_image(input)?,
        }
    } else {
        decode_guessed_image(input)?
    };
    if !options.image_apply_exif_orientation {
        return Ok(image);
    }
    Ok(match exif_orientation(input) {
        Some(orientation) if orientation != 1 => apply_orientation(image, orientation),
        _ => image,
    })
}

fn decode_guessed_image(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let mut reader = image::ImageReader::new(Cursor::new(input)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    Ok(reader.decode()?)
}

/// Reads the EXIF orientation tag from JPEG, TIFF, PNG (`eXIf`), AVIF and HEIC
/// (the `Exif` metadata item) input.
///
/// A duplicated orientation tag in the primary image IFD, or across multiple
/// primary EXIF segments, is ambiguous, so it is ignored rather than picking
/// one and potentially rotating the image the wrong way. The same is true of a
/// missing or malformed tag; callers then leave the pixels alone.
pub(crate) fn exif_orientation(input: &[u8]) -> Option<u16> {
    let mut orientations = Vec::new();
    if crate::shared::is_avif_input(input) {
        orientations.extend(avif::exif_orientations(input));
    } else if crate::shared::is_heic_input(input) {
        orientations.extend(heic::exif_orientations(input));
    } else if input.starts_with(&[0xFF, 0xD8]) {
        let mut position = 2;
        while position + 4 <= input.len() {
            if input[position] != 0xFF {
                position += 1;
                continue;
            }
            let marker = input[position + 1];
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                position += 2;
                continue;
            }
            if marker == 0xDA || marker == 0xD9 {
                break;
            }
            let length = u16::from_be_bytes([input[position + 2], input[position + 3]]) as usize;
            if length < 2 {
                break;
            }
            if marker == 0xE1 {
                if let Some(segment) = input.get(position + 4..position + 2 + length) {
                    if let Some(tiff) = segment.strip_prefix(b"Exif\0\0") {
                        orientations.extend(tiff_orientations(tiff));
                    }
                }
            }
            position = match position.checked_add(2 + length) {
                Some(next) => next,
                None => break,
            };
        }
    } else if input.starts_with(b"II*\0") || input.starts_with(b"MM\0*") {
        orientations.extend(tiff_orientations(input));
    } else if input.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut position = 8;
        while position + 8 <= input.len() {
            let length = match input.get(position..position + 4) {
                Some(bytes) => u32::from_be_bytes(bytes.try_into().ok()?) as usize,
                None => break,
            };
            let kind = match input.get(position + 4..position + 8) {
                Some(kind) => kind,
                None => break,
            };
            let body_start = position + 8;
            let body_end = match body_start.checked_add(length) {
                Some(end) => end,
                None => break,
            };
            let body = match input.get(body_start..body_end) {
                Some(body) => body,
                None => break,
            };
            if kind == b"eXIf" {
                orientations.extend(tiff_orientations(body));
            }
            if kind == b"IEND" {
                break;
            }
            position = match position.checked_add(12 + length) {
                Some(next) => next,
                None => break,
            };
        }
    }
    match orientations.as_slice() {
        [orientation] => Some(*orientation),
        _ => None,
    }
}

/// Collects orientation tags from the primary image IFD (IFD0) only.
///
/// A thumbnail IFD can carry its own orientation tag, but that tag describes
/// the thumbnail rather than the main image. Returning every primary tag lets
/// the caller detect duplicates across EXIF segments.
pub(crate) fn tiff_orientations(tiff: &[u8]) -> Vec<u16> {
    let little = tiff.starts_with(b"II");
    let mut orientations = Vec::new();
    if !little && !tiff.starts_with(b"MM") {
        return orientations;
    }
    let read16 = |position: usize| -> Option<u16> {
        let bytes = tiff.get(position..position + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let read32 = |position: usize| -> Option<u32> {
        let bytes = tiff.get(position..position + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let ifd = match read32(4) {
        Some(ifd) => ifd as usize,
        None => return orientations,
    };
    let entries = match read16(ifd) {
        Some(entries) => usize::from(entries),
        None => return orientations,
    };
    for index in 0..entries {
        let entry = ifd + 2 + index * 12;
        if read16(entry) == Some(0x0112)
            && read16(entry + 2) == Some(3)
            && read32(entry + 4) == Some(1)
        {
            if let Some(value) = read16(entry + 8) {
                orientations.push(value);
            }
        }
    }
    orientations
}

pub(crate) fn set_tiff_orientation(tiff: &mut [u8], orientation: u16) {
    let little = tiff.starts_with(b"II");
    if !little && !tiff.starts_with(b"MM") {
        return;
    }
    let read16 = |bytes: &[u8], position: usize| -> Option<u16> {
        let bytes = bytes.get(position..position + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let read32 = |bytes: &[u8], position: usize| -> Option<u32> {
        let bytes = bytes.get(position..position + 4)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    let Some(ifd) = read32(tiff, 4).map(|offset| offset as usize) else {
        return;
    };
    let Some(entries) = read16(tiff, ifd).map(usize::from) else {
        return;
    };
    for index in 0..entries {
        let entry = ifd + 2 + index * 12;
        if read16(tiff, entry) == Some(0x0112)
            && read16(tiff, entry + 2) == Some(3)
            && read32(tiff, entry + 4) == Some(1)
        {
            let value = if little {
                orientation.to_le_bytes()
            } else {
                orientation.to_be_bytes()
            };
            if let Some(slot) = tiff.get_mut(entry + 8..entry + 10) {
                slot.copy_from_slice(&value);
            }
        }
    }
}

pub(crate) fn apply_orientation(
    image: image::DynamicImage,
    orientation: u16,
) -> image::DynamicImage {
    match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    }
}

pub(crate) fn composite_channel(source: u8, alpha: u8, background: u8) -> u8 {
    let alpha = u16::from(alpha);
    let inverse = 255 - alpha;
    ((u16::from(source) * alpha + u16::from(background) * inverse + 127) / 255) as u8
}

/// Composites transparent pixels onto an opaque background using straight-alpha
/// blending: `source * alpha + background * (1 - alpha)`.
pub(crate) fn flatten_image(
    image: image::DynamicImage,
    background: [u8; 3],
) -> image::DynamicImage {
    if !image.color().has_alpha() {
        return image;
    }
    let rgba = image.to_rgba8();
    let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
    for (pixel, output) in rgba.pixels().zip(rgb.pixels_mut()) {
        for channel in 0..3 {
            output[channel] = composite_channel(pixel[channel], pixel[3], background[channel]);
        }
    }
    image::DynamicImage::ImageRgb8(rgb)
}

fn encode_dds(image: &image::DynamicImage) -> Vec<u8> {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut out = Vec::with_capacity(128 + (width * height * 4) as usize);
    out.extend_from_slice(b"DDS ");
    out.extend_from_slice(&124_u32.to_le_bytes());
    out.extend_from_slice(&0x100F_u32.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&(width * 4).to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&[0_u8; 44]);
    out.extend_from_slice(&32_u32.to_le_bytes());
    out.extend_from_slice(&0x41_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&32_u32.to_le_bytes());
    out.extend_from_slice(&0x00FF0000_u32.to_le_bytes());
    out.extend_from_slice(&0x0000FF00_u32.to_le_bytes());
    out.extend_from_slice(&0x000000FF_u32.to_le_bytes());
    out.extend_from_slice(&0xFF000000_u32.to_le_bytes());
    out.extend_from_slice(&0x1000_u32.to_le_bytes());
    out.extend_from_slice(&[0_u8; 16]);
    for pixel in rgba.pixels() {
        let [red, green, blue, alpha] = pixel.0;
        out.extend_from_slice(&[blue, green, red, alpha]);
    }
    out
}

fn encode_icns(image: &image::DynamicImage) -> Result<Vec<u8>, ConvertError> {
    const SIZES: [u32; 7] = [16, 32, 64, 128, 256, 512, 1024];
    const TYPES: [&[u8; 4]; 7] = [
        b"icp4", b"icp5", b"icp6", b"ic07", b"ic08", b"ic09", b"ic10",
    ];
    let max_dimension = image.width().max(image.height()).max(1);
    let largest = SIZES
        .iter()
        .copied()
        .find(|size| max_dimension <= *size)
        .unwrap_or(1024);
    let mut chunks: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
    for (size, kind) in SIZES.iter().copied().zip(TYPES) {
        if size > largest {
            break;
        }
        let resized = image.resize_exact(size, size, image::imageops::FilterType::Lanczos3);
        let mut png = Vec::new();
        resized
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(ConvertError::Image)?;
        chunks.push((kind, png));
    }
    let total: usize = 8 + chunks
        .iter()
        .map(|(_, bytes)| 8 + bytes.len())
        .sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&(total as u32).to_be_bytes());
    for (kind, bytes) in chunks {
        out.extend_from_slice(kind);
        out.extend_from_slice(&((bytes.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(&bytes);
    }
    Ok(out)
}

fn encode_cur(
    image: &image::DynamicImage,
    options: ConversionOptions,
    metadata: &ImageMetadata,
) -> Result<Vec<u8>, ConvertError> {
    let mut bytes =
        encode_image_with_metadata(image.clone(), OutputFormat::Ico, options, metadata)?;
    if bytes.len() < 6 {
        return Err(ConvertError::Image(image::ImageError::Encoding(
            image::error::EncodingError::new(
                image::error::ImageFormatHint::Exact(image::ImageFormat::Ico),
                "the ICO encoder produced a truncated header",
            ),
        )));
    }
    bytes[2] = 2;
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    for index in 0..count {
        let entry = 6 + index * 16;
        if entry + 8 > bytes.len() {
            break;
        }
        bytes[entry + 4..entry + 8].fill(0);
    }
    Ok(bytes)
}

pub(crate) fn encode_image(
    image: image::DynamicImage,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    encode_image_with_metadata(image, target, options, &ImageMetadata::default())
}

/// Encodes an image, carrying the source's EXIF and ICC profile into the
/// targets that can hold them. Targets without a metadata container ignore
/// the blocks: the caller has nothing extra to do for them.
pub(crate) fn encode_image_with_metadata(
    image: image::DynamicImage,
    target: OutputFormat,
    options: ConversionOptions,
    metadata: &ImageMetadata,
) -> Result<Vec<u8>, ConvertError> {
    if let Some(bytes) = crate::extra_images::encode(&image, target, options)? {
        return Ok(bytes);
    }
    if target == OutputFormat::Jxl {
        return jxl::encode_still(&image, metadata, options);
    }
    if target == OutputFormat::Avif {
        return avif::encode_still(&image, metadata, options);
    }
    if target == OutputFormat::Gif87 {
        return gif87::encode_still(&image, options);
    }
    if target == OutputFormat::Jng {
        return jng::encode(&image, metadata, options);
    }
    if target == OutputFormat::Dds {
        return Ok(encode_dds(&image));
    }
    if target == OutputFormat::Psd {
        return Ok(crate::psd::encode(&image));
    }
    if target == OutputFormat::Icns {
        return encode_icns(&image);
    }
    if target == OutputFormat::Cur {
        return encode_cur(&image, options, metadata);
    }
    if target == OutputFormat::Eps {
        let image = flatten_image(image, options.image_background);
        return Ok(crate::eps::encode(&image));
    }
    if target == OutputFormat::Ps {
        let image = flatten_image(image, options.image_background);
        return Ok(crate::eps::encode_ps(&image));
    }
    if target == OutputFormat::Epi {
        let image = flatten_image(image, options.image_background);
        return Ok(crate::eps::encode_epi(&image));
    }
    if target == OutputFormat::Mpc {
        return Err(ConvertError::MpcPair);
    }
    let format = target
        .image_format()
        .expect("encode_image is only called for image targets");

    let image = if target.uses_image_background() {
        flatten_image(image, options.image_background)
    } else {
        image
    };

    if matches!(
        target,
        OutputFormat::Ppm
            | OutputFormat::Pbm
            | OutputFormat::Pgm
            | OutputFormat::Pam
            | OutputFormat::Pnm
    ) {
        return encode_pnm_image(image, target);
    }

    let image = match format {
        image::ImageFormat::Hdr => image::DynamicImage::ImageRgb32F(image.to_rgb32f()),
        image::ImageFormat::Jpeg | image::ImageFormat::Bmp => {
            image::DynamicImage::ImageRgb8(image.to_rgb8())
        }
        image::ImageFormat::Ico => image::DynamicImage::ImageRgba8(fit_icon(image)),
        image::ImageFormat::Gif | image::ImageFormat::Tga | image::ImageFormat::Qoi => {
            image::DynamicImage::ImageRgba8(image.to_rgba8())
        }
        image::ImageFormat::Farbfeld => image::DynamicImage::ImageRgba16(image.to_rgba16()),
        _ => {
            if matches!(
                image.color(),
                image::ColorType::Rgb32F | image::ColorType::Rgba32F
            ) {
                image::DynamicImage::ImageRgba8(image.to_rgba8())
            } else {
                image
            }
        }
    };

    if target == OutputFormat::Tiff {
        return encode_tiff_with_metadata(&image, metadata);
    }
    let capped;
    let metadata = if format == image::ImageFormat::Jpeg && !metadata.is_empty() {
        capped = metadata.capped_for_jpeg();
        &capped
    } else {
        metadata
    };

    let mut output = Cursor::new(Vec::new());
    if format == image::ImageFormat::Jpeg {
        let quality = options
            .jpeg_quality
            .unwrap_or(ConversionOptions::DEFAULT_JPEG_QUALITY)
            .clamp(1, 100);
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality);
        set_encoder_metadata(&mut encoder, metadata)?;
        image.write_with_encoder(encoder)?;
    } else if format == image::ImageFormat::Png {
        let compression = match options.png_compression {
            Some(level) => image::codecs::png::CompressionType::Level(level.clamp(1, 9)),
            None => image::codecs::png::CompressionType::Fast,
        };
        let mut encoder = image::codecs::png::PngEncoder::new_with_quality(
            &mut output,
            compression,
            image::codecs::png::FilterType::Adaptive,
        );
        set_encoder_metadata(&mut encoder, metadata)?;
        image.write_with_encoder(encoder)?;
    } else if format == image::ImageFormat::WebP {
        if options.webp_lossless {
            let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut output);
            set_encoder_metadata(&mut encoder, metadata)?;
            image.write_with_encoder(encoder)?;
        } else {
            return encode_lossy_webp(&image, options, metadata);
        }
    } else {
        image.write_to(&mut output, format)?;
    }
    Ok(output.into_inner())
}

/// The lossy WebP encoder settings for the configured quality.
pub(crate) fn webp_lossy_config(options: ConversionOptions) -> webp_lossy::Config {
    let quality = options
        .webp_quality
        .unwrap_or(ConversionOptions::DEFAULT_WEBP_QUALITY)
        .clamp(1, 100);
    webp_lossy::Config::new(f32::from(quality))
}

/// Wraps a lossy WebP encoder error as a conversion error.
pub(crate) fn webp_lossy_error(error: webp_lossy::EncodeError) -> ConvertError {
    ConvertError::Image(image::ImageError::Encoding(
        image::error::EncodingError::new(image::ImageFormat::WebP.into(), error.to_string()),
    ))
}

/// Encodes a still image as a lossy VP8 WebP at the configured quality.
fn encode_lossy_webp(
    image: &image::DynamicImage,
    options: ConversionOptions,
    metadata: &ImageMetadata,
) -> Result<Vec<u8>, ConvertError> {
    let mut encoder = webp_lossy::Encoder::new(webp_lossy_config(options));
    if let Some(icc) = &metadata.icc {
        encoder.set_icc_profile(icc.clone());
    }
    if let Some(exif) = &metadata.exif {
        encoder.set_exif(exif.clone());
    }
    let rgba = image.to_rgba8();
    encoder
        .encode_rgba(rgba.width(), rgba.height(), rgba.as_raw())
        .map_err(webp_lossy_error)
}

/// Hands the encoder the blocks this target can carry. Every encoder used here
/// supports both, so an error means an internal mistake rather than user input.
fn set_encoder_metadata(
    encoder: &mut impl ImageEncoder,
    metadata: &ImageMetadata,
) -> Result<(), ConvertError> {
    if metadata.is_empty() {
        return Ok(());
    }
    if let Some(icc) = metadata.icc.clone() {
        encoder
            .set_icc_profile(icc)
            .map_err(|error| ConvertError::Image(image::ImageError::Unsupported(error)))?;
    }
    if let Some(exif) = metadata.exif.clone() {
        encoder
            .set_exif_metadata(exif)
            .map_err(|error| ConvertError::Image(image::ImageError::Unsupported(error)))?;
    }
    Ok(())
}

/// Encodes a TIFF with its EXIF tags and ICC profile.
///
/// TIFF keeps metadata as tags in the image's own directory, so it cannot be
/// spliced into an encoded file the way JPEG/PNG/WebP segments can; this writes
/// the directory itself. The Exif IFD becomes an extra directory that the image
/// directory points at, and the GPS IFD is not carried because a GPS block is
/// mostly arrays of RATIONAL, which the writer has no multi-value form for.
fn encode_tiff_with_metadata(
    image: &image::DynamicImage,
    metadata: &ImageMetadata,
) -> Result<Vec<u8>, ConvertError> {
    use tiff::encoder::colortype::{
        Gray16, Gray8, RGB32Float, RGBA32Float, RGB16, RGB8, RGBA16, RGBA8,
    };

    let parsed = metadata
        .exif
        .as_deref()
        .and_then(crate::image_metadata::parse_exif);
    let mut output = Cursor::new(Vec::new());
    {
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut output).map_err(tiff_error)?;
        let exif_offset = match parsed.as_ref() {
            Some(directories) if !directories.exif.is_empty() => {
                let mut directory = encoder.extra_directory().map_err(tiff_error)?;
                for field in &directories.exif {
                    write_tiff_field(&mut directory, field);
                }
                let offset = directory.finish_with_offsets().map_err(tiff_error)?;
                Some(offset.offset)
            }
            _ => None,
        };
        let ifd0 = parsed
            .as_ref()
            .map(|directories| directories.ifd0.as_slice())
            .unwrap_or(&[]);
        match image {
            image::DynamicImage::ImageLuma8(buffer) => write_tiff_image::<Gray8>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageLuma16(buffer) => write_tiff_image::<Gray16>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageRgb8(buffer) => write_tiff_image::<RGB8>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageRgb16(buffer) => write_tiff_image::<RGB16>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageRgba8(buffer) => write_tiff_image::<RGBA8>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageRgba16(buffer) => write_tiff_image::<RGBA16>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageRgb32F(buffer) => write_tiff_image::<RGB32Float>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            image::DynamicImage::ImageRgba32F(buffer) => write_tiff_image::<RGBA32Float>(
                encoder,
                buffer.width(),
                buffer.height(),
                buffer.as_raw(),
                ifd0,
                metadata,
                exif_offset,
            ),
            other => {
                let rgba = other.to_rgba8();
                write_tiff_image::<RGBA8>(
                    encoder,
                    rgba.width(),
                    rgba.height(),
                    rgba.as_raw(),
                    ifd0,
                    metadata,
                    exif_offset,
                )
            }
        }?;
    }
    Ok(output.into_inner())
}

fn write_tiff_image<C>(
    mut encoder: tiff::encoder::TiffEncoder<&mut Cursor<Vec<u8>>>,
    width: u32,
    height: u32,
    data: &[C::Inner],
    ifd0: &[ExifField],
    metadata: &ImageMetadata,
    exif_offset: Option<u32>,
) -> Result<(), ConvertError>
where
    C: tiff::encoder::colortype::ColorType,
    [C::Inner]: tiff::encoder::TiffValue,
{
    let mut image = encoder.new_image::<C>(width, height).map_err(tiff_error)?;
    {
        let directory = image.encoder();
        for field in crate::image_metadata::carried_ifd0(ifd0) {
            write_tiff_field(directory, field);
        }
        if let Some(offset) = exif_offset {
            let _ = directory.write_tag(tiff::tags::Tag::Unknown(0x8769), offset);
        }
        if let Some(icc) = metadata.icc.as_ref() {
            let _ = directory.write_tag(tiff::tags::Tag::Unknown(0x8773), icc.as_slice());
        }
    }
    image.write_data(data).map_err(tiff_error)
}

/// Writes one EXIF field into a TIFF directory. A value the writer cannot
/// express in its declared type (a multi-value RATIONAL, a non-ASCII text tag
/// falls back to BYTE) is skipped rather than written under the wrong type.
fn write_tiff_field(
    directory: &mut tiff::encoder::DirectoryEncoder<
        '_,
        &mut Cursor<Vec<u8>>,
        tiff::encoder::TiffKindStandard,
    >,
    field: &ExifField,
) {
    use tiff::encoder::{Rational, SRational};
    use tiff::tags::Tag;

    let tag = Tag::Unknown(field.tag);
    match &field.value {
        ExifValue::Ascii(bytes) => {
            let text = bytes.strip_suffix(&[0]).unwrap_or(bytes);
            match std::str::from_utf8(text) {
                Ok(text) if text.is_ascii() && !text.contains('\0') => {
                    let _ = directory.write_tag(tag, text);
                }
                _ => {
                    let _ = directory.write_tag(tag, bytes.as_slice());
                }
            }
        }
        ExifValue::Bytes(bytes) => {
            let _ = directory.write_tag(tag, bytes.as_slice());
        }
        ExifValue::Short(values) if values.len() == 1 => {
            let _ = directory.write_tag(tag, values[0]);
        }
        ExifValue::Short(values) => {
            let _ = directory.write_tag(tag, values.as_slice());
        }
        ExifValue::Long(values) if values.len() == 1 => {
            let _ = directory.write_tag(tag, values[0]);
        }
        ExifValue::Long(values) => {
            let _ = directory.write_tag(tag, values.as_slice());
        }
        ExifValue::SShort(values) if values.len() == 1 => {
            let _ = directory.write_tag(tag, values[0]);
        }
        ExifValue::SShort(values) => {
            let _ = directory.write_tag(tag, values.as_slice());
        }
        ExifValue::SLong(values) if values.len() == 1 => {
            let _ = directory.write_tag(tag, values[0]);
        }
        ExifValue::SLong(values) => {
            let _ = directory.write_tag(tag, values.as_slice());
        }
        ExifValue::Rational(values) if values.len() == 1 => {
            let _ = directory.write_tag(
                tag,
                Rational {
                    n: values[0].0,
                    d: values[0].1,
                },
            );
        }
        ExifValue::SRational(values) if values.len() == 1 => {
            let _ = directory.write_tag(
                tag,
                SRational {
                    n: values[0].0,
                    d: values[0].1,
                },
            );
        }
        ExifValue::Float(values) if values.len() == 1 => {
            let _ = directory.write_tag(tag, values[0]);
        }
        ExifValue::Double(values) if values.len() == 1 => {
            let _ = directory.write_tag(tag, values[0]);
        }
        ExifValue::Rational(_)
        | ExifValue::SRational(_)
        | ExifValue::Float(_)
        | ExifValue::Double(_) => {}
    }
}

fn tiff_error(error: tiff::TiffError) -> ConvertError {
    ConvertError::Image(image::ImageError::IoError(std::io::Error::other(error)))
}

pub(crate) fn encode_pnm_image(
    image: image::DynamicImage,
    target: OutputFormat,
) -> Result<Vec<u8>, ConvertError> {
    use image::codecs::pnm::{PnmEncoder, PnmSubtype, SampleEncoding};

    let mut output = Cursor::new(Vec::new());
    match target {
        OutputFormat::Ppm | OutputFormat::Pnm => {
            let image = image.to_rgb8();
            PnmEncoder::new(&mut output)
                .with_subtype(PnmSubtype::Pixmap(SampleEncoding::Binary))
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    image::ExtendedColorType::Rgb8,
                )?;
        }
        OutputFormat::Pbm => {
            let image = image.to_luma8();
            let bits: Vec<u8> = image
                .pixels()
                .map(|pixel| u8::from(pixel[0] >= 128))
                .collect();
            PnmEncoder::new(&mut output)
                .with_subtype(PnmSubtype::Bitmap(SampleEncoding::Binary))
                .write_image(
                    &bits,
                    image.width(),
                    image.height(),
                    image::ExtendedColorType::L8,
                )?;
        }
        OutputFormat::Pgm => {
            let image = image.to_luma8();
            PnmEncoder::new(&mut output)
                .with_subtype(PnmSubtype::Graymap(SampleEncoding::Binary))
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    image::ExtendedColorType::L8,
                )?;
        }
        OutputFormat::Pam => {
            let image = image.to_rgba8();
            PnmEncoder::new(&mut output)
                .with_subtype(PnmSubtype::ArbitraryMap)
                .write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    image::ExtendedColorType::Rgba8,
                )?;
        }
        _ => unreachable!("only PNM-family targets reach this helper"),
    }
    Ok(output.into_inner())
}

pub(crate) fn fit_icon(image: image::DynamicImage) -> image::RgbaImage {
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width <= 256 && height <= 256 {
        return rgba;
    }
    let scale = 256.0 / width.max(height) as f32;
    let width = ((width as f32 * scale).round() as u32).max(1);
    let height = ((height as f32 * scale).round() as u32).max(1);
    image::imageops::resize(&rgba, width, height, image::imageops::FilterType::Lanczos3)
}

pub(crate) fn rasterize_svg(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let mut options = resvg::usvg::Options::default();
    let mut fontdb = resvg::usvg::fontdb::Database::new();
    fontdb.load_system_fonts();
    options.fontdb = std::sync::Arc::new(fontdb);

    let decompressed;
    let input = if input.starts_with(&[0x1f, 0x8b]) {
        decompressed = crate::archive::gunzip_bytes(input)?;
        decompressed.as_slice()
    } else {
        input
    };
    let tree = resvg::usvg::Tree::from_data(input, &options)
        .map_err(|error| ConvertError::Svg(error.to_string()))?;
    let size = tree.size().to_int_size();
    if size.width() == 0 || size.height() == 0 {
        return Err(ConvertError::Svg("the SVG has no visible size".to_owned()));
    }
    let width = size.width();
    let height = size.height();
    if width > MAX_SVG_DIMENSION || height > MAX_SVG_DIMENSION {
        return Err(ConvertError::SvgTooLarge);
    }
    if u64::from(width) * u64::from(height) > MAX_SVG_PIXELS {
        return Err(ConvertError::SvgTooLarge);
    }

    let mut pixmap =
        resvg::tiny_skia::Pixmap::new(width, height).ok_or(ConvertError::SvgTooLarge)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::default(),
        &mut pixmap.as_mut(),
    );
    let buffer = image::RgbaImage::from_raw(width, height, pixmap.take())
        .ok_or_else(|| ConvertError::Svg("could not read the rendered SVG pixels".to_owned()))?;
    Ok(image::DynamicImage::ImageRgba8(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::{convert_bytes, convert_bytes_with_options};
    use crate::error::ConvertError;
    use crate::format::OutputFormat;
    use crate::options::ConversionOptions;
    use crate::test_support::{png_fixture, tiff_with_orientations};
    use std::{io::Cursor, path::PathBuf};
    fn detailed_png_fixture() -> Vec<u8> {
        let mut pixels = image::RgbImage::new(64, 64);
        for (x, y, pixel) in pixels.enumerate_pixels_mut() {
            *pixel = image::Rgb([
                (x * 4) as u8,
                (y * 4) as u8,
                ((x * 17 + y * 29) % 256) as u8,
            ]);
        }
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }
    #[test]
    fn converts_between_supported_image_formats() {
        let result = convert_bytes("sample.png", &png_fixture(), OutputFormat::Webp).unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample.webp"));
        let decoded =
            image::load_from_memory_with_format(&result[0].bytes, image::ImageFormat::WebP)
                .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 2));
    }
    #[test]
    fn applies_jpeg_quality_and_png_compression_options() {
        let input = detailed_png_fixture();
        let low_quality = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Jpeg,
            ConversionOptions {
                jpeg_quality: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
        let high_quality = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Jpeg,
            ConversionOptions {
                jpeg_quality: Some(95),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(low_quality[0].name, PathBuf::from("sample.jpg"));
        assert_eq!(high_quality[0].name, PathBuf::from("sample.jpg"));
        assert!(
            high_quality[0].bytes.len() > low_quality[0].bytes.len(),
            "higher JPEG quality should produce a larger file"
        );
        assert!(image::load_from_memory_with_format(
            &high_quality[0].bytes,
            image::ImageFormat::Jpeg
        )
        .is_ok());

        let fast_png = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Png,
            ConversionOptions {
                png_compression: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        let best_png = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Png,
            ConversionOptions {
                png_compression: Some(9),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(fast_png[0].name, PathBuf::from("sample.png"));
        assert_eq!(best_png[0].name, PathBuf::from("sample.png"));
        assert!(
            best_png[0].bytes.len() <= fast_png[0].bytes.len(),
            "higher PNG compression should not produce a larger file"
        );
        assert!(
            image::load_from_memory_with_format(&best_png[0].bytes, image::ImageFormat::Png)
                .is_ok()
        );
    }
    #[test]
    fn converts_to_bmp_and_tiff_outputs() {
        for (target, extension, format) in [
            (OutputFormat::Bmp, "bmp", image::ImageFormat::Bmp),
            (OutputFormat::Tiff, "tiff", image::ImageFormat::Tiff),
        ] {
            let result = convert_bytes("sample.png", &png_fixture(), target).unwrap();
            assert_eq!(result[0].name, PathBuf::from(format!("sample.{extension}")));

            let decoded = image::load_from_memory_with_format(&result[0].bytes, format).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (2, 2));
        }
    }
    #[test]
    fn converts_bmp_and_tiff_inputs_to_png() {
        for (extension, format) in [
            ("bmp", image::ImageFormat::Bmp),
            ("tif", image::ImageFormat::Tiff),
            ("tiff", image::ImageFormat::Tiff),
        ] {
            let mut input = Cursor::new(Vec::new());
            image::load_from_memory(&png_fixture())
                .unwrap()
                .write_to(&mut input, format)
                .unwrap();

            let result = convert_bytes(
                &format!("sample.{extension}"),
                &input.into_inner(),
                OutputFormat::Png,
            )
            .unwrap();
            let decoded =
                image::load_from_memory_with_format(&result[0].bytes, image::ImageFormat::Png)
                    .unwrap();
            assert_eq!((decoded.width(), decoded.height()), (2, 2));
        }
    }
    #[test]
    fn converts_png_to_the_new_image_formats() {
        for (target, format) in [
            (OutputFormat::Gif, image::ImageFormat::Gif),
            (OutputFormat::Ico, image::ImageFormat::Ico),
            (OutputFormat::Ppm, image::ImageFormat::Pnm),
            (OutputFormat::Tga, image::ImageFormat::Tga),
            (OutputFormat::Qoi, image::ImageFormat::Qoi),
            (OutputFormat::Hdr, image::ImageFormat::Hdr),
            (OutputFormat::Farbfeld, image::ImageFormat::Farbfeld),
        ] {
            let result = convert_bytes("sample.png", &png_fixture(), target).unwrap();
            let decoded = image::load_from_memory_with_format(&result[0].bytes, format).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (2, 2));
        }
    }
    #[test]
    fn converts_png_to_dds_icns_and_cur() {
        let dds = convert_bytes("sample.png", &png_fixture(), OutputFormat::Dds).unwrap();
        assert_eq!(dds[0].name, PathBuf::from("sample.dds"));
        assert!(dds[0].bytes.starts_with(b"DDS "));
        let decoded = convert_bytes("sample.dds", &dds[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&decoded[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 2));

        let icns = convert_bytes("sample.png", &png_fixture(), OutputFormat::Icns).unwrap();
        assert_eq!(icns[0].name, PathBuf::from("sample.icns"));
        assert!(icns[0].bytes.starts_with(b"icns"));
        assert!(icns[0].bytes.windows(4).any(|window| window == b"icp4"));
        assert!(icns[0]
            .bytes
            .windows(8)
            .any(|window| window == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));

        let cur = convert_bytes("sample.png", &png_fixture(), OutputFormat::Cur).unwrap();
        assert_eq!(cur[0].name, PathBuf::from("sample.cur"));
        assert_eq!(&cur[0].bytes[..4], &[0, 0, 2, 0]);
        assert!(u16::from_le_bytes([cur[0].bytes[4], cur[0].bytes[5]]) >= 1);
    }

    #[test]
    fn converts_png_to_pnm_variants() {
        for (target, extension, magic) in [
            (OutputFormat::Pbm, "pbm", &b"P4"[..]),
            (OutputFormat::Pgm, "pgm", &b"P5"[..]),
            (OutputFormat::Pam, "pam", &b"P7"[..]),
        ] {
            let converted = convert_bytes("sample.png", &png_fixture(), target).unwrap();
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("sample.{extension}"))
            );
            assert!(
                converted[0].bytes.starts_with(magic),
                "{extension} output is missing its magic number"
            );
            let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (2, 2));
            if target == OutputFormat::Pbm {
                assert!(
                    decoded.to_luma8().pixels().all(|pixel| pixel[0] == 0),
                    "dark pixels should stay black in a PBM"
                );
            }
        }
    }
    #[test]
    fn rasterizes_svg_images_to_raster_formats() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"><rect width="4" height="4" fill="#ff0000"/></svg>"##;
        let result = convert_bytes("icon.svg", svg, OutputFormat::Png).unwrap();
        assert_eq!(result[0].name, PathBuf::from("icon.png"));

        let decoded =
            image::load_from_memory_with_format(&result[0].bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (4, 4));
        let pixel = decoded.to_rgba8().get_pixel(1, 1).0;
        assert!(pixel[0] > 200 && pixel[1] < 40 && pixel[2] < 40);
    }
    #[test]
    fn rejects_oversized_svgs_before_allocating_a_pixmap() {
        let too_wide = br##"<svg xmlns="http://www.w3.org/2000/svg" width="9000" height="10"><rect width="9000" height="10"/></svg>"##;
        assert!(matches!(
            convert_bytes("huge.svg", too_wide, OutputFormat::Png),
            Err(ConvertError::SvgTooLarge)
        ));

        let too_many_pixels = br##"<svg xmlns="http://www.w3.org/2000/svg" width="8000" height="8000"><rect width="8000" height="8000"/></svg>"##;
        assert!(matches!(
            convert_bytes("huge.svg", too_many_pixels, OutputFormat::Png),
            Err(ConvertError::SvgTooLarge)
        ));
    }
    fn tiff_with_primary_and_thumbnail_orientations(primary: u16, thumbnail: u16) -> Vec<u8> {
        fn push_ifd(tiff: &mut Vec<u8>, orientation: u16, next_ifd: u32) {
            tiff.extend_from_slice(&1_u16.to_le_bytes());
            tiff.extend_from_slice(&0x0112_u16.to_le_bytes());
            tiff.extend_from_slice(&3_u16.to_le_bytes());
            tiff.extend_from_slice(&1_u32.to_le_bytes());
            tiff.extend_from_slice(&orientation.to_le_bytes());
            tiff.extend_from_slice(&[0, 0]);
            tiff.extend_from_slice(&next_ifd.to_le_bytes());
        }

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8_u32.to_le_bytes());
        let thumbnail_ifd = 8 + 2 + 12 + 4;
        push_ifd(&mut tiff, primary, thumbnail_ifd);
        push_ifd(&mut tiff, thumbnail, 0);
        tiff
    }
    fn jpeg_with_exif_orientations(image: &image::DynamicImage, orientations: &[u16]) -> Vec<u8> {
        jpeg_with_exif_tiff(image, &tiff_with_orientations(orientations))
    }
    fn jpeg_with_exif_tiff(image: &image::DynamicImage, tiff: &[u8]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        image
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut cursor,
                100,
            ))
            .unwrap();
        let jpeg = cursor.into_inner();
        let mut result = jpeg[..2].to_vec();
        let mut segment = b"Exif\0\0".to_vec();
        segment.extend_from_slice(tiff);
        result.extend_from_slice(&[0xFF, 0xE1]);
        result.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
        result.extend_from_slice(&segment);
        result.extend_from_slice(&jpeg[2..]);
        result
    }
    fn assert_rgb_near(actual: [u8; 3], expected: [u8; 3], tolerance: u8, label: &str) {
        for (channel, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert!(
                actual.abs_diff(expected) <= tolerance,
                "{label}: channel {channel} got {actual}, expected {expected}"
            );
        }
    }
    fn expected_composite(source: [u8; 3], alpha: u8, background: [u8; 3]) -> [u8; 3] {
        let alpha = u16::from(alpha);
        let inverse = 255 - alpha;
        std::array::from_fn(|channel| {
            ((u16::from(source[channel]) * alpha + u16::from(background[channel]) * inverse + 127)
                / 255) as u8
        })
    }
    #[test]
    fn preserves_jpeg_exif_without_double_rotating() {
        let source = image::RgbImage::from_fn(8, 8, |x, _| {
            if x < 4 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        });
        let input = jpeg_with_exif_orientations(&image::DynamicImage::ImageRgb8(source), &[6]);

        let rotated = convert_bytes("photo.jpg", &input, OutputFormat::Jpeg).unwrap();
        assert_eq!(exif_orientation(&rotated[0].bytes), Some(1));
        assert_eq!(
            image::load_from_memory(&rotated[0].bytes).unwrap().width(),
            8
        );

        let unrotated = convert_bytes_with_options(
            "photo.jpg",
            &input,
            OutputFormat::Jpeg,
            ConversionOptions {
                image_apply_exif_orientation: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(exif_orientation(&unrotated[0].bytes), Some(6));
    }
    #[test]
    fn exif_orientation_rotates_corners_and_ignores_duplicate_or_invalid_tags() {
        let mut source = image::RgbImage::new(16, 16);
        for (x, y, pixel) in source.enumerate_pixels_mut() {
            *pixel = match (x < 8, y < 8) {
                (true, true) => image::Rgb([255, 0, 0]),
                (false, true) => image::Rgb([0, 255, 0]),
                (true, false) => image::Rgb([0, 0, 255]),
                (false, false) => image::Rgb([255, 255, 0]),
            };
        }
        let source = image::DynamicImage::ImageRgb8(source);

        let oriented = jpeg_with_exif_orientations(&source, &[6]);
        assert_eq!(super::exif_orientation(&oriented), Some(6));
        let converted = convert_bytes("photo.jpg", &oriented, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (16, 16));
        let pixels = decoded.to_rgb8();
        assert_rgb_near(pixels.get_pixel(4, 4).0, [0, 0, 255], 35, "top-left");
        assert_rgb_near(pixels.get_pixel(12, 4).0, [255, 0, 0], 35, "top-right");
        assert_rgb_near(pixels.get_pixel(4, 12).0, [255, 255, 0], 35, "bottom-left");
        assert_rgb_near(pixels.get_pixel(12, 12).0, [0, 255, 0], 35, "bottom-right");

        let plain = jpeg_with_exif_orientations(&source, &[]);
        assert_eq!(super::exif_orientation(&plain), None);
        let plain = image::load_from_memory(
            &convert_bytes("plain.jpg", &plain, OutputFormat::Png).unwrap()[0].bytes,
        )
        .unwrap()
        .to_rgb8();
        assert_rgb_near(plain.get_pixel(4, 4).0, [255, 0, 0], 35, "plain top-left");

        let invalid = jpeg_with_exif_orientations(&source, &[9]);
        assert_eq!(super::exif_orientation(&invalid), Some(9));
        let invalid = image::load_from_memory(
            &convert_bytes("invalid.jpg", &invalid, OutputFormat::Png).unwrap()[0].bytes,
        )
        .unwrap()
        .to_rgb8();
        assert_rgb_near(
            invalid.get_pixel(4, 4).0,
            [255, 0, 0],
            35,
            "invalid top-left",
        );

        let duplicate = jpeg_with_exif_orientations(&source, &[6, 6]);
        assert_eq!(super::exif_orientation(&duplicate), None);
        let duplicate = image::load_from_memory(
            &convert_bytes("duplicate.jpg", &duplicate, OutputFormat::Png).unwrap()[0].bytes,
        )
        .unwrap()
        .to_rgb8();
        assert_rgb_near(
            duplicate.get_pixel(4, 4).0,
            [255, 0, 0],
            35,
            "duplicate top-left",
        );

        let disabled = convert_bytes_with_options(
            "photo.jpg",
            &oriented,
            OutputFormat::Png,
            ConversionOptions {
                image_apply_exif_orientation: false,
                ..Default::default()
            },
        )
        .unwrap();
        let disabled = image::load_from_memory(&disabled[0].bytes).unwrap();
        assert_eq!((disabled.width(), disabled.height()), (16, 16));
        assert_rgb_near(
            disabled.to_rgb8().get_pixel(4, 4).0,
            [255, 0, 0],
            35,
            "disabled top-left",
        );
    }
    #[test]
    fn exif_orientation_ignores_thumbnail_ifd_orientation() {
        let mut source = image::RgbImage::new(2, 1);
        source.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        source.put_pixel(1, 0, image::Rgb([0, 0, 255]));
        let source = image::DynamicImage::ImageRgb8(source);
        let jpeg =
            jpeg_with_exif_tiff(&source, &tiff_with_primary_and_thumbnail_orientations(6, 3));

        assert_eq!(super::exif_orientation(&jpeg), Some(6));
        let converted = convert_bytes("photo.jpg", &jpeg, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1, 2));
        let pixels = decoded.to_rgb8();
        let top = pixels.get_pixel(0, 0).0;
        let bottom = pixels.get_pixel(0, 1).0;
        assert!(top[0] > 200 && top[2] < 60, "top pixel is {top:?}");
        assert!(
            bottom[2] > 200 && bottom[0] < 60,
            "bottom pixel is {bottom:?}"
        );
    }
    #[test]
    fn applies_exif_orientation_when_loading_images() {
        let mut image = image::RgbImage::new(2, 1);
        image.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        image.put_pixel(1, 0, image::Rgb([0, 0, 255]));
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8_u32.to_le_bytes());
        tiff.extend_from_slice(&1_u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112_u16.to_le_bytes());
        tiff.extend_from_slice(&3_u16.to_le_bytes());
        tiff.extend_from_slice(&1_u32.to_le_bytes());
        tiff.extend_from_slice(&6_u16.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0_u32.to_le_bytes());
        let mut segment = b"Exif\0\0".to_vec();
        segment.extend_from_slice(&tiff);
        let mut oriented = jpeg[..2].to_vec();
        oriented.extend_from_slice(&[0xFF, 0xE1]);
        oriented.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
        oriented.extend_from_slice(&segment);
        oriented.extend_from_slice(&jpeg[2..]);

        assert_eq!(super::exif_orientation(&oriented), Some(6));
        let converted = convert_bytes("photo.jpg", &oriented, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (1, 2));
        let pixels = decoded.to_rgb8();
        let top = pixels.get_pixel(0, 0).0;
        let bottom = pixels.get_pixel(0, 1).0;
        assert!(top[0] > 200 && top[2] < 60, "top pixel is {top:?}");
        assert!(
            bottom[2] > 200 && bottom[0] < 60,
            "bottom pixel is {bottom:?}"
        );

        let unrotated = convert_bytes_with_options(
            "photo.jpg",
            &oriented,
            OutputFormat::Png,
            ConversionOptions {
                image_apply_exif_orientation: false,
                ..Default::default()
            },
        )
        .unwrap();
        let decoded = image::load_from_memory(&unrotated[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
    }
    #[test]
    fn composites_transparency_onto_the_configured_background() {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            1,
            1,
            image::Rgba([255, 0, 0, 0]),
        ))
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();

        let bmp = convert_bytes_with_options(
            "clear.png",
            &png,
            OutputFormat::Bmp,
            ConversionOptions {
                image_background: [0, 0, 255],
                ..Default::default()
            },
        )
        .unwrap();
        let decoded = image::load_from_memory(&bmp[0].bytes).unwrap().to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [0, 0, 255]);

        let default = convert_bytes("clear.png", &png, OutputFormat::Bmp).unwrap();
        let decoded = image::load_from_memory(&default[0].bytes)
            .unwrap()
            .to_rgb8();
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 255, 255]);
    }
    #[test]
    fn composites_transparency_into_jpeg_and_bmp_with_two_backgrounds() {
        let transparent = image::Rgba([255, 0, 0, 0]);
        let semi_transparent = image::Rgba([200, 100, 50, 128]);
        let opaque = image::Rgba([10, 200, 30, 255]);
        let mut rgba = image::RgbaImage::new(24, 8);
        for (x, _, pixel) in rgba.enumerate_pixels_mut() {
            *pixel = match x {
                0..=7 => transparent,
                8..=15 => semi_transparent,
                _ => opaque,
            };
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        for background in [[0, 0, 255], [12, 34, 56]] {
            let expected = [
                expected_composite([255, 0, 0], 0, background),
                expected_composite([200, 100, 50], 128, background),
                expected_composite([10, 200, 30], 255, background),
            ];
            for (target, format, tolerance) in [
                (OutputFormat::Jpeg, image::ImageFormat::Jpeg, 25),
                (OutputFormat::Bmp, image::ImageFormat::Bmp, 0),
            ] {
                let converted = convert_bytes_with_options(
                    "clear.png",
                    &png,
                    target,
                    ConversionOptions {
                        image_background: background,
                        jpeg_quality: Some(100),
                        ..Default::default()
                    },
                )
                .unwrap();
                let decoded = image::load_from_memory_with_format(&converted[0].bytes, format)
                    .unwrap()
                    .to_rgb8();
                assert_eq!((decoded.width(), decoded.height()), (24, 8));
                for (x, expected, label) in [
                    (4, expected[0], "transparent area"),
                    (12, expected[1], "semi-transparent area"),
                    (20, expected[2], "opaque area"),
                ] {
                    assert_rgb_near(decoded.get_pixel(x, 4).0, expected, tolerance, label);
                }
            }
        }
    }
    #[test]
    fn alpha_preserving_targets_ignore_the_configured_background() {
        let pixels = [
            image::Rgba([255, 0, 0, 0]),
            image::Rgba([200, 100, 50, 128]),
            image::Rgba([10, 200, 30, 255]),
        ];
        let mut rgba = image::RgbaImage::new(3, 1);
        for (x, pixel) in pixels.iter().enumerate() {
            rgba.put_pixel(x as u32, 0, *pixel);
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        for (target, format) in [
            (OutputFormat::Png, image::ImageFormat::Png),
            (OutputFormat::Webp, image::ImageFormat::WebP),
        ] {
            let converted = convert_bytes_with_options(
                "alpha.png",
                &png,
                target,
                ConversionOptions {
                    image_background: [1, 2, 3],
                    webp_lossless: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let decoded = image::load_from_memory_with_format(&converted[0].bytes, format).unwrap();
            assert!(
                decoded.color().has_alpha(),
                "{target:?} output lost its alpha channel"
            );
            let decoded = decoded.to_rgba8();
            assert_eq!((decoded.width(), decoded.height()), (3, 1));
            for (x, expected) in pixels.iter().enumerate() {
                assert_eq!(*decoded.get_pixel(x as u32, 0), *expected);
            }
        }
    }
    #[test]
    fn animated_gif_converts_to_a_single_frame() {
        use image::codecs::gif::{GifEncoder, Repeat};

        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        encoder.set_repeat(Repeat::Infinite).unwrap();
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

        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 2));
        let pixel = decoded.to_rgb8().get_pixel(0, 0).0;
        assert!(
            pixel[0] > 200 && pixel[2] < 60,
            "the first GIF frame was not retained: {pixel:?}"
        );
    }

    fn test_gif(repeat: image::codecs::gif::Repeat, frames: &[(u32, [u8; 4])]) -> Vec<u8> {
        use image::codecs::gif::GifEncoder;

        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        encoder.set_repeat(repeat).unwrap();
        encoder
            .encode_frames(frames.iter().map(|(delay, color)| {
                image::Frame::from_parts(
                    image::RgbaImage::from_pixel(2, 2, image::Rgba(*color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(*delay, 1),
                )
            }))
            .unwrap();
        drop(encoder);
        gif
    }

    fn webp_chunks(bytes: &[u8]) -> Vec<(&[u8; 4], &[u8])> {
        let mut chunks = Vec::new();
        let mut position = 12;
        while position + 8 <= bytes.len() {
            let kind = bytes[position..position + 4].try_into().unwrap();
            let size =
                u32::from_le_bytes(bytes[position + 4..position + 8].try_into().unwrap()) as usize;
            chunks.push((kind, &bytes[position + 8..position + 8 + size]));
            position += 8 + size + (size & 1);
        }
        chunks
    }

    #[test]
    fn animated_gif_converts_to_an_animated_webp() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Finite(3),
            &[
                (100, [255, 0, 0, 255]),
                (200, [0, 255, 0, 255]),
                (300, [0, 0, 255, 255]),
            ],
        );
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Webp).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animated.webp"));
        let bytes = &converted[0].bytes;
        assert!(bytes.starts_with(b"RIFF"));
        assert_eq!(&bytes[8..12], b"WEBP".as_slice());

        let chunks = webp_chunks(bytes);
        let flags = chunks
            .iter()
            .find(|(kind, _)| *kind == b"VP8X")
            .map(|(_, payload)| payload[0])
            .expect("VP8X chunk");
        assert_eq!(flags & 0x02, 0x02, "the animation flag is not set");
        let anim = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ANIM")
            .map(|(_, payload)| payload)
            .expect("ANIM chunk");
        assert_eq!(u16::from_le_bytes(anim[4..6].try_into().unwrap()), 3);
        let durations: Vec<u32> = chunks
            .iter()
            .filter(|(kind, _)| *kind == b"ANMF")
            .map(|(_, payload)| u32::from_le_bytes([payload[12], payload[13], payload[14], 0]))
            .collect();
        assert_eq!(durations, vec![100, 200, 300]);
        let anmf = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ANMF")
            .map(|(_, payload)| payload)
            .expect("ANMF chunk");
        assert_eq!(
            &anmf[16..20],
            b"VP8 ",
            "the default WebP animation is not lossy VP8"
        );

        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 3),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, channel)) in frames.iter().zip([(100, 0usize), (200, 1), (300, 2)]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            let pixel = frame.buffer().get_pixel(0, 0).0;
            assert!(pixel[channel] > 200, "frame colour drifted: {pixel:?}");
            for other in 0..3 {
                if other != channel {
                    assert!(pixel[other] < 60, "frame colour drifted: {pixel:?}");
                }
            }
            assert_eq!(pixel[3], 255);
        }
    }

    #[test]
    fn animated_gif_lossless_keeps_exact_pixels() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Finite(3),
            &[
                (100, [255, 0, 0, 255]),
                (200, [0, 255, 0, 255]),
                (300, [0, 0, 255, 255]),
            ],
        );
        let options = ConversionOptions {
            webp_lossless: true,
            ..Default::default()
        };
        let converted =
            convert_bytes_with_options("animated.gif", &gif, OutputFormat::Webp, options).unwrap();
        let bytes = &converted[0].bytes;
        let chunks = webp_chunks(bytes);
        let anmf = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ANMF")
            .map(|(_, payload)| payload)
            .expect("ANMF chunk");
        assert_eq!(
            &anmf[16..20],
            b"VP8L",
            "the lossless WebP animation is not VP8L"
        );
        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }

        // A lossless animated WebP round-trips through the same path.
        let round_tripped =
            convert_bytes_with_options("animated.webp", bytes, OutputFormat::Webp, options)
                .unwrap();
        let decoder =
            image::codecs::webp::WebPDecoder::new(Cursor::new(&round_tripped[0].bytes)).unwrap();
        let round_tripped_frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(round_tripped_frames.len(), 3);
        for (frame, expected) in round_tripped_frames.iter().zip(frames.iter()) {
            assert_eq!(frame.delay(), expected.delay());
            assert_eq!(frame.buffer().as_raw(), expected.buffer().as_raw());
        }
    }

    #[test]
    fn animated_gif_infinite_loop_becomes_webp_loop_zero() {
        let gif = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 255]), (100, [0, 0, 255, 255])],
        );
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Webp).unwrap();
        let chunks = webp_chunks(&converted[0].bytes);
        let anim = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ANIM")
            .map(|(_, payload)| payload)
            .expect("ANIM chunk");
        assert_eq!(u16::from_le_bytes(anim[4..6].try_into().unwrap()), 0);
    }

    #[test]
    fn animated_webp_keeps_transparency() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 0]), (100, [0, 0, 255, 255])],
        );
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Webp).unwrap();
        let bytes = &converted[0].bytes;
        let chunks = webp_chunks(bytes);
        let flags = chunks
            .iter()
            .find(|(kind, _)| *kind == b"VP8X")
            .map(|(_, payload)| payload[0])
            .expect("VP8X chunk");
        assert_eq!(flags & 0x10, 0x10, "the alpha flag is not set");
        let anmf = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ANMF")
            .map(|(_, payload)| payload)
            .expect("ANMF chunk");
        assert_eq!(
            &anmf[16..20],
            b"ALPH",
            "the transparent frame has no ALPH chunk"
        );
        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0[3], 0);
        let opaque = frames[1].buffer().get_pixel(0, 0).0;
        assert_eq!(opaque[3], 255);
        assert!(
            opaque[2] > 200 && opaque[0] < 60 && opaque[1] < 60,
            "{opaque:?}"
        );
    }

    #[test]
    fn animated_webp_keeps_its_animation() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Finite(2),
            &[
                (40, [255, 0, 0, 255]),
                (60, [0, 255, 0, 255]),
                (80, [0, 0, 255, 255]),
            ],
        );
        let first = convert_bytes("animated.gif", &gif, OutputFormat::Webp).unwrap();
        let second = convert_bytes("animated.webp", &first[0].bytes, OutputFormat::Webp).unwrap();
        assert_eq!(second[0].name, PathBuf::from("animated.webp"));
        let bytes = &second[0].bytes;
        let chunks = webp_chunks(bytes);
        let anim = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ANIM")
            .map(|(_, payload)| payload)
            .expect("ANIM chunk");
        assert_eq!(u16::from_le_bytes(anim[4..6].try_into().unwrap()), 2);
        let durations: Vec<u32> = chunks
            .iter()
            .filter(|(kind, _)| *kind == b"ANMF")
            .map(|(_, payload)| u32::from_le_bytes([payload[12], payload[13], payload[14], 0]))
            .collect();
        assert_eq!(durations, vec![40, 60, 80]);

        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, channel)) in frames.iter().zip([(40, 0usize), (60, 1), (80, 2)]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            let pixel = frame.buffer().get_pixel(0, 0).0;
            assert!(pixel[channel] > 200, "frame colour drifted: {pixel:?}");
            for other in 0..3 {
                if other != channel {
                    assert!(pixel[other] < 60, "frame colour drifted: {pixel:?}");
                }
            }
        }
    }

    #[test]
    fn animated_webp_keeps_its_metadata_blocks() {
        let gif = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 255]), (100, [0, 0, 255, 255])],
        );
        let first = convert_bytes("animated.gif", &gif, OutputFormat::Webp).unwrap();
        let exif = b"II*\0\x08\0\0\0\0\0\0\0\0\0".to_vec();
        let icc = b"\0\0\0\x0cADBE\x02\x10\0\0mntrRGB XYZ ".to_vec();
        let mut with_metadata = first[0].bytes.clone();
        for (kind, payload) in [(b"EXIF", &exif), (b"ICCP", &icc)] {
            with_metadata.extend_from_slice(kind);
            with_metadata.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            with_metadata.extend_from_slice(payload);
            if payload.len() & 1 == 1 {
                with_metadata.push(0);
            }
        }
        let riff_size = (with_metadata.len() - 8) as u32;
        with_metadata[4..8].copy_from_slice(&riff_size.to_le_bytes());
        with_metadata[20] |= 0x08 | 0x20;

        let second = convert_bytes("animated.webp", &with_metadata, OutputFormat::Webp).unwrap();
        let chunks = webp_chunks(&second[0].bytes);
        let flags = chunks
            .iter()
            .find(|(kind, _)| *kind == b"VP8X")
            .map(|(_, payload)| payload[0])
            .expect("VP8X chunk");
        assert_eq!(flags & 0x08, 0x08, "the EXIF flag is not set");
        assert_eq!(flags & 0x20, 0x20, "the ICC flag is not set");
        let carried_exif = chunks
            .iter()
            .find(|(kind, _)| *kind == b"EXIF")
            .map(|(_, payload)| *payload)
            .expect("EXIF chunk");
        assert_eq!(carried_exif, exif.as_slice());
        let carried_icc = chunks
            .iter()
            .find(|(kind, _)| *kind == b"ICCP")
            .map(|(_, payload)| *payload)
            .expect("ICCP chunk");
        assert_eq!(carried_icc, icc.as_slice());
    }

    #[test]
    fn animated_gif_converts_to_an_animated_gif() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Finite(3),
            &[
                (100, [255, 0, 0, 255]),
                (200, [0, 255, 0, 255]),
                (300, [0, 0, 255, 255]),
            ],
        );
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Gif).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animated.gif"));
        let bytes = &converted[0].bytes;
        assert!(bytes.starts_with(b"GIF89a"));
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 3),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (100, [255, 0, 0, 255]),
            (200, [0, 255, 0, 255]),
            (300, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }

        let infinite = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 255]), (100, [0, 0, 255, 255])],
        );
        let converted = convert_bytes("animated.gif", &infinite, OutputFormat::Gif).unwrap();
        let decoder =
            image::codecs::gif::GifDecoder::new(Cursor::new(&converted[0].bytes)).unwrap();
        assert!(matches!(
            decoder.loop_count(),
            image::metadata::LoopCount::Infinite
        ));
    }

    #[test]
    fn animated_webp_converts_to_an_animated_gif() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Finite(2),
            &[
                (40, [255, 0, 0, 255]),
                (60, [0, 255, 0, 255]),
                (80, [0, 0, 255, 255]),
            ],
        );
        let lossless_webp = convert_bytes_with_options(
            "animated.gif",
            &gif,
            OutputFormat::Webp,
            ConversionOptions {
                webp_lossless: true,
                ..Default::default()
            },
        )
        .unwrap();
        let converted =
            convert_bytes("animated.webp", &lossless_webp[0].bytes, OutputFormat::Gif).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animated.gif"));
        assert!(converted[0].bytes.starts_with(b"GIF89a"));
        let decoder =
            image::codecs::gif::GifDecoder::new(Cursor::new(&converted[0].bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 2),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (40, [255, 0, 0, 255]),
            (60, [0, 255, 0, 255]),
            (80, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }

        // The default lossy WebP is also a valid animated GIF source.
        let lossy_webp = convert_bytes("animated.gif", &gif, OutputFormat::Webp).unwrap();
        let converted =
            convert_bytes("animated.webp", &lossy_webp[0].bytes, OutputFormat::Gif).unwrap();
        let decoder =
            image::codecs::gif::GifDecoder::new(Cursor::new(&converted[0].bytes)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, channel)) in frames.iter().zip([(40, 0usize), (60, 1), (80, 2)]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            let pixel = frame.buffer().get_pixel(0, 0).0;
            assert!(pixel[channel] > 200, "frame colour drifted: {pixel:?}");
            for other in 0..3 {
                if other != channel {
                    assert!(pixel[other] < 60, "frame colour drifted: {pixel:?}");
                }
            }
        }
    }

    #[test]
    fn animated_gif_keeps_transparency() {
        use image::AnimationDecoder;

        let gif = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 0]), (100, [0, 0, 255, 255])],
        );
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Gif).unwrap();
        let decoder =
            image::codecs::gif::GifDecoder::new(Cursor::new(&converted[0].bytes)).unwrap();
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0[3], 0);
        assert_eq!(frames[1].buffer().get_pixel(0, 0).0, [0, 0, 255, 255]);
    }

    #[test]
    fn single_frame_gif_keeps_its_delay_without_a_loop_extension() {
        let gif = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 255])],
        );
        let converted = convert_bytes("still.gif", &gif, OutputFormat::Gif).unwrap();
        assert!(converted[0].bytes.starts_with(b"GIF89a"));
        assert!(
            !converted[0]
                .bytes
                .windows(11)
                .any(|window| window == b"NETSCAPE2.0"),
            "a single-frame GIF gained a loop extension"
        );
        let decoder =
            image::codecs::gif::GifDecoder::new(Cursor::new(&converted[0].bytes)).unwrap();
        let frames = image::AnimationDecoder::into_frames(decoder)
            .collect_frames()
            .unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].delay(), image::Delay::from_numer_denom_ms(100, 1));
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn single_frame_gif_converts_to_a_still_webp() {
        let gif = test_gif(
            image::codecs::gif::Repeat::Infinite,
            &[(100, [255, 0, 0, 255])],
        );
        let converted = convert_bytes("still.gif", &gif, OutputFormat::Webp).unwrap();
        let bytes = &converted[0].bytes;
        assert!(bytes.starts_with(b"RIFF"));
        assert_eq!(&bytes[8..12], b"WEBP".as_slice());
        assert!(
            !webp_chunks(bytes).iter().any(|(kind, _)| *kind == b"ANIM"),
            "a single-frame GIF became an animation"
        );
        let chunks = webp_chunks(bytes);
        assert_eq!(chunks[0].0, b"VP8 ", "the default still WebP is not lossy");
        let decoded = image::load_from_memory_with_format(bytes, image::ImageFormat::WebP).unwrap();
        let pixel = decoded.to_rgba8().get_pixel(0, 0).0;
        assert!(
            pixel[0] > 200 && pixel[1] < 60 && pixel[2] < 60,
            "{pixel:?}"
        );

        let lossless = convert_bytes_with_options(
            "still.gif",
            &gif,
            OutputFormat::Webp,
            ConversionOptions {
                webp_lossless: true,
                ..Default::default()
            },
        )
        .unwrap();
        let chunks = webp_chunks(&lossless[0].bytes);
        assert_eq!(chunks[0].0, b"VP8L", "the lossless still WebP is not VP8L");
        let decoded =
            image::load_from_memory_with_format(&lossless[0].bytes, image::ImageFormat::WebP)
                .unwrap();
        assert_eq!(decoded.to_rgba8().get_pixel(0, 0).0, [255, 0, 0, 255]);
    }

    #[test]
    fn webp_is_lossy_by_default_and_quality_controls_size() {
        let mut pixels = image::RgbImage::new(128, 128);
        let mut state = 0x1234_5678u32;
        for pixel in pixels.pixels_mut() {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = image::Rgb([(state >> 16) as u8, (state >> 8) as u8, state as u8]);
        }
        let mut input = Vec::new();
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(&mut Cursor::new(&mut input), image::ImageFormat::Png)
            .unwrap();
        let default = convert_bytes("sample.png", &input, OutputFormat::Webp).unwrap();
        let default_chunks = webp_chunks(&default[0].bytes);
        assert!(
            default_chunks.iter().any(|(kind, _)| *kind == b"VP8 "),
            "the default WebP output is not lossy VP8"
        );
        assert!(
            !default_chunks.iter().any(|(kind, _)| *kind == b"VP8L"),
            "the default WebP output is lossless"
        );
        let explicit_default = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Webp,
            ConversionOptions {
                webp_quality: Some(ConversionOptions::DEFAULT_WEBP_QUALITY),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(default[0].bytes, explicit_default[0].bytes);

        let lossless = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Webp,
            ConversionOptions {
                webp_lossless: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            webp_chunks(&lossless[0].bytes)
                .iter()
                .any(|(kind, _)| *kind == b"VP8L"),
            "the lossless toggle did not write VP8L"
        );
        assert!(
            default[0].bytes.len() < lossless[0].bytes.len(),
            "lossy output ({} B) is not smaller than lossless ({} B)",
            default[0].bytes.len(),
            lossless[0].bytes.len()
        );

        let low = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Webp,
            ConversionOptions {
                webp_quality: Some(10),
                ..Default::default()
            },
        )
        .unwrap();
        let high = convert_bytes_with_options(
            "sample.png",
            &input,
            OutputFormat::Webp,
            ConversionOptions {
                webp_quality: Some(95),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            low[0].bytes.len() < high[0].bytes.len(),
            "quality 10 ({} B) is not smaller than quality 95 ({} B)",
            low[0].bytes.len(),
            high[0].bytes.len()
        );
        let decoded =
            image::load_from_memory_with_format(&default[0].bytes, image::ImageFormat::WebP)
                .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (128, 128));
    }

    #[test]
    fn lossy_webp_keeps_the_alpha_channel() {
        let pixels = [
            image::Rgba([255, 0, 0, 0]),
            image::Rgba([200, 100, 50, 128]),
            image::Rgba([10, 200, 30, 255]),
        ];
        let mut rgba = image::RgbaImage::new(3, 1);
        for (x, pixel) in pixels.iter().enumerate() {
            rgba.put_pixel(x as u32, 0, *pixel);
        }
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let converted = convert_bytes("alpha.png", &png, OutputFormat::Webp).unwrap();
        let chunks = webp_chunks(&converted[0].bytes);
        let flags = chunks
            .iter()
            .find(|(kind, _)| *kind == b"VP8X")
            .map(|(_, payload)| payload[0])
            .expect("VP8X chunk");
        assert_eq!(flags & 0x10, 0x10, "the alpha flag is not set");
        assert!(
            chunks.iter().any(|(kind, _)| *kind == b"ALPH"),
            "the lossy WebP has no ALPH chunk"
        );
        let decoded =
            image::load_from_memory_with_format(&converted[0].bytes, image::ImageFormat::WebP)
                .unwrap()
                .to_rgba8();
        for (x, expected) in pixels.iter().enumerate() {
            assert_eq!(decoded.get_pixel(x as u32, 0).0[3], expected[3]);
        }
    }

    fn test_apng(frames: &[(u16, [u8; 4])], loop_count: u32) -> Vec<u8> {
        let mut output = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut output, 2, 2);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .set_animated(frames.len() as u32, loop_count)
                .unwrap();
            encoder.set_sep_def_img(false).unwrap();
            let mut writer = encoder.write_header().unwrap();
            for (delay_ms, color) in frames {
                writer.set_frame_delay(*delay_ms, 1000).unwrap();
                writer.set_dispose_op(png::DisposeOp::None).unwrap();
                writer.set_blend_op(png::BlendOp::Source).unwrap();
                let image = image::RgbaImage::from_pixel(2, 2, image::Rgba(*color));
                writer.write_image_data(image.as_raw()).unwrap();
            }
            writer.finish().unwrap();
        }
        output
    }

    #[test]
    fn animated_apng_round_trip_keeps_frames_delays_and_loop() {
        let apng = test_apng(
            &[
                (30, [255, 0, 0, 255]),
                (50, [0, 255, 0, 255]),
                (100, [0, 0, 255, 255]),
            ],
            3,
        );
        let converted = convert_bytes("animated.apng", &apng, OutputFormat::Apng).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animated.apng"));
        assert!(crate::shared::is_apng_input(&converted[0].bytes));

        let animation = apng::decode(&converted[0].bytes).unwrap().unwrap();
        assert_eq!(animation.loop_count, 3);
        assert_eq!(animation.frames.len(), 3);
        for (frame, (delay, color)) in animation.frames.iter().zip([
            (30, [255, 0, 0, 255]),
            (50, [0, 255, 0, 255]),
            (100, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.image.get_pixel(0, 0).0, color);
        }
    }

    #[test]
    fn animated_gif_converts_to_an_animated_apng() {
        let gif = test_gif(
            image::codecs::gif::Repeat::Finite(2),
            &[
                (40, [255, 0, 0, 255]),
                (60, [0, 255, 0, 255]),
                (80, [0, 0, 255, 255]),
            ],
        );
        let converted = convert_bytes("animated.gif", &gif, OutputFormat::Apng).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animated.apng"));
        let animation = apng::decode(&converted[0].bytes).unwrap().unwrap();
        assert_eq!(animation.loop_count, 2);
        assert_eq!(animation.frames.len(), 3);
        for (frame, (delay, color)) in animation.frames.iter().zip([
            (40, [255, 0, 0, 255]),
            (60, [0, 255, 0, 255]),
            (80, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay, image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.image.get_pixel(0, 0).0, color);
        }
    }

    #[test]
    fn animated_apng_converts_to_gif_and_webp() {
        use image::AnimationDecoder;

        let apng = test_apng(
            &[
                (30, [255, 0, 0, 255]),
                (50, [0, 255, 0, 255]),
                (100, [0, 0, 255, 255]),
            ],
            3,
        );

        let gif = convert_bytes("animated.apng", &apng, OutputFormat::Gif).unwrap();
        assert_eq!(gif[0].name, PathBuf::from("animated.gif"));
        let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(&gif[0].bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 3),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (30, [255, 0, 0, 255]),
            (50, [0, 255, 0, 255]),
            (100, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }

        let webp = convert_bytes_with_options(
            "animated.apng",
            &apng,
            OutputFormat::Webp,
            ConversionOptions {
                webp_lossless: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(webp[0].name, PathBuf::from("animated.webp"));
        let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(&webp[0].bytes)).unwrap();
        match decoder.loop_count() {
            image::metadata::LoopCount::Finite(count) => assert_eq!(count.get(), 3),
            image::metadata::LoopCount::Infinite => panic!("the finite loop count was lost"),
        }
        let frames = decoder.into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 3);
        for (frame, (delay, color)) in frames.iter().zip([
            (30, [255, 0, 0, 255]),
            (50, [0, 255, 0, 255]),
            (100, [0, 0, 255, 255]),
        ]) {
            assert_eq!(frame.delay(), image::Delay::from_numer_denom_ms(delay, 1));
            assert_eq!(frame.buffer().get_pixel(0, 0).0, color);
        }
    }

    #[test]
    fn still_png_to_apng_stays_still_and_apng_to_png_takes_the_first_frame() {
        let still = convert_bytes("still.png", &png_fixture(), OutputFormat::Apng).unwrap();
        assert_eq!(still[0].name, PathBuf::from("still.apng"));
        assert!(
            !crate::shared::is_apng_input(&still[0].bytes),
            "a still PNG gained an acTL chunk"
        );
        let decoded =
            image::load_from_memory_with_format(&still[0].bytes, image::ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (2, 2));

        let apng = test_apng(&[(30, [255, 0, 0, 255]), (30, [0, 0, 255, 255])], 0);
        let png = convert_bytes("animated.apng", &apng, OutputFormat::Png).unwrap();
        assert_eq!(png[0].name, PathBuf::from("animated.png"));
        assert!(!crate::shared::is_apng_input(&png[0].bytes));
        let decoded =
            image::load_from_memory_with_format(&png[0].bytes, image::ImageFormat::Png).unwrap();
        assert_eq!(decoded.to_rgba8().get_pixel(0, 0).0, [255, 0, 0, 255]);
    }
}

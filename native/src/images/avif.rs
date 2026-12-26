// SPDX-License-Identifier: GPL-2.0-or-later

//! AVIF decoding.
//!
//! `gamut-avif` owns the ISO BMFF container: it validates the primary item,
//! resolves `grid`/`iden`/`iovl` derivations, merges the alpha auxiliary item,
//! applies the `clap`/`irot`/`imir` transformative properties and converts the
//! planar samples to RGBA. The AV1 codestream itself is decoded by `rav1d`, the
//! pure-Rust port of `dav1d`, through the `Av1StillDecoder` hook.

use crate::error::ConvertError;
use crate::image_metadata::ImageMetadata;
use crate::images::anim::Animation;
use crate::images::{MAX_IMAGE_ALLOC, MAX_IMAGE_DIMENSION};
use crate::options::ConversionOptions;
use gamut_avif::{
    Av1Config, Av1StillDecoder, AvifContainer, AvifEncoder, ChromaFormat, DecodeLimits,
    DecodedFrame, Speed,
};
use gamut_core::{
    Dimensions, EncodeImage, Error as GamutError, ImageRef, Result as GamutResult, Rgba16, Rgba8,
};
use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dSettings};
use rav1d::include::dav1d::headers::{
    DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422,
    DAV1D_PIXEL_LAYOUT_I444,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_get_picture,
    dav1d_open, dav1d_picture_unref, dav1d_send_data,
};
use rav1d::Dav1dResult;
use std::mem::MaybeUninit;
use std::num::NonZeroUsize;
use std::ptr::NonNull;

/// Decodes an AVIF file to RGBA.
///
/// 8-bit content becomes `Rgba8`; 10- and 12-bit content becomes `Rgba16` with
/// the samples normalized to the full 16-bit range, so the deeper output
/// formats keep their precision instead of being narrowed here.
pub(crate) fn decode(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let container = AvifContainer::parse(input).map_err(avif_error)?;
    let still = container.image();
    if !still.is_av1_still() {
        return Err(ConvertError::Avif(
            "the file is not an AV1 still image; HEIC/HEIF input is not supported".to_owned(),
        ));
    }
    let mut decoder = Rav1dDecoder::new()?;
    if coded_bit_depth(still).unwrap_or(8) > 8 {
        // RGBA16 is eight bytes per pixel, RGBA8 four, so the pixel cap that
        // keeps the decoded buffer inside `MAX_IMAGE_ALLOC` differs per path.
        let limits = DecodeLimits::new(MAX_IMAGE_DIMENSION, MAX_IMAGE_ALLOC / 8);
        let decoded = still
            .decode_primary_rgba16_with_limits(&mut decoder, limits)
            .map_err(avif_error)?;
        let (width, height) = (decoded.width(), decoded.height());
        let buffer = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_raw(
            width,
            height,
            decoded.into_samples(),
        )
        .ok_or_else(mismatched_buffer)?;
        return Ok(image::DynamicImage::ImageRgba16(buffer));
    }
    let limits = DecodeLimits::new(MAX_IMAGE_DIMENSION, MAX_IMAGE_ALLOC / 4);
    let decoded = still
        .decode_primary_rgba8_with_limits(&mut decoder, limits)
        .map_err(avif_error)?;
    let (width, height) = (decoded.width(), decoded.height());
    let buffer = image::RgbaImage::from_raw(width, height, decoded.into_samples())
        .ok_or_else(mismatched_buffer)?;
    Ok(image::DynamicImage::ImageRgba8(buffer))
}

/// Decodes an AVIF image sequence (`avis`) into its frames, delays and loop
/// count. Returns `None` for a still AVIF, which the still path handles.
pub(crate) fn decode_animation(input: &[u8]) -> Result<Option<Animation>, ConvertError> {
    super::avif_anim::decode(input)
}

/// Encodes an animation as an AVIF image sequence. Every frame is coded as an
/// AV1 intra frame and muxed into an `avis` track in pure Rust.
pub(crate) fn encode_animation(
    animation: &Animation,
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    super::avif_anim::encode(animation, metadata, options)
}

/// Encodes a still image as a lossless AVIF in pure Rust.
///
/// 8-bit inputs are coded as RGBA8 (opaque alpha is dropped by the encoder);
/// 16-bit inputs keep their depth as RGBA16. EXIF and an ICC profile are
/// carried into the container when the source has them.
pub(crate) fn encode_still(
    image: &image::DynamicImage,
    metadata: &ImageMetadata,
    options: ConversionOptions,
) -> Result<Vec<u8>, ConvertError> {
    encode_still_with_alpha(image, metadata, options, false)
}

/// Encodes a still AVIF, optionally keeping an all-opaque alpha auxiliary so
/// every frame of an image sequence has an alpha sample.
pub(crate) fn encode_still_with_alpha(
    image: &image::DynamicImage,
    metadata: &ImageMetadata,
    _options: ConversionOptions,
    keep_opaque_alpha: bool,
) -> Result<Vec<u8>, ConvertError> {
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Err(ConvertError::Avif("the image has no pixels".to_owned()));
    }
    let dimensions = Dimensions { width, height };
    let threads = std::thread::available_parallelism()
        .map_or(1, |threads| threads.get())
        .min(16);
    let mut encoder = AvifEncoder::lossless()
        .with_speed(Speed::Fast)
        .with_threads(NonZeroUsize::new(threads))
        .with_keep_opaque_alpha(keep_opaque_alpha);
    if let Some(icc) = metadata.icc.as_deref() {
        encoder = encoder.with_icc_profile(icc);
    }
    if let Some(exif) = metadata.exif.as_deref() {
        encoder = encoder.with_exif(exif);
    }
    let encoded = match image.color() {
        image::ColorType::L8
        | image::ColorType::La8
        | image::ColorType::Rgb8
        | image::ColorType::Rgba8 => {
            let rgba = image.to_rgba8();
            let input =
                ImageRef::<Rgba8>::new(rgba.as_raw(), dimensions).map_err(avif_encode_error)?;
            encoder.encode_to_vec(input).map_err(avif_encode_error)?
        }
        _ => {
            let rgba = image.to_rgba16();
            let input =
                ImageRef::<Rgba16>::new(rgba.as_raw(), dimensions).map_err(avif_encode_error)?;
            encoder.encode_to_vec(input).map_err(avif_encode_error)?
        }
    };
    Ok(encoded)
}

fn avif_encode_error(error: GamutError) -> ConvertError {
    ConvertError::AvifEncode(error.to_string())
}

/// The EXIF orientation tags carried by an AVIF file's `Exif` metadata item.
///
/// HEIF/AVIF wraps the TIFF stream in an `ExifDataBlock` whose first four bytes
/// are the offset of the TIFF header, so the header is either right after the
/// offset, at the offset, or at the offset counted from the block start; the
/// writers disagree, so every position that carries a TIFF signature is tried.
pub(crate) fn exif_orientations(input: &[u8]) -> Vec<u16> {
    exif_tiff(input)
        .map(|tiff| crate::images::tiff_orientations(&tiff))
        .unwrap_or_default()
}

/// The EXIF TIFF stream from the `Exif` metadata item, prefix stripped.
///
/// The item payload starts with the `ExifDataBlock` offset, then the TIFF
/// stream; the same offset variants that [`exif_orientations`] tries are tried
/// here, because carrying the bytes is what lets a conversion keep the tags.
pub(crate) fn exif_stream(input: &[u8]) -> Option<Vec<u8>> {
    exif_tiff(input)
}

fn exif_tiff(input: &[u8]) -> Option<Vec<u8>> {
    let container = AvifContainer::parse(input).ok()?;
    let payload = &container.image().exif()?.as_isobmff_item().payload;
    let offset = payload
        .get(0..4)
        .map(|bytes| u32::from_be_bytes(bytes.try_into().expect("four bytes")) as usize)?;
    [4 + offset, offset, 4].into_iter().find_map(|start| {
        let tiff = payload.get(start..)?;
        let magic = tiff.starts_with(b"II*\0") || tiff.starts_with(b"MM\0*");
        magic.then(|| tiff.to_vec())
    })
}

/// Whether `gamut-avif` rotates the decoded pixels from an `irot`/`imir`
/// property, which leaves the EXIF orientation tag describing a rotation that
/// has already happened.
pub(crate) fn container_orients_pixels(input: &[u8]) -> bool {
    let Ok(container) = AvifContainer::parse(input) else {
        return false;
    };
    let item = container.image().primary_item();
    item.rotation().is_some() || item.mirror().is_some()
}

/// The coded bit depth of the primary image, from its `av1C` record.
///
/// A `grid` primary item carries no `av1C` of its own, so the tiles it derives
/// from are consulted instead.
fn coded_bit_depth(still: &gamut_avif::AvifImage) -> Option<u8> {
    let primary = still.primary_item();
    if let Some(Ok(config)) = primary.av1_config() {
        return Some(config.bit_depth());
    }
    still
        .derivation_sources(primary.id())
        .into_iter()
        .find_map(|source| match source.av1_config() {
            Some(Ok(config)) => Some(config.bit_depth()),
            _ => None,
        })
}

fn avif_error(error: GamutError) -> ConvertError {
    ConvertError::Avif(error.to_string())
}

fn mismatched_buffer() -> ConvertError {
    ConvertError::Avif("the decoded image does not match its dimensions".to_owned())
}

fn decode_error(message: &'static str) -> GamutError {
    GamutError::invalid_input("convert2it", message)
}

/// `rav1d` reports success as 0 and failure as a negated `errno`.
fn check(status: Dav1dResult) -> GamutResult<()> {
    if status.0 == 0 {
        Ok(())
    } else {
        Err(decode_error("the AV1 codestream could not be decoded"))
    }
}

/// One `rav1d` decoding context, reused for the primary item and its alpha
/// auxiliary, or for the samples of an image sequence.
pub(crate) struct Rav1dDecoder {
    context: Option<Dav1dContext>,
}

impl Rav1dDecoder {
    fn with_delay(max_frame_delay: i32) -> Result<Self, ConvertError> {
        let threads = std::thread::available_parallelism()
            .map_or(4, |threads| threads.get())
            .min(16);
        // SAFETY: `settings` is only read after `dav1d_default_settings` has
        // written it, and the context it produces is released in `Drop`.
        unsafe {
            let mut settings = MaybeUninit::<Dav1dSettings>::uninit();
            dav1d_default_settings(NonNull::from(&mut settings).cast());
            let settings = settings.assume_init_mut();
            settings.n_threads = threads as _;
            // One frame context makes each shown frame available as soon as its
            // temporal unit is decoded, with no reordering delay.
            settings.max_frame_delay = max_frame_delay;
            // Film grain is part of the decoded pixels, and the AVIF encoders
            // apply it too, so it must not be left to the caller.
            settings.apply_grain = 1;
            let mut context = None;
            let status = dav1d_open(
                Some(NonNull::from(&mut context)),
                Some(NonNull::from(settings)),
            );
            if status.0 != 0 {
                return Err(ConvertError::Avif(
                    "the AV1 decoder could not be started".to_owned(),
                ));
            }
            Ok(Self { context })
        }
    }

    pub(crate) fn new() -> Result<Self, ConvertError> {
        Self::with_delay(1)
    }

    pub(crate) fn new_sequence() -> Result<Self, ConvertError> {
        Self::with_delay(1)
    }

    /// Decodes one temporal unit of an AV1 image sequence and returns every
    /// picture it produces, paired with the timestamp of the sample that
    /// produced it.
    pub(crate) fn decode_temporal_unit(
        &mut self,
        stream: &[u8],
        timestamp: i64,
        duration: i64,
    ) -> Result<Vec<(DecodedFrame, i64)>, ConvertError> {
        let Some(context) = self.context else {
            return Err(ConvertError::Avif("the AV1 decoder is closed".to_owned()));
        };
        // SAFETY: `context` comes from `dav1d_open`, `data` and every picture
        // are released before they go out of scope, and `stream` outlives the
        // copy `dav1d_data_create` makes of it.
        unsafe {
            let mut data = Dav1dData::default();
            let buffer = dav1d_data_create(Some(NonNull::from(&mut data)), stream.len());
            let Some(buffer) = NonNull::new(buffer) else {
                dav1d_data_unref(Some(NonNull::from(&mut data)));
                return Err(ConvertError::Avif(
                    "the AV1 stream could not be buffered".to_owned(),
                ));
            };
            std::ptr::copy_nonoverlapping(stream.as_ptr(), buffer.as_ptr(), stream.len());
            data.m.timestamp = timestamp;
            data.m.duration = duration;
            let mut pictures = Vec::new();
            loop {
                let sent = dav1d_send_data(Some(context), Some(NonNull::from(&mut data)));
                if sent.0 == 0 {
                    break;
                }
                let before = pictures.len();
                self.drain_into(&mut pictures)?;
                if pictures.len() == before {
                    dav1d_data_unref(Some(NonNull::from(&mut data)));
                    return Err(ConvertError::Avif(
                        "the AV1 sequence sample could not be buffered".to_owned(),
                    ));
                }
            }
            dav1d_data_unref(Some(NonNull::from(&mut data)));
            self.drain_into(&mut pictures)?;
            Ok(pictures)
        }
    }

    /// Drains any pictures the decoder still holds after the last sample.
    pub(crate) fn flush(&mut self) -> Result<Vec<(DecodedFrame, i64)>, ConvertError> {
        let Some(context) = self.context else {
            return Err(ConvertError::Avif("the AV1 decoder is closed".to_owned()));
        };
        // SAFETY: `context` comes from `dav1d_open`; an empty `Dav1dData` asks
        // the decoder to drain, and every picture is released in `drain_into`.
        unsafe {
            let mut data = Dav1dData::default();
            let sent = dav1d_send_data(Some(context), Some(NonNull::from(&mut data)));
            dav1d_data_unref(Some(NonNull::from(&mut data)));
            let mut pictures = Vec::new();
            self.drain_into(&mut pictures)?;
            if sent.0 != 0 && pictures.is_empty() {
                return Err(ConvertError::Avif(
                    "the AV1 sequence could not be flushed".to_owned(),
                ));
            }
            Ok(pictures)
        }
    }

    /// # Safety
    ///
    /// `self.context` must be a live decoder context and no picture may be
    /// outstanding from it.
    unsafe fn drain_into(
        &mut self,
        out: &mut Vec<(DecodedFrame, i64)>,
    ) -> Result<(), ConvertError> {
        let Some(context) = self.context else {
            return Err(ConvertError::Avif("the AV1 decoder is closed".to_owned()));
        };
        loop {
            let mut picture = Dav1dPicture::default();
            if dav1d_get_picture(Some(context), Some(NonNull::from(&mut picture))).0 != 0 {
                dav1d_picture_unref(Some(NonNull::from(&mut picture)));
                break;
            }
            let timestamp = picture.m.timestamp;
            let frame = frame_from_picture(&picture);
            dav1d_picture_unref(Some(NonNull::from(&mut picture)));
            out.push((
                frame.map_err(|error| ConvertError::Avif(error.to_string()))?,
                timestamp,
            ));
        }
        Ok(())
    }
}

impl Av1StillDecoder for Rav1dDecoder {
    fn decode_still(&mut self, config: &Av1Config, payload: &[u8]) -> GamutResult<DecodedFrame> {
        let Some(context) = self.context else {
            return Err(decode_error("the AV1 decoder is closed"));
        };
        // One `av01` item is one temporal unit: a temporal delimiter, the
        // `av1C` configuration OBUs and then the item's own OBUs, every OBU
        // carrying its size so the decoder can read them as a single stream.
        let mut stream = Vec::new();
        config.full_stream(payload, &mut stream)?;
        // SAFETY: `context` comes from `dav1d_open`, `data` and `picture` are
        // released before they go out of scope, and `stream` outlives the copy
        // `dav1d_data_create` makes of it.
        unsafe {
            let mut data = Dav1dData::default();
            let buffer = dav1d_data_create(Some(NonNull::from(&mut data)), stream.len());
            let Some(buffer) = NonNull::new(buffer) else {
                dav1d_data_unref(Some(NonNull::from(&mut data)));
                return Err(decode_error("the AV1 stream could not be buffered"));
            };
            std::ptr::copy_nonoverlapping(stream.as_ptr(), buffer.as_ptr(), stream.len());
            let sent = dav1d_send_data(Some(context), Some(NonNull::from(&mut data)));
            dav1d_data_unref(Some(NonNull::from(&mut data)));
            check(sent)?;

            // A progressively decodable item produces one picture per layer and
            // only the last one is the complete image, so keep the newest.
            let mut newest = None;
            loop {
                let mut picture = Dav1dPicture::default();
                if dav1d_get_picture(Some(context), Some(NonNull::from(&mut picture))).0 != 0 {
                    dav1d_picture_unref(Some(NonNull::from(&mut picture)));
                    break;
                }
                if let Some(mut previous) = newest.replace(picture) {
                    dav1d_picture_unref(Some(NonNull::from(&mut previous)));
                }
            }
            let Some(picture) = newest else {
                return Err(decode_error("the AV1 item produced no image"));
            };
            let frame = frame_from_picture(&picture);
            dav1d_picture_unref(Some(NonNull::from(&picture)));
            frame
        }
    }
}

impl Drop for Rav1dDecoder {
    fn drop(&mut self) {
        // SAFETY: the context is released exactly once, here, and every picture
        // taken from it was released by `decode_still`.
        unsafe { dav1d_close(Some(NonNull::from(&mut self.context))) };
    }
}

/// Copies a decoded picture's planes into the planar frame `gamut-avif` expects.
///
/// # Safety
///
/// `picture` must be a decoded picture that has not been unreferenced yet, and
/// its planes must still be alive for the duration of the copy.
unsafe fn frame_from_picture(picture: &Dav1dPicture) -> GamutResult<DecodedFrame> {
    let width = u32::try_from(picture.p.w).map_err(|_| decode_error("negative image width"))?;
    let height = u32::try_from(picture.p.h).map_err(|_| decode_error("negative image height"))?;
    let bit_depth = u8::try_from(picture.p.bpc).map_err(|_| decode_error("bad bit depth"))?;
    let chroma = match picture.p.layout {
        DAV1D_PIXEL_LAYOUT_I400 => ChromaFormat::Monochrome,
        DAV1D_PIXEL_LAYOUT_I420 => ChromaFormat::Yuv420,
        DAV1D_PIXEL_LAYOUT_I422 => ChromaFormat::Yuv422,
        DAV1D_PIXEL_LAYOUT_I444 => ChromaFormat::Yuv444,
        _ => return Err(decode_error("unknown pixel layout")),
    };
    let sample_bytes = if bit_depth <= 8 { 1 } else { 2 };
    let (chroma_width, chroma_height) = chroma.chroma_dimensions(width, height);
    let plane_count = if chroma == ChromaFormat::Monochrome {
        1
    } else {
        3
    };
    let mut planes = Vec::with_capacity(plane_count);
    for plane in 0..plane_count {
        let (plane_width, plane_height) = if plane == 0 {
            (width, height)
        } else {
            (chroma_width, chroma_height)
        };
        let data = picture.data[plane].ok_or_else(|| decode_error("a plane is missing"))?;
        let stride_bytes = picture.stride[usize::from(plane != 0)];
        if stride_bytes <= 0 || !(stride_bytes as usize).is_multiple_of(sample_bytes) {
            return Err(decode_error("a plane has an unusable stride"));
        }
        let stride = stride_bytes as usize / sample_bytes;
        let row_length = plane_width as usize * sample_bytes;
        if stride < plane_width as usize {
            return Err(decode_error("a plane is narrower than its stride"));
        }
        let mut samples = Vec::with_capacity(plane_width as usize * plane_height as usize);
        // SAFETY: the decoder allocates `stride * height` bytes for the plane,
        // and both loops stay inside `plane_width` columns of `plane_height`
        // rows.
        let base = data.as_ptr().cast::<u8>();
        for row in 0..plane_height as usize {
            let start = base.add(row * stride * sample_bytes);
            if sample_bytes == 1 {
                let row = std::slice::from_raw_parts(start, row_length);
                samples.extend(row.iter().map(|&sample| u16::from(sample)));
            } else {
                let row = std::slice::from_raw_parts(start.cast::<u16>(), plane_width as usize);
                samples.extend(row.iter().map(|&sample| u16::from_le(sample)));
            }
        }
        planes.push(samples);
    }
    let (y, cb, cr) = match planes.len() {
        1 => (planes.remove(0), Vec::new(), Vec::new()),
        _ => {
            let mut planes = planes.into_iter();
            (
                planes.next().expect("luma plane"),
                planes.next().expect("chroma plane"),
                planes.next().expect("chroma plane"),
            )
        }
    };
    DecodedFrame::new(width, height, bit_depth, chroma, y, cb, cr)
}

#[cfg(test)]
mod tests {
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use crate::test_support::fixture_path;

    fn decode_to_png(name: &str) -> image::RgbaImage {
        let input = std::fs::read(fixture_path(name)).unwrap();
        let converted = convert_bytes(name, &input, OutputFormat::Png).unwrap();
        image::load_from_memory(&converted[0].bytes)
            .unwrap()
            .to_rgba8()
    }

    /// The quadrants of `sample-avif-quad*.avif`, a 64×64 image made of four
    /// 32×32 solid blocks. FFmpeg's `color` source writes them as 253/0/0,
    /// 0/254/0, 0/0/254 and 255/255/255, so those are the expected colours.
    const QUADRANTS: [[u8; 3]; 4] = [[253, 0, 0], [0, 254, 0], [0, 0, 254], [255, 255, 255]];

    fn assert_quadrants(decoded: &image::RgbaImage, tolerance: i32) {
        assert_eq!((decoded.width(), decoded.height()), (64, 64));
        for (index, expected) in QUADRANTS.iter().enumerate() {
            let (x, y) = match index {
                0 => (16, 16),
                1 => (48, 16),
                2 => (16, 48),
                _ => (48, 48),
            };
            let pixel = decoded.get_pixel(x, y).0;
            for channel in 0..3 {
                let difference = i32::from(pixel[channel]) - i32::from(expected[channel]);
                assert!(
                    difference.abs() <= tolerance,
                    "quadrant {index} channel {channel} is {pixel:?}, expected {expected:?}"
                );
            }
            assert_eq!(pixel[3], 255, "quadrant {index} is not opaque");
        }
    }

    #[test]
    fn decodes_a_known_8_bit_image_within_tolerance() {
        assert_quadrants(&decode_to_png("sample-avif-quad.avif"), 3);
    }

    #[test]
    fn decodes_a_known_10_bit_image_within_tolerance() {
        // The 10-bit source keeps its depth, so the decoded PNG is 16-bit;
        // narrowing it here only makes the expected colours comparable.
        assert_quadrants(&decode_to_png("sample-avif-quad-10bit.avif"), 3);
    }

    #[test]
    fn decodes_the_alpha_auxiliary_and_the_rotation() {
        // `irot` turns the 256×256 source a quarter turn, so the decoded image
        // is 256×512, and the alpha auxiliary item carries the translucency.
        let decoded = decode_to_png("sample-avif-alpha-irot.avif");
        assert_eq!((decoded.width(), decoded.height()), (256, 512));
        let partial = decoded
            .pixels()
            .filter(|pixel| pixel.0[3] > 0 && pixel.0[3] < 255)
            .count();
        assert!(partial > 0, "the alpha channel was not merged");
    }

    #[test]
    fn assembles_a_grid_image() {
        // A 2×2 grid of 40×40 tiles with a non-grid alpha item.
        let decoded = decode_to_png("sample-avif-grid.avif");
        assert_eq!((decoded.width(), decoded.height()), (80, 80));
    }

    #[test]
    fn decodes_the_still_of_an_image_sequence() {
        // An `avis` file: the primary still is decoded and the track is ignored.
        let decoded = decode_to_png("sample-avif-sequence.avif");
        assert_eq!((decoded.width(), decoded.height()), (150, 150));
    }

    #[test]
    fn recognises_the_avif_brands() {
        fn ftyp(major: &[u8; 4], compatible: &[u8]) -> Vec<u8> {
            let size = 16 + compatible.len() as u32;
            let mut bytes = size.to_be_bytes().to_vec();
            bytes.extend_from_slice(b"ftyp");
            bytes.extend_from_slice(major);
            bytes.extend_from_slice(&0_u32.to_be_bytes());
            bytes.extend_from_slice(compatible);
            bytes
        }

        // HEIC is an ISO BMFF image too, but its brand is not AVIF's.
        assert!(!crate::shared::is_avif_input(&ftyp(b"heic", b"heicmif1")));
        assert!(crate::shared::is_avif_input(&ftyp(b"avif", b"avifmif1")));
        assert!(crate::shared::is_avif_input(&ftyp(b"avis", b"avismif1")));
        // A generic `mif1` file declares AVIF among the compatible brands.
        assert!(crate::shared::is_avif_input(&ftyp(
            b"mif1",
            b"mif1miafavif"
        )));
        assert!(!crate::shared::is_avif_input(&ftyp(b"isom", b"isomiso2")));
        assert!(!crate::shared::is_avif_input(b"not an ISO BMFF file"));
    }

    /// A minimal AVIF whose `Exif` item carries an orientation tag, built with
    /// the container writer `gamut-avif` itself uses so that no fixture with an
    /// orientation tag has to be committed.
    fn avif_with_orientation(orientation: u16) -> Vec<u8> {
        use gamut_isobmff::{write, IsoBmffImage, Item, ItemReference, Property, PropertyKind};

        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II*\0");
        tiff.extend_from_slice(&8_u32.to_le_bytes());
        tiff.extend_from_slice(&1_u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112_u16.to_le_bytes());
        tiff.extend_from_slice(&3_u16.to_le_bytes());
        tiff.extend_from_slice(&1_u32.to_le_bytes());
        tiff.extend_from_slice(&orientation.to_le_bytes());
        tiff.extend_from_slice(&[0, 0]);
        tiff.extend_from_slice(&0_u32.to_le_bytes());
        let mut exif = 0_u32.to_be_bytes().to_vec();
        exif.extend_from_slice(&tiff);

        let image = IsoBmffImage::new(
            *b"avif",
            vec![*b"avif", *b"mif1", *b"miaf"],
            1,
            vec![
                Item {
                    id: 1,
                    item_type: *b"av01",
                    name: String::new(),
                    content_type: None,
                    content_encoding: None,
                    hidden: false,
                    references: Vec::new(),
                    properties: vec![Property {
                        essential: true,
                        kind: PropertyKind::ImageSpatialExtents {
                            width: 2,
                            height: 1,
                        },
                    }],
                    payload: vec![0x12, 0x00],
                },
                Item {
                    id: 2,
                    item_type: *b"Exif",
                    name: String::new(),
                    content_type: None,
                    content_encoding: None,
                    hidden: false,
                    references: vec![ItemReference {
                        reference_type: *b"cdsc",
                        to_item_ids: vec![1],
                    }],
                    properties: Vec::new(),
                    payload: exif,
                },
            ],
        );
        write(&image).unwrap()
    }

    #[test]
    fn reads_the_exif_orientation_from_the_exif_item() {
        assert_eq!(
            crate::images::exif_orientation(&avif_with_orientation(6)),
            Some(6)
        );
        assert_eq!(
            crate::images::exif_orientation(&avif_with_orientation(1)),
            Some(1)
        );
    }

    #[test]
    fn hands_the_exif_item_to_the_metadata_extractor() {
        let input = avif_with_orientation(6);
        let metadata = crate::image_metadata::extract(&input);
        let exif = metadata.exif.expect("the Exif item is carried");
        assert_eq!(crate::images::exif_orientation(&exif), Some(6));
        assert!(
            !crate::image_metadata::container_orients_pixels(&input),
            "this fixture rotates through EXIF, not through irot/imir"
        );
        assert_eq!(metadata.icc, None, "the decoder colour-manages to sRGB");
    }

    #[test]
    fn ignores_an_avif_without_an_exif_item() {
        let input = std::fs::read(fixture_path("sample-avif-quad.avif")).unwrap();
        assert_eq!(crate::images::exif_orientation(&input), None);
    }

    #[test]
    fn still_png_converts_to_avif_and_back_losslessly() {
        let input = crate::test_support::png_fixture();
        let avif = convert_bytes("sample.png", &input, OutputFormat::Avif).unwrap();
        assert_eq!(avif[0].name, std::path::PathBuf::from("sample.avif"));
        assert!(crate::shared::is_avif_input(&avif[0].bytes));
        let png = convert_bytes("sample.avif", &avif[0].bytes, OutputFormat::Png).unwrap();
        let original = image::load_from_memory(&input).unwrap().to_rgba8();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), original.dimensions());
        assert_eq!(decoded.as_raw(), original.as_raw());
    }

    #[test]
    fn still_avif_keeps_alpha_through_a_lossless_round_trip() {
        let mut rgba = image::RgbaImage::new(4, 4);
        for (x, y, pixel) in rgba.enumerate_pixels_mut() {
            *pixel = image::Rgba([
                (x * 60) as u8,
                (y * 60) as u8,
                128,
                if (x + y) % 2 == 0 { 255 } else { 64 },
            ]);
        }
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba.clone())
            .write_to(&mut cursor, image::ImageFormat::Png)
            .unwrap();
        let avif = convert_bytes("alpha.png", cursor.get_ref(), OutputFormat::Avif).unwrap();
        let decoded = convert_bytes("alpha.avif", &avif[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&decoded[0].bytes)
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded.as_raw(), rgba.as_raw());
    }

    #[test]
    fn still_avif_to_avif_keeps_the_decoded_pixels() {
        let input = std::fs::read(fixture_path("sample-avif-quad.avif")).unwrap();
        let original = decode_to_png("sample-avif-quad.avif");
        let avif = convert_bytes("sample-avif-quad.avif", &input, OutputFormat::Avif).unwrap();
        let png =
            convert_bytes("sample-avif-quad.avif", &avif[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&png[0].bytes).unwrap().to_rgba8();
        assert_eq!(decoded.as_raw(), original.as_raw());
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! User-selected encoding options.

use crate::audio::{AudioBitDepth, AudioChannels, Mp3Bitrate};
use crate::document::{PdfImageFit, PdfOrientation, PdfPageSize};
use crate::trace::TracePreset;
use crate::video::AudioContainerCodec;
use serde::{Deserialize, Serialize};

/// User-selected encoding options. `None` keeps the encoder's default.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ConversionOptions {
    pub jpeg_quality: Option<u8>,
    pub png_compression: Option<u8>,
    /// Quality for lossy WebP output (1-100). `None` uses the default.
    #[serde(default)]
    pub webp_quality: Option<u8>,
    /// Encode WebP losslessly instead of the default lossy VP8.
    #[serde(default)]
    pub webp_lossless: bool,
    pub archive_compression: Option<u8>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<AudioChannels>,
    /// Zero-based index of the audio track to decode. `None` uses the first.
    pub audio_track: Option<usize>,
    pub audio_bit_depth: AudioBitDepth,
    /// Bitrate for MP3 output. Other audio formats ignore this.
    pub mp3_bitrate: Mp3Bitrate,
    /// Background used when an image with transparency is saved to a format
    /// without an alpha channel.
    pub image_background: [u8; 3],
    /// Apply the EXIF orientation tag when decoding photos.
    pub image_apply_exif_orientation: bool,
    pub pdf_page_size: PdfPageSize,
    pub pdf_orientation: PdfOrientation,
    pub pdf_image_fit: PdfImageFit,
    pub pdf_font_size: u32,
    pub pdf_margin: u32,
    /// Add a visible table-of-contents page to EPUB output. Defaulted so
    /// settings saved before this option existed still load.
    #[serde(default)]
    pub epub_toc: bool,
    /// Frame timestamp for video thumbnails. `0` starts at the beginning.
    pub video_frame_time_ms: u32,
    /// Optional width for video thumbnails. `0` keeps the source width.
    pub video_thumbnail_width: u32,
    /// How an audio-only source's stream enters a video container. Only the
    /// routes whose container does not play the source codec everywhere are
    /// affected; every other route copies. Defaulted so settings saved before
    /// this option existed still load.
    #[serde(default)]
    pub audio_container_codec: AudioContainerCodec,
    /// Preset for raster-to-SVG tracing. The default is the measured fixed
    /// configuration the tracer shipped with.
    #[serde(default)]
    pub trace_preset: TracePreset,
    /// Approximate number of colours for raster-to-SVG tracing (2-256).
    /// `None` keeps the tracer's own colour clustering.
    #[serde(default)]
    pub trace_colors: Option<u16>,
}

impl Default for ConversionOptions {
    fn default() -> Self {
        Self {
            jpeg_quality: None,
            png_compression: None,
            webp_quality: None,
            webp_lossless: false,
            archive_compression: None,
            audio_sample_rate: None,
            audio_channels: None,
            audio_track: None,
            audio_bit_depth: AudioBitDepth::Bit16,
            mp3_bitrate: Self::DEFAULT_MP3_BITRATE,
            image_background: Self::DEFAULT_IMAGE_BACKGROUND,
            image_apply_exif_orientation: true,
            pdf_page_size: Self::DEFAULT_PDF_PAGE_SIZE,
            pdf_orientation: Self::DEFAULT_PDF_ORIENTATION,
            pdf_image_fit: Self::DEFAULT_PDF_IMAGE_FIT,
            pdf_font_size: Self::DEFAULT_PDF_FONT_SIZE,
            pdf_margin: Self::DEFAULT_PDF_MARGIN,
            epub_toc: false,
            video_frame_time_ms: 0,
            video_thumbnail_width: 0,
            audio_container_codec: AudioContainerCodec::Auto,
            trace_preset: TracePreset::Default,
            trace_colors: None,
        }
    }
}

impl ConversionOptions {
    pub const DEFAULT_JPEG_QUALITY: u8 = 75;
    pub const DEFAULT_WEBP_QUALITY: u8 = 75;
    pub const DEFAULT_COMPRESSION_LEVEL: u8 = 6;
    pub const DEFAULT_AUDIO_SAMPLE_RATE: u32 = 44_100;
    pub const DEFAULT_MP3_BITRATE: Mp3Bitrate = Mp3Bitrate::Kbps192;
    pub const MIN_AUDIO_SAMPLE_RATE: u32 = 1_000;
    /// Opaque white, so transparent areas remain visible on common backgrounds.
    pub const DEFAULT_IMAGE_BACKGROUND: [u8; 3] = [255, 255, 255];
    /// FLAC's encoder accepts at most 96 kHz, so the shared audio control stays within that range.
    pub const MAX_AUDIO_SAMPLE_RATE: u32 = 96_000;
    pub const DEFAULT_PDF_PAGE_SIZE: PdfPageSize = PdfPageSize::A4;
    pub const DEFAULT_PDF_ORIENTATION: PdfOrientation = PdfOrientation::Portrait;
    pub const DEFAULT_PDF_IMAGE_FIT: PdfImageFit = PdfImageFit::Contain;
    pub const DEFAULT_PDF_FONT_SIZE: u32 = 11;
    pub const MIN_PDF_FONT_SIZE: u32 = 1;
    pub const MAX_PDF_FONT_SIZE: u32 = 200;
    pub const DEFAULT_PDF_MARGIN: u32 = 72;
    pub const MIN_PDF_MARGIN: u32 = 0;
    pub const MAX_PDF_MARGIN: u32 = 144;
    pub const MAX_VIDEO_FRAME_TIME_MS: u32 = 86_400_000;
    pub const MAX_VIDEO_THUMBNAIL_WIDTH: u32 = 4_096;
    pub const MIN_TRACE_COLORS: u16 = 2;
    pub const MAX_TRACE_COLORS: u16 = 256;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A settings blob written before the audio-container option existed must
    /// still load, with the option at its default.
    #[test]
    fn settings_saved_before_the_audio_container_option_still_load() {
        let saved = serde_json::to_value(ConversionOptions::default()).unwrap();
        let mut saved = saved.as_object().unwrap().clone();
        assert!(saved.remove("audio_container_codec").is_some());
        let loaded: ConversionOptions =
            serde_json::from_value(serde_json::Value::Object(saved)).unwrap();
        assert_eq!(loaded, ConversionOptions::default());
        assert_eq!(loaded.audio_container_codec, AudioContainerCodec::Auto);
    }

    #[test]
    fn settings_saved_before_the_epub_toc_option_still_load() {
        let saved = serde_json::to_value(ConversionOptions::default()).unwrap();
        let mut saved = saved.as_object().unwrap().clone();
        assert!(saved.remove("epub_toc").is_some());
        let loaded: ConversionOptions =
            serde_json::from_value(serde_json::Value::Object(saved)).unwrap();
        assert_eq!(loaded, ConversionOptions::default());
        assert!(!loaded.epub_toc);
    }

    #[test]
    fn settings_saved_before_the_trace_options_still_load() {
        let saved = serde_json::to_value(ConversionOptions::default()).unwrap();
        let mut saved = saved.as_object().unwrap().clone();
        assert!(saved.remove("trace_preset").is_some());
        assert!(saved.remove("trace_colors").is_some());
        let loaded: ConversionOptions =
            serde_json::from_value(serde_json::Value::Object(saved)).unwrap();
        assert_eq!(loaded, ConversionOptions::default());
        assert_eq!(loaded.trace_preset, TracePreset::Default);
        assert_eq!(loaded.trace_colors, None);
    }

    #[test]
    fn settings_saved_before_the_webp_options_still_load() {
        let saved = serde_json::to_value(ConversionOptions::default()).unwrap();
        let mut saved = saved.as_object().unwrap().clone();
        assert!(saved.remove("webp_quality").is_some());
        assert!(saved.remove("webp_lossless").is_some());
        let loaded: ConversionOptions =
            serde_json::from_value(serde_json::Value::Object(saved)).unwrap();
        assert_eq!(loaded, ConversionOptions::default());
        assert_eq!(loaded.webp_quality, None);
        assert!(!loaded.webp_lossless);
    }
}

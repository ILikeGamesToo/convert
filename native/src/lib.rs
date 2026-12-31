// SPDX-License-Identifier: GPL-2.0-or-later

mod archive;
mod archive_formats;
mod archive_readers;
mod audio;
mod audio_tags;
mod bbcode_write;
mod brarchive;
mod container;
mod convert;
mod data;
mod dds;
mod disks;
mod document;
mod docx_write;
mod ebook;
mod ebook_pdf;
mod eps;
mod error;
mod extra_images;
mod ffmpeg;
mod ffmpeg_formats;
mod filesystem_images;
mod fonts;
mod format;
mod html_pdf;
pub mod icons;
mod image_metadata;
mod image_text;
mod image_text_font;
mod images;
pub mod input_extensions;
pub mod input_format;
mod latex;
mod latex_write;
mod lpimg;
mod markup;
mod markup_pdf;
mod mobi;
mod mobi_write;
mod models;
mod niche;
mod nsis;
mod office;
mod office_pdf;
mod office_write;
mod options;
mod pclm;
mod pdf;
mod piskel;
mod psd;
mod pwg;
mod rpgmvp;
mod rtf;
mod rtf_write;
mod shared;
mod source;
mod sqlite;
mod streaming;
mod style;
#[cfg(test)]
mod test_support;
mod text;
mod trace;
mod video;
mod wim;
mod xlsx_write;
mod xspf;

pub use archive::extract_archive;
pub use audio::{
    audio_output_name, audio_tracks, audio_tracks_from_path, convert_audio_to_wav_writer,
    wav_output_name, AudioBitDepth, AudioChannels, AudioTrackInfo, Mp3Bitrate,
};
pub use convert::{
    convert_batch, convert_batch_with_options, convert_batch_with_video_config, convert_bytes,
    convert_bytes_with_options, convert_bytes_with_video_config, convert_bytes_with_video_control,
    planned_output_count, ConvertedFile,
};
pub use document::{PdfImageFit, PdfOrientation, PdfPageSize};
pub use error::ConvertError;
pub use ffmpeg_formats::{FfmpegFormat, FfmpegKind};
pub use format::{native_format_registry, FormatHandler, OutputFormat};
pub use input_extensions::supported_input_extensions;
pub use options::ConversionOptions;
pub use streaming::{convert_audio_file_to_writer, convert_audio_file_to_writer_with_cancel};
pub use trace::{TracePreset, MAX_TRACE_DIMENSION, MAX_TRACE_PIXELS};
pub use video::{
    audio_container_path, audio_container_setting_applies, native_video_routes,
    video_container_source, AudioContainerCodec, AudioContainerPath, VideoContainerSource,
    VideoControl, VideoProgress, VideoRoute, VideoRouteInfo, VideoToolConfig,
};

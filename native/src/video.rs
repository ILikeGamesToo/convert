// SPDX-License-Identifier: GPL-2.0-or-later

//! Video conversion: stream-copy remuxing where the container can take the
//! source codecs, ffmpeg re-encoding where it cannot, thumbnails and route
//! validation.

use crate::container::{
    ebml_element_end, is_mp4_extension, mp4_child_boxes, mp4_find, read_ebml_element,
    read_ebml_uint, skip_ebml_element,
};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::ffmpeg::{
    ffmpeg_command, find_on_path, resolve_ffmpeg, run_ffmpeg, run_ffmpeg_tracked, TempVideoPath,
};
use crate::ffmpeg_formats::{FfmpegFormat, FfmpegKind};
use crate::format::OutputFormat;
use crate::images::encode_image;
use crate::options::ConversionOptions;
use crate::shared::{file_extension, is_image_input_extension, output_name};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

/// One progress update from the ffmpeg encode path. `total` stays `None`
/// because the encode is told not to report a duration: reading it would mean
/// running ffmpeg at `info` verbosity, which buries the error line in a failed
/// encode under stream and format banner lines.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoProgress {
    pub out_time: Duration,
    pub total: Option<Duration>,
}

impl VideoProgress {
    pub fn fraction(self) -> Option<f32> {
        let total = self.total?.as_secs_f64();
        if total <= 0.0 {
            return None;
        }
        Some((self.out_time.as_secs_f64() / total).clamp(0.0, 1.0) as f32)
    }
}

/// Cancellation and progress hooks for the ffmpeg encode path. A conversion
/// that passes one gets `on_progress` called with each `out_time_us` ffmpeg
/// reports, and the child process is killed as soon as `cancel` is set.
/// Stream-copy remuxes and thumbnails are single fast invocations and ignore
/// the hooks.
pub struct VideoControl<'a> {
    pub cancel: &'a AtomicBool,
    pub on_progress: &'a mut dyn FnMut(VideoProgress),
}

/// Location of the external ffmpeg binary. An explicit path wins, then the
/// `CONVERT2IT_FFMPEG` / `FFMPEG` environment variables, then PATH.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VideoToolConfig {
    pub ffmpeg: Option<PathBuf>,
}

impl VideoToolConfig {
    pub fn with_ffmpeg(path: impl Into<PathBuf>) -> Self {
        Self {
            ffmpeg: Some(path.into()),
        }
    }

    /// Resolves the ffmpeg executable using the override chain above.
    pub fn resolve(&self) -> Option<PathBuf> {
        if let Some(path) = &self.ffmpeg {
            return Some(path.clone());
        }
        for variable in ["CONVERT2IT_FFMPEG", "FFMPEG"] {
            if let Some(path) = std::env::var_os(variable) {
                if !path.is_empty() {
                    return Some(PathBuf::from(path));
                }
            }
        }
        find_on_path("ffmpeg")
    }
}

/// The automatic route selected for a video conversion.
///
/// This is deliberately not a user-facing mode: the conversion picks a route
/// from the source codecs alone. `Remux` copies the streams, `Transcode` asks
/// ffmpeg to encode them into the target container's codecs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoRoute {
    Remux,
    Transcode,
}

impl VideoRoute {
    pub fn label(self) -> &'static str {
        match self {
            Self::Remux => "remux",
            Self::Transcode => "transcode",
        }
    }
}

/// One advertised video route. The same [`VideoRoute`] enum is used by the
/// registry and the CLI listing so they cannot disagree.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VideoRouteInfo {
    pub source_extension: &'static str,
    pub target: OutputFormat,
    pub route: VideoRoute,
    /// Codecs the target container takes without re-encoding. Empty when the
    /// route always encodes.
    pub video_codecs: &'static [&'static str],
    pub audio_codecs: &'static [&'static str],
    /// The route taken when the source codecs are outside the lists above.
    /// `None` when there is nothing better to fall back to.
    pub fallback: Option<VideoRoute>,
}

/// A source that is not a video container but still fills one, and how it gets
/// there. The image kind already reads an animated GIF and the audio kind
/// already reads MP3 and M4A, so these pairs are a route between media that
/// already exist rather than a decoder, a second kind or a second data path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoContainerSource {
    /// An animated image. MP4 holds no frame of an image, so its frames are
    /// encoded into the container's video codec.
    Image,
    /// An audio-only stream. MP4 holds MP3 and AAC as they are, so the stream
    /// can be copied; whether it is, or is encoded to AAC, is the
    /// [`AudioContainerCodec`] setting.
    Audio,
}

/// The non-video sources a video container target accepts. Only MP4 is offered
/// for now: it carries MP3 and AAC unchanged, and H.264 is a reasonable codec
/// for a GIF's frames. A WebM target would have to re-encode audio to Opus or
/// Vorbis first, which is a different slice.
pub fn video_container_source(
    target: OutputFormat,
    extension: &str,
) -> Option<VideoContainerSource> {
    if (matches!(
        target,
        OutputFormat::Mp4
            | OutputFormat::Webm
            | OutputFormat::Mov
            | OutputFormat::Avi
            | OutputFormat::Mkv
    ) || matches!(target, OutputFormat::Ffmpeg(format) if format.spec().kind == FfmpegKind::Video))
        && is_video_image_source(extension)
    {
        return Some(VideoContainerSource::Image);
    }
    match (target, extension) {
        (OutputFormat::Mp4 | OutputFormat::Mkv, "mp3" | "m4a") => Some(VideoContainerSource::Audio),
        _ => None,
    }
}

/// Raster inputs ffmpeg can read as a one-frame or animated video source.
fn is_video_image_source(extension: &str) -> bool {
    is_image_input_extension(extension)
        && matches!(
            extension,
            "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "gif87"
                | "bmp"
                | "tif"
                | "tiff"
                | "tga"
                | "apng"
                | "svg"
                | "svgz"
        )
}

/// How an audio-only source's stream enters a video container.
///
/// An MP4 plays AAC everywhere; it also holds MP3 audio, which some players
/// reject. This chooses between keeping the original stream and encoding it to
/// something every player takes, and it is a per-conversion setting rather than
/// a global preference because only a few routes have the choice at all.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum AudioContainerCodec {
    /// Keep the stream when the container plays its codec everywhere, and
    /// encode to AAC when it does not. The plays-everywhere default.
    #[default]
    Auto,
    /// Copy the stream bit for bit, whatever the container makes of it.
    Copy,
    /// Encode to AAC, even where a copy would be legal.
    Aac,
}

impl AudioContainerCodec {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Copy, Self::Aac];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Copy => "Copy the original",
            Self::Aac => "AAC",
        }
    }

    /// The name the CLI takes for this value.
    pub fn token(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Copy => "copy",
            Self::Aac => "aac",
        }
    }
}

/// The path an audio-only source actually took into the container, so a front
/// end can say which one it was instead of leaving the user to guess.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioContainerPath {
    /// The audio stream was copied as it is.
    Copy,
    /// The audio stream was encoded to AAC.
    EncodeAac,
}

impl AudioContainerPath {
    /// How the path reads in a status line.
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "audio copied",
            Self::EncodeAac => "audio re-encoded to AAC",
        }
    }
}

/// The audio codec a source extension carries, as the container target sees
/// it. The extension is the contract the user chose, so a settings panel and
/// the conversion reach the same answer without reading the file.
fn source_audio_codec(extension: &str) -> Option<&'static str> {
    match extension {
        "mp3" => Some("mp3"),
        "m4a" => Some("aac"),
        _ => None,
    }
}

/// Whether the container plays `codec` everywhere it plays the container at
/// all. MP4 plays AAC; MP3 audio in an MP4 is legal but not universal, which is
/// the pair the setting exists for.
fn container_plays_audio_everywhere(target: OutputFormat, codec: &str) -> bool {
    match target {
        OutputFormat::Mp4 => codec == "aac",
        _ => true,
    }
}

/// The audio path a conversion takes, or `None` when the source is not audio
/// going into a video container.
///
/// A codec the container plays everywhere is always copied: re-encoding it
/// would lose quality and buy nothing, so the setting is inert there and the
/// front ends do not offer it. Every other codec follows the setting, with
/// `Auto` choosing the encode.
pub fn audio_container_path(
    target: OutputFormat,
    extension: &str,
    codec: AudioContainerCodec,
) -> Option<AudioContainerPath> {
    if video_container_source(target, extension) != Some(VideoContainerSource::Audio) {
        return None;
    }
    let source_codec = source_audio_codec(extension)?;
    if container_plays_audio_everywhere(target, source_codec) {
        return Some(AudioContainerPath::Copy);
    }
    Some(match codec {
        AudioContainerCodec::Copy => AudioContainerPath::Copy,
        AudioContainerCodec::Auto | AudioContainerCodec::Aac => AudioContainerPath::EncodeAac,
    })
}

/// Whether the audio setting changes anything for this source, so the GUI and
/// the CLI offer it only where it applies.
pub fn audio_container_setting_applies(target: OutputFormat, extension: &str) -> bool {
    audio_container_path(target, extension, AudioContainerCodec::Copy)
        != audio_container_path(target, extension, AudioContainerCodec::Aac)
}

/// Bitrate for an audio-only source encoded into a container. This is a whole
/// audio file rather than a video's soundtrack, so it uses the app's own
/// default audio bitrate instead of the 128 kbps the video encoder gives a
/// soundtrack.
pub(crate) const AUDIO_CONTAINER_AAC_BITRATE: &str = "192k";

pub(crate) const REMUX_VIDEO_TO_MP4: &[&str] = &["h264", "hevc", "vp9", "av1"];

pub(crate) const REMUX_AUDIO_TO_MP4: &[&str] = &["aac", "opus", "mp3", "ac3", "eac3"];

pub(crate) const REMUX_VIDEO_TO_WEBM: &[&str] = &["vp8", "vp9", "av1"];

pub(crate) const REMUX_AUDIO_TO_WEBM: &[&str] = &["opus", "vorbis"];

/// QuickTime MOV takes H.264/HEVC video and AAC/MP3/AC-3/E-AC-3/Vorbis audio
/// through ffmpeg's mov muxer. VP9, AV1, Opus and FLAC are rejected by that
/// muxer ("only supported in MP4"), so those streams are re-encoded instead.
pub(crate) const REMUX_VIDEO_TO_MOV: &[&str] = &["h264", "hevc"];

pub(crate) const REMUX_AUDIO_TO_MOV: &[&str] = &["aac", "mp3", "ac3", "eac3", "vorbis"];

/// Matroska takes the codecs MP4 and WebM take together, plus FLAC and Vorbis.
pub(crate) const REMUX_VIDEO_TO_MKV: &[&str] = &["h264", "hevc", "vp8", "vp9", "av1"];

pub(crate) const REMUX_AUDIO_TO_MKV: &[&str] =
    &["aac", "mp3", "opus", "vorbis", "flac", "ac3", "eac3"];

/// Containers whose codecs are read in-process, so a compatible pair can be
/// stream-copied without starting ffmpeg.
const PARSED_VIDEO_CONTAINERS: &[&str] = &["mp4", "m4v", "mov", "mkv", "webm"];

/// Containers ffmpeg alone reads. Every conversion from one of these encodes,
/// because the native parser cannot prove that a stream copy would be legal.
const ENCODED_VIDEO_CONTAINERS: &[&str] = &[
    "avi",
    "wmv",
    "mpeg",
    "mpg",
    "h264",
    "dv",
    "mjpg",
    "mj2",
    "vc1",
    "vvc",
    "avs2",
    "avs3",
    "cavsvideo",
    "dirac",
    "dnxhd",
    "evc",
    "h261",
    "h263",
    "nut",
    "nsv",
    "rm",
    "roq",
    "rpl",
    "swf",
    "yuv4mpegpipe",
    "gxf",
    "mpegvideo",
    "mpegtsraw",
];

/// Raw AV1 bitstreams: Annex B (`.av1`), IVF (`.ivf`) and low-overhead OBU
/// (`.obu`). ffmpeg alone reads them, so every conversion encodes.
const RAW_AV1_INPUTS: &[&str] = &["av1", "ivf", "obu"];

fn remux_codecs(
    target: OutputFormat,
) -> Option<(&'static [&'static str], &'static [&'static str])> {
    match target {
        OutputFormat::Mp4 => Some((REMUX_VIDEO_TO_MP4, REMUX_AUDIO_TO_MP4)),
        OutputFormat::Webm => Some((REMUX_VIDEO_TO_WEBM, REMUX_AUDIO_TO_WEBM)),
        OutputFormat::Mov => Some((REMUX_VIDEO_TO_MOV, REMUX_AUDIO_TO_MOV)),
        OutputFormat::Mkv => Some((REMUX_VIDEO_TO_MKV, REMUX_AUDIO_TO_MKV)),
        _ => None,
    }
}

/// Routes advertised by the native registry. A parsed container whose codecs
/// the target can hold is stream-copied and re-encoded otherwise; every other
/// video container and every GIF output is encoded outright. The non-video
/// sources follow the same rule: an animated image is encoded, and an
/// audio-only stream is copied because the container takes its codec as it is.
pub fn native_video_routes() -> Vec<VideoRouteInfo> {
    let mut routes = Vec::new();
    let video_targets: Vec<OutputFormat> = OutputFormat::ALL
        .into_iter()
        .filter(|target| target.is_video_target())
        .collect();
    for source_extension in PARSED_VIDEO_CONTAINERS
        .iter()
        .chain(ENCODED_VIDEO_CONTAINERS)
        .chain(RAW_AV1_INPUTS)
    {
        let parsed = PARSED_VIDEO_CONTAINERS.contains(source_extension);
        for &target in &video_targets {
            let remux = parsed && remux_codecs(target).is_some();
            let (video_codecs, audio_codecs) = match remux_codecs(target) {
                Some((video, audio)) if remux => (video, audio),
                _ => (&[][..], &[][..]),
            };
            routes.push(VideoRouteInfo {
                source_extension,
                target,
                route: if remux {
                    VideoRoute::Remux
                } else {
                    VideoRoute::Transcode
                },
                video_codecs,
                audio_codecs,
                fallback: remux.then_some(VideoRoute::Transcode),
            });
        }
        for target in [OutputFormat::Gif, OutputFormat::Apng] {
            routes.push(VideoRouteInfo {
                source_extension,
                target,
                route: VideoRoute::Transcode,
                video_codecs: &[],
                audio_codecs: &[],
                fallback: None,
            });
        }
    }
    // The MP3 row is the default route under `AudioContainerCodec::Auto`: an
    // MP4 holds MP3, but not everywhere plays it, so the default re-encodes.
    // `Copy` is the same pair without the encode, which no route list can show
    // as two rows; the CLI footer says so.
    for source_extension in ["png", "jpg", "jpeg", "webp", "apng"] {
        for target in [
            OutputFormat::Mp4,
            OutputFormat::Webm,
            OutputFormat::Mov,
            OutputFormat::Avi,
            OutputFormat::Mkv,
        ] {
            routes.push(VideoRouteInfo {
                source_extension,
                target,
                route: VideoRoute::Transcode,
                video_codecs: &[],
                audio_codecs: &[],
                fallback: None,
            });
        }
    }
    for (source_extension, route, audio_codecs) in [
        ("gif", VideoRoute::Transcode, &[][..]),
        ("mp3", VideoRoute::Transcode, &[][..]),
        ("m4a", VideoRoute::Remux, REMUX_AUDIO_TO_MP4),
    ] {
        routes.push(VideoRouteInfo {
            source_extension,
            target: OutputFormat::Mp4,
            route,
            video_codecs: &[],
            audio_codecs,
            fallback: None,
        });
    }
    for (source_extension, route, audio_codecs) in [
        ("gif", VideoRoute::Transcode, &[][..]),
        ("mp3", VideoRoute::Remux, REMUX_AUDIO_TO_MKV),
        ("m4a", VideoRoute::Remux, REMUX_AUDIO_TO_MKV),
    ] {
        routes.push(VideoRouteInfo {
            source_extension,
            target: OutputFormat::Mkv,
            route,
            video_codecs: &[],
            audio_codecs,
            fallback: None,
        });
    }
    routes
}

/// The route a conversion takes, from the bytes and the target alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum VideoPlan {
    /// The target container takes every source codec, so copy the streams.
    Remux,
    /// Encode an audio-only source into the container's AAC.
    EncodeAudio,
    /// Encode into the target container's codecs.
    Encode,
}

pub(crate) fn convert_video(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
    codec: AudioContainerCodec,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    match plan_video(input, &file_extension(input_name), target, codec) {
        VideoPlan::Remux => remux_video(input_name, input, target, video),
        VideoPlan::EncodeAudio => encode_audio_container(input_name, input, target, video, control),
        VideoPlan::Encode => encode_video(input_name, input, target, video, control),
    }
}

/// Chooses the route. An audio-only source follows the audio-container setting:
/// copied when its codec is one the container plays everywhere, and encoded to
/// AAC when the setting says so or the source codec is not universal. A GIF is
/// always encoded, and so is a container the native parser cannot read; a
/// parsed container is copied only when every stream's codec is on the target's
/// copy list.
fn plan_video(
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    codec: AudioContainerCodec,
) -> VideoPlan {
    if let Some(path) = audio_container_path(target, extension, codec) {
        return match path {
            AudioContainerPath::Copy => VideoPlan::Remux,
            AudioContainerPath::EncodeAac => VideoPlan::EncodeAudio,
        };
    }
    let Some((video_allowed, audio_allowed)) = remux_codecs(target) else {
        return VideoPlan::Encode;
    };
    let Some(codecs) = source_codecs(input, extension) else {
        return VideoPlan::Encode;
    };
    let copyable = !codecs.unknown_video
        && !codecs.unknown_audio
        && codecs
            .video
            .iter()
            .all(|codec| video_allowed.contains(&codec.as_str()))
        && codecs
            .audio
            .iter()
            .all(|codec| audio_allowed.contains(&codec.as_str()));
    if copyable {
        VideoPlan::Remux
    } else {
        VideoPlan::Encode
    }
}

fn source_codecs(input: &[u8], extension: &str) -> Option<VideoCodecs> {
    if is_mp4_extension(extension) {
        mp4_video_codecs(input)
    } else if matches!(extension, "mkv" | "webm") {
        matroska_video_codecs(input)
    } else {
        None
    }
}

pub(crate) fn remux_video(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    video: &VideoToolConfig,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    let ffmpeg = resolve_ffmpeg(video)?;
    let input_path = TempVideoPath::new(if extension.is_empty() {
        "bin"
    } else {
        &extension
    });
    std::fs::write(input_path.path(), input)?;
    let output_path = TempVideoPath::new(target.extension());

    let mut command = ffmpeg_command(&ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(input_path.path());
    match video_container_source(target, &extension) {
        // An audio source is the audio track, plus its cover picture if one is
        // stored with it. The picture is marked as an attached picture so it
        // stays album art instead of becoming a one-frame video track that a
        // player would try to draw.
        Some(VideoContainerSource::Audio) => {
            command.args([
                "-map",
                "0:a",
                "-map",
                "0:v:0?",
                "-disposition:v:0",
                "attached_pic",
                "-c",
                "copy",
            ]);
        }
        _ => {
            command.args(["-map", "0:v?", "-map", "0:a?", "-c", "copy"]);
        }
    }
    match target {
        OutputFormat::Mp4 => {
            command.args(["-movflags", "+faststart", "-f", "mp4"]);
        }
        OutputFormat::Mov => {
            command.args(["-movflags", "+faststart", "-f", "mov"]);
        }
        OutputFormat::Webm => {
            command.args(["-f", "webm"]);
        }
        OutputFormat::Mkv => {
            command.args(["-f", "matroska"]);
        }
        _ => unreachable!("only a video container reaches remux_video"),
    }
    command.arg(output_path.path());
    run_ffmpeg(&mut command, &ffmpeg)?;

    let bytes = std::fs::read(output_path.path()).map_err(|_| ConvertError::FfmpegEmptyOutput)?;
    validate_video_output(&bytes, target)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

/// Encodes an audio-only source into the container's AAC. A cover picture, if
/// the file has one, is still copied and still marked as an attached picture,
/// so the album art survives the encode. The encode reports progress and
/// honours cancellation like every other encode.
fn encode_audio_container(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let ffmpeg = resolve_ffmpeg(video)?;
    let extension = file_extension(input_name);
    let input_path = TempVideoPath::new(if extension.is_empty() {
        "bin"
    } else {
        &extension
    });
    std::fs::write(input_path.path(), input)?;
    let output_path = TempVideoPath::new(target.extension());

    let mut command = ffmpeg_command(&ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .arg("-i")
        .arg(input_path.path())
        .args([
            "-map",
            "0:a",
            "-map",
            "0:v:0?",
            "-disposition:v:0",
            "attached_pic",
            "-c:v",
            "copy",
            "-c:a",
            "aac",
            "-b:a",
            AUDIO_CONTAINER_AAC_BITRATE,
        ]);
    match target {
        OutputFormat::Mp4 => {
            command.args(["-movflags", "+faststart", "-f", "mp4"]);
        }
        OutputFormat::Mkv => {
            command.args(["-f", "matroska"]);
        }
        _ => unreachable!("only MP4 and MKV accept an audio-only source"),
    }
    command.arg(output_path.path());
    run_encode(&mut command, &ffmpeg, control)?;

    let bytes = std::fs::read(output_path.path()).map_err(|_| ConvertError::FfmpegEmptyOutput)?;
    validate_video_output(&bytes, target)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

/// Encodes an audio target through ffmpeg. This serves the targets that have
/// no in-process encoder (M4A and raw ADTS AAC) and every input extension that
/// only ffmpeg demuxes or decodes (AMR, AAX, CAF, FLV, MPEG-TS and the rest of
/// [`crate::input_extensions::FFMPEG_AUDIO_INPUT_EXTENSIONS`]). The first
/// audio track is selected, video streams are dropped, and the shared
/// sample-rate, channel, bit-depth and bitrate options are passed through.
pub(crate) fn convert_audio_target(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let ffmpeg = resolve_ffmpeg(video)?;
    let extension = file_extension(input_name);
    let input_path = TempVideoPath::new(if extension.is_empty() {
        "bin"
    } else {
        &extension
    });
    std::fs::write(input_path.path(), input)?;
    let output_path = TempVideoPath::new(target.extension());

    let mut command = ffmpeg_command(&ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(&extension))
        .arg("-i")
        .arg(input_path.path())
        .args([
            "-map",
            &format!("0:a:{}", options.audio_track.unwrap_or(0)),
            "-vn",
        ]);

    let mut codec_args: Vec<String> = Vec::new();
    let mut sample_rate = options.audio_sample_rate;
    match target {
        OutputFormat::Wav => {
            let codec = match options.audio_bit_depth {
                crate::audio::AudioBitDepth::Bit16 => "pcm_s16le",
                crate::audio::AudioBitDepth::Bit24 => "pcm_s24le",
                crate::audio::AudioBitDepth::Float32 => "pcm_f32le",
            };
            codec_args.extend(["-c:a".into(), codec.into(), "-f".into(), "wav".into()]);
        }
        OutputFormat::Flac => {
            let format = match options.audio_bit_depth {
                crate::audio::AudioBitDepth::Bit16 => "s16",
                crate::audio::AudioBitDepth::Bit24 | crate::audio::AudioBitDepth::Float32 => "s32",
            };
            codec_args.extend([
                "-c:a".into(),
                "flac".into(),
                "-sample_fmt".into(),
                format.into(),
                "-f".into(),
                "flac".into(),
            ]);
        }
        OutputFormat::Aiff => {
            let codec = match options.audio_bit_depth {
                crate::audio::AudioBitDepth::Bit16 => "pcm_s16be",
                crate::audio::AudioBitDepth::Bit24 => "pcm_s24be",
                crate::audio::AudioBitDepth::Float32 => "pcm_f32be",
            };
            codec_args.extend(["-c:a".into(), codec.into(), "-f".into(), "aiff".into()]);
        }
        OutputFormat::Au => {
            let codec = match options.audio_bit_depth {
                crate::audio::AudioBitDepth::Bit16 => "pcm_s16be",
                crate::audio::AudioBitDepth::Bit24 => "pcm_s24be",
                crate::audio::AudioBitDepth::Float32 => "pcm_f32be",
            };
            codec_args.extend(["-c:a".into(), codec.into(), "-f".into(), "au".into()]);
        }
        OutputFormat::Opus | OutputFormat::Ogg => {
            sample_rate = Some(crate::audio::opus_sample_rate(
                options.audio_sample_rate.unwrap_or(48_000),
            ));
            codec_args.extend([
                "-c:a".into(),
                "libopus".into(),
                "-b:a".into(),
                "128k".into(),
                "-f".into(),
                "ogg".into(),
            ]);
        }
        OutputFormat::Mp3 => {
            sample_rate = options.audio_sample_rate.map(crate::audio::mp3_sample_rate);
            codec_args.extend([
                "-c:a".into(),
                "libmp3lame".into(),
                "-b:a".into(),
                format!("{}k", options.mp3_bitrate.kbps()),
                "-f".into(),
                "mp3".into(),
            ]);
        }
        OutputFormat::M4a => {
            codec_args.extend([
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                AUDIO_CONTAINER_AAC_BITRATE.into(),
                "-movflags".into(),
                "+faststart".into(),
                "-f".into(),
                "ipod".into(),
            ]);
        }
        OutputFormat::Aac => {
            codec_args.extend([
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                AUDIO_CONTAINER_AAC_BITRATE.into(),
                "-f".into(),
                "adts".into(),
            ]);
        }
        OutputFormat::Ac3 => {
            codec_args.extend([
                "-c:a".into(),
                "ac3".into(),
                "-b:a".into(),
                AUDIO_CONTAINER_AAC_BITRATE.into(),
                "-f".into(),
                "ac3".into(),
            ]);
        }
        OutputFormat::Ffmpeg(format) => {
            let spec = format.spec();
            if spec.strict {
                codec_args.extend(["-strict".into(), "-2".into()]);
            }
            codec_args.extend(
                spec.audio_args
                    .iter()
                    .map(|argument| (*argument).to_owned()),
            );
            codec_args.extend(["-f".into(), spec.muxer.into()]);
        }
        _ => unreachable!("only audio targets reach convert_audio_target"),
    }
    if let Some(rate) = sample_rate {
        command.args(["-ar", &rate.to_string()]);
    }
    if let Some(channels) = options.audio_channels {
        command.args(["-ac", &channels.count().to_string()]);
    }
    command.args(&codec_args);
    command.arg(output_path.path());
    run_encode(&mut command, &ffmpeg, control)?;

    let bytes = std::fs::read(output_path.path()).map_err(|_| ConvertError::FfmpegEmptyOutput)?;
    validate_video_output(&bytes, target)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

/// Encodes an image target through ffmpeg. The only FFmpeg image target is
/// FITS, which the native image encoder does not write; ffmpeg reads the input
/// as a one-frame video stream and writes the first frame.
pub(crate) fn convert_ffmpeg_image(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let ffmpeg = resolve_ffmpeg(video)?;
    let extension = file_extension(input_name);
    let input_path = TempVideoPath::new(if extension.is_empty() {
        "bin"
    } else {
        &extension
    });
    std::fs::write(input_path.path(), input)?;
    let output_path = TempVideoPath::new(target.extension());
    let format = target
        .ffmpeg_format()
        .ok_or_else(|| ConvertError::Unsupported {
            input_extension: extension.clone(),
            target: target.label(),
        })?;
    let spec = format.spec();
    let mut command = ffmpeg_command(&ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(&extension))
        .arg("-i")
        .arg(input_path.path())
        .args(["-map", "0:v:0", "-frames:v", "1"]);
    if spec.strict {
        command.args(["-strict", "-2"]);
    }
    command.args(spec.video_args);
    command.args(["-f", spec.muxer]).arg(output_path.path());
    run_encode(&mut command, &ffmpeg, control)?;
    let bytes = std::fs::read(output_path.path()).map_err(|_| ConvertError::FfmpegEmptyOutput)?;
    validate_video_output(&bytes, target)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

/// Default frame rate for an animated GIF. Twelve frames a second is what a
/// video-derived GIF usually ships at: motion still reads, and dropping five
/// frames in six from a 30 fps source is the single largest size saving after
/// the palette.
const GIF_FPS: u32 = 12;

/// Animated GIFs wider than this are downscaled. A GIF is 8-bit palette data
/// with no inter-frame compression worth the name, so a 1080p source is
/// several megabytes a second; 480 px keeps a shareable file and is the width
/// the web app's own video-to-GIF conversion settles on.
const GIF_MAX_WIDTH: u32 = 480;

/// The shared first half of both GIF passes. `min()` keeps a small source from
/// being upscaled, and the comma inside it is escaped for the filter parser.
fn gif_filter() -> String {
    format!("fps={GIF_FPS},scale=min({GIF_MAX_WIDTH}\\,iw):-1:flags=lanczos")
}

/// ffmpeg's own libx264 equivalent is absent from LGPL-only builds, and MP4 is
/// the most requested video target, so a failed H.264 encode is retried with
/// the MPEG-4 Part 2 encoder every build carries.
fn h264_missing(stderr: &str) -> bool {
    stderr.contains("Unknown encoder") && stderr.contains("libx264")
}

fn encode_video(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if control
        .as_deref()
        .is_some_and(|control| control.cancel.load(Ordering::Relaxed))
    {
        return Err(ConvertError::Cancelled);
    }
    let extension = file_extension(input_name);
    let codecs = source_codecs(input, &extension);
    if let Some(codecs) = &codecs {
        if codecs.video.is_empty() && !codecs.unknown_video {
            return Err(ConvertError::UnsupportedVideoCodec {
                stream: "video",
                codec: "none".to_owned(),
                container: target.extension(),
            });
        }
    }
    let ffmpeg = resolve_ffmpeg(video)?;
    let input_path = TempVideoPath::new(if extension.is_empty() {
        "bin"
    } else {
        &extension
    });
    std::fs::write(input_path.path(), input)?;
    let output_path = TempVideoPath::new(target.extension());

    match target {
        OutputFormat::Gif => encode_gif(&ffmpeg, input_path.path(), output_path.path(), control)?,
        OutputFormat::Apng => encode_apng(&ffmpeg, input_path.path(), output_path.path(), control)?,
        target if target.is_video_target() => encode_container(
            &ffmpeg,
            input_path.path(),
            output_path.path(),
            target,
            codecs.as_ref(),
            control,
        )?,
        _ => unreachable!("only a video target or GIF reaches encode_video"),
    }

    let bytes = std::fs::read(output_path.path()).map_err(|_| ConvertError::FfmpegEmptyOutput)?;
    validate_video_output(&bytes, target)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

fn validate_video_output(bytes: &[u8], target: OutputFormat) -> Result<(), ConvertError> {
    if bytes.is_empty() {
        return Err(ConvertError::FfmpegEmptyOutput);
    }
    let valid_container = match target {
        OutputFormat::Mp4 | OutputFormat::M4a => bytes.get(4..8) == Some(b"ftyp"),
        OutputFormat::Aac => bytes.len() >= 2 && bytes[0] == 0xff && (bytes[1] & 0xf0) == 0xf0,
        OutputFormat::Ac3 => bytes.len() >= 2 && bytes[0] == 0x0b && bytes[1] == 0x77,
        OutputFormat::Mov => bytes.get(4..8) == Some(b"ftyp") && bytes.get(8..12) == Some(b"qt  "),
        OutputFormat::Webm | OutputFormat::Mkv => bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]),
        OutputFormat::Avi => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI "),
        OutputFormat::Gif => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        OutputFormat::Apng => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        OutputFormat::Wav => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"),
        OutputFormat::Flac => bytes.starts_with(b"fLaC"),
        OutputFormat::Aiff => {
            bytes.starts_with(b"FORM") && matches!(bytes.get(8..12), Some(b"AIFF") | Some(b"AIFC"))
        }
        OutputFormat::Au => bytes.starts_with(b".snd"),
        OutputFormat::Opus | OutputFormat::Ogg => bytes.starts_with(b"OggS"),
        OutputFormat::Mp3 => {
            bytes.starts_with(b"ID3")
                || (bytes.len() >= 2 && bytes[0] == 0xff && (bytes[1] & 0xe0) == 0xe0)
        }
        OutputFormat::Wmv | OutputFormat::Asf => {
            bytes.starts_with(&[0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11])
        }
        OutputFormat::Flv => bytes.starts_with(b"FLV"),
        OutputFormat::Mpg | OutputFormat::Vob => bytes.starts_with(&[0x00, 0x00, 0x01, 0xba]),
        OutputFormat::Ts => bytes.first() == Some(&0x47),
        OutputFormat::Ogv => bytes.starts_with(b"OggS"),
        OutputFormat::ThreeGp | OutputFormat::ThreeG2 | OutputFormat::F4v => {
            bytes.get(4..8) == Some(b"ftyp")
        }
        OutputFormat::Hevc | OutputFormat::H264 => {
            bytes.starts_with(&[0, 0, 0, 1]) || bytes.starts_with(&[0, 0, 1])
        }
        OutputFormat::M4v => {
            bytes.starts_with(&[0, 0, 1, 0xb0]) || bytes.starts_with(&[0, 0, 1, 0xb6])
        }
        OutputFormat::Mxf | OutputFormat::MxfD10 => bytes.starts_with(&[0x06, 0x0e, 0x2b, 0x34]),
        OutputFormat::Wtv => bytes.starts_with(&[0xb7, 0xd8, 0x00, 0x20, 0x37, 0x49, 0xda, 0x11]),
        OutputFormat::Dv => bytes.starts_with(&[0x1f, 0x07, 0x00]),
        OutputFormat::Mjpg => bytes.starts_with(&[0xff, 0xd8]),
        OutputFormat::Mpeg2Video => bytes.starts_with(&[0x00, 0x00, 0x01, 0xb3]),
        OutputFormat::Dirac => bytes.starts_with(b"BBCD"),
        OutputFormat::Dnxhd => bytes.starts_with(&[0x00, 0x00, 0x02, 0x80]),
        OutputFormat::H261 => bytes.starts_with(&[0x00, 0x01]),
        OutputFormat::H263 => bytes.starts_with(&[0x00, 0x00, 0x80]),
        OutputFormat::Nut => bytes.starts_with(b"nut/multimedia container"),
        OutputFormat::Rm => bytes.starts_with(b".RMF"),
        OutputFormat::Roq => bytes.starts_with(&[0x84, 0x10, 0xff, 0xff]),
        OutputFormat::Swf => {
            bytes.starts_with(b"FWS") || bytes.starts_with(b"CWS") || bytes.starts_with(b"ZWS")
        }
        OutputFormat::Yuv4MpegPipe => bytes.starts_with(b"YUV4MPEG2"),
        OutputFormat::Gxf => bytes.starts_with(&[0x00, 0x00, 0x00, 0x00, 0x01, 0xbc]),
        OutputFormat::Amv => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AMV "),
        _ => true,
    };
    if !valid_container {
        return Err(ConvertError::FfmpegInvalidOutput {
            container: target.extension(),
        });
    }
    Ok(())
}

/// `-progress pipe:1 -nostats` for a run that is being tracked. An untracked
/// run omits them so its stdout stays free for a frame pipeline.
fn progress_args(tracked: bool) -> &'static [&'static str] {
    if tracked {
        &["-progress", "pipe:1", "-nostats"]
    } else {
        &[]
    }
}

/// The `-f <demuxer>` arguments for an input extension that ffmpeg cannot
/// probe from the bytes or the extension alone (raw PCM, ADPCM, headerless
/// video). Existing containers return an empty list and keep probing.
fn input_format_args(extension: &str) -> Vec<&'static str> {
    if crate::shared::is_module_extension(extension) {
        return vec!["-f", "libopenmpt"];
    }
    match crate::ffmpeg_formats::input_demuxer(extension) {
        Some(demuxer) => vec!["-f", demuxer],
        None => Vec::new(),
    }
}

/// Runs one encoding invocation, streaming progress and honouring cancellation
/// only when a control was supplied.
fn run_encode(
    command: &mut std::process::Command,
    ffmpeg: &Path,
    control: Option<&mut VideoControl<'_>>,
) -> Result<(), ConvertError> {
    match control {
        Some(control) => run_ffmpeg_tracked(
            command,
            ffmpeg,
            control.cancel,
            Some(&mut *control.on_progress),
        ),
        None => run_ffmpeg(command, ffmpeg).map(|_| ()),
    }
}

/// The even-dimension scale filter every yuv420p encoder here is given: it
/// rounds an odd width or height down instead of failing.
const EVEN_SCALE: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";

/// How one ffmpeg-only video target is encoded. The existing MP4/WebM/MOV/AVI/
/// MKV targets keep their remux-or-encode path; every other video target is
/// always encoded with the codecs the website's ffmpeg picks for the same
/// muxer, plus the fixed size, frame rate or sample rate a codec requires.
struct VideoEncodeSpec {
    muxer: &'static str,
    video: &'static [&'static str],
    audio: &'static [&'static str],
    silent: bool,
}

fn video_encode_spec(target: OutputFormat) -> Option<VideoEncodeSpec> {
    let spec = match target {
        OutputFormat::Wmv | OutputFormat::Asf => VideoEncodeSpec {
            muxer: "asf",
            video: &[
                "-c:v",
                "msmpeg4v3",
                "-b:v",
                "15M",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "wmav2", "-b:a", "192k"],
            silent: false,
        },
        OutputFormat::Flv => VideoEncodeSpec {
            muxer: "flv",
            video: &["-c:v", "flv", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &["-c:a", "libmp3lame", "-b:a", "128k"],
            silent: false,
        },
        OutputFormat::Mpg => VideoEncodeSpec {
            muxer: "mpeg",
            video: &[
                "-c:v",
                "mpeg1video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "mp2", "-b:a", "192k"],
            silent: false,
        },
        OutputFormat::Ts => VideoEncodeSpec {
            muxer: "mpegts",
            video: &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "mp2", "-b:a", "192k"],
            silent: false,
        },
        OutputFormat::Ogv => VideoEncodeSpec {
            muxer: "ogv",
            video: &[
                "-c:v",
                "libtheora",
                "-q:v",
                "6",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "libvorbis", "-b:a", "128k"],
            silent: false,
        },
        OutputFormat::ThreeGp | OutputFormat::ThreeG2 => VideoEncodeSpec {
            muxer: if target == OutputFormat::ThreeGp {
                "3gp"
            } else {
                "3g2"
            },
            video: &[
                "-c:v",
                "h263",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=352:288:force_original_aspect_ratio=decrease,pad=352:288:(ow-iw)/2:(oh-ih)/2",
            ],
            audio: &["-c:a", "aac", "-b:a", "128k"],
            silent: false,
        },
        OutputFormat::Hevc => VideoEncodeSpec {
            muxer: "hevc",
            video: &[
                "-c:v",
                "libx265",
                "-preset",
                "medium",
                "-crf",
                "28",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::H264 => VideoEncodeSpec {
            muxer: "h264",
            video: &[
                "-c:v",
                "libx264",
                "-preset",
                "medium",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::M4v => VideoEncodeSpec {
            muxer: "m4v",
            video: &[
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Vob => VideoEncodeSpec {
            muxer: "vob",
            video: &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "mp2", "-b:a", "192k"],
            silent: false,
        },
        OutputFormat::Mxf => VideoEncodeSpec {
            muxer: "mxf",
            video: &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "pcm_s16le", "-ar", "48000"],
            silent: false,
        },
        OutputFormat::Wtv => VideoEncodeSpec {
            muxer: "wtv",
            video: &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "ac3", "-b:a", "192k"],
            silent: false,
        },
        OutputFormat::F4v => VideoEncodeSpec {
            muxer: "f4v",
            video: &[
                "-c:v",
                "libx264",
                "-preset",
                "medium",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "aac", "-b:a", "128k"],
            silent: false,
        },
        OutputFormat::Dv => VideoEncodeSpec {
            muxer: "dv",
            video: &[
                "-c:v",
                "dvvideo",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=720:576:force_original_aspect_ratio=decrease,pad=720:576:(ow-iw)/2:(oh-ih)/2",
                "-r",
                "25",
            ],
            audio: &["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2"],
            silent: false,
        },
        OutputFormat::Mjpg => VideoEncodeSpec {
            muxer: "mjpeg",
            video: &[
                "-c:v",
                "mjpeg",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuvj420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Mpeg2Video => VideoEncodeSpec {
            muxer: "mpeg2video",
            video: &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Vc1 => VideoEncodeSpec {
            muxer: "vc1",
            video: &["-c:v", "vc1", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &[],
            silent: true,
        },
        OutputFormat::Vvc => VideoEncodeSpec {
            muxer: "vvc",
            video: &[
                "-c:v",
                "libvvenc",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Avs2 => VideoEncodeSpec {
            muxer: "avs2",
            video: &["-c:v", "avs2", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &[],
            silent: true,
        },
        OutputFormat::Avs3 => VideoEncodeSpec {
            muxer: "avs3",
            video: &["-c:v", "avs3", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &[],
            silent: true,
        },
        OutputFormat::CavsVideo => VideoEncodeSpec {
            muxer: "cavsvideo",
            video: &["-c:v", "cavs", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &[],
            silent: true,
        },
        OutputFormat::Dirac => VideoEncodeSpec {
            muxer: "dirac",
            video: &["-c:v", "vc2", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &[],
            silent: true,
        },
        OutputFormat::Dnxhd => VideoEncodeSpec {
            muxer: "dnxhd",
            video: &[
                "-c:v",
                "dnxhd",
                "-b:v",
                "90M",
                "-pix_fmt",
                "yuv422p",
                "-vf",
                "scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2",
                "-r",
                "25",
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Evc => VideoEncodeSpec {
            muxer: "evc",
            video: &["-c:v", "evc", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &[],
            silent: true,
        },
        OutputFormat::H261 => VideoEncodeSpec {
            muxer: "h261",
            video: &[
                "-c:v",
                "h261",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=352:288:force_original_aspect_ratio=decrease,pad=352:288:(ow-iw)/2:(oh-ih)/2",
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::H263 => VideoEncodeSpec {
            muxer: "h263",
            video: &[
                "-c:v",
                "h263",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=352:288:force_original_aspect_ratio=decrease,pad=352:288:(ow-iw)/2:(oh-ih)/2",
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Nut => VideoEncodeSpec {
            muxer: "nut",
            video: &[
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &["-c:a", "libvorbis", "-b:a", "128k"],
            silent: false,
        },
        OutputFormat::Rm => VideoEncodeSpec {
            muxer: "rm",
            video: &["-c:v", "rv10", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &["-c:a", "ac3", "-b:a", "192k"],
            silent: false,
        },
        OutputFormat::Roq => VideoEncodeSpec {
            muxer: "roq",
            video: &[
                "-c:v",
                "roqvideo",
                "-pix_fmt",
                "yuv444p",
                "-vf",
                "scale=256:256:force_original_aspect_ratio=decrease,pad=256:256:(ow-iw)/2:(oh-ih)/2",
            ],
            audio: &["-c:a", "roq_dpcm", "-ar", "22050"],
            silent: false,
        },
        OutputFormat::Swf => VideoEncodeSpec {
            muxer: "swf",
            video: &["-c:v", "flv", "-pix_fmt", "yuv420p", "-vf", EVEN_SCALE],
            audio: &["-c:a", "libmp3lame", "-b:a", "128k"],
            silent: false,
        },
        OutputFormat::Yuv4MpegPipe => VideoEncodeSpec {
            muxer: "yuv4mpegpipe",
            video: &[
                "-c:v",
                "wrapped_avframe",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[],
            silent: true,
        },
        OutputFormat::Gxf => VideoEncodeSpec {
            muxer: "gxf",
            video: &[
                "-c:v",
                "mpeg2video",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=720:576:force_original_aspect_ratio=decrease,pad=720:576:(ow-iw)/2:(oh-ih)/2",
                "-r",
                "25",
            ],
            audio: &["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "1"],
            silent: false,
        },
        OutputFormat::MxfD10 => VideoEncodeSpec {
            muxer: "mxf_d10",
            video: &[
                "-c:v",
                "mpeg2video",
                "-b:v",
                "50M",
                "-minrate",
                "50M",
                "-maxrate",
                "50M",
                "-bufsize",
                "2M",
                "-rc_init_occupancy",
                "2000000",
                "-pix_fmt",
                "yuv422p",
                "-vf",
                "scale=720:576:force_original_aspect_ratio=decrease,pad=720:576:(ow-iw)/2:(oh-ih)/2",
                "-r",
                "25",
            ],
            audio: &["-c:a", "pcm_s16le", "-ar", "48000", "-ac", "2"],
            silent: false,
        },
        OutputFormat::Amv => VideoEncodeSpec {
            muxer: "amv",
            video: &[
                "-c:v",
                "amv",
                "-pix_fmt",
                "yuvj420p",
                "-vf",
                EVEN_SCALE,
            ],
            audio: &[
                "-c:a",
                "adpcm_ima_amv",
                "-ar",
                "22050",
                "-ac",
                "1",
                "-block_size",
                "882",
            ],
            silent: false,
        },
        _ => return None,
    };
    Some(spec)
}

/// Encodes one of the dynamic FFmpeg output formats. The spec table names the
/// muxer and any codec arguments the format needs; an empty argument list lets
/// ffmpeg choose its own default codec for the muxer, which is what the site's
/// FFmpeg handler does.
fn encode_ffmpeg_format(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    format: FfmpegFormat,
    control: Option<&mut VideoControl<'_>>,
) -> Result<(), ConvertError> {
    let spec = format.spec();
    let extension = input
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let mut command = ffmpeg_command(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(extension))
        .arg("-i")
        .arg(input);
    match spec.kind {
        FfmpegKind::Audio => {
            command.args(["-vn", "-map", "0:a:0"]);
            if spec.strict {
                command.args(["-strict", "-2"]);
            }
            command.args(spec.audio_args);
        }
        FfmpegKind::Video => {
            command.args(["-map", "0:v?"]);
            if spec.silent {
                command.arg("-an");
            } else {
                command.args(["-map", "0:a?"]);
            }
            if spec.strict {
                command.args(["-strict", "-2"]);
            }
            command.args(spec.video_args);
            if !spec.silent {
                command.args(spec.audio_args);
            }
        }
        FfmpegKind::Image => {
            command.args(["-map", "0:v:0", "-frames:v", "1"]);
            if spec.strict {
                command.args(["-strict", "-2"]);
            }
            command.args(spec.video_args);
        }
        FfmpegKind::Subtitle => {
            command.args(["-map", "0:s?"]);
            if spec.strict {
                command.args(["-strict", "-2"]);
            }
            command.args(spec.subtitle_args);
        }
    }
    command.args(["-f", spec.muxer]).arg(output);
    run_encode(&mut command, ffmpeg, control)
}

fn encode_container(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    target: OutputFormat,
    codecs: Option<&VideoCodecs>,
    mut control: Option<&mut VideoControl<'_>>,
) -> Result<(), ConvertError> {
    if let OutputFormat::Ffmpeg(format) = target {
        return encode_ffmpeg_format(ffmpeg, input, output, format, control);
    }
    if let Some(spec) = video_encode_spec(target) {
        let mut command = ffmpeg_command(ffmpeg);
        command
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(progress_args(control.is_some()))
            .arg("-i")
            .arg(input)
            .args(["-map", "0:v?"]);
        if spec.silent {
            command.arg("-an");
        } else {
            command.args(["-map", "0:a?"]);
        }
        command.args(spec.video);
        if !spec.silent {
            command.args(spec.audio);
        }
        command.args(["-f", spec.muxer]);
        command.arg(output);
        return run_encode(&mut command, ffmpeg, control);
    }
    let (video_allowed, audio_allowed) = remux_codecs(target).unwrap_or((&[][..], &[][..]));
    let copy_video = codecs.is_some_and(|codecs| {
        !codecs.unknown_video
            && !codecs.video.is_empty()
            && codecs
                .video
                .iter()
                .all(|codec| video_allowed.contains(&codec.as_str()))
    });
    let copy_audio = codecs.is_some_and(|codecs| {
        !codecs.unknown_audio
            && codecs
                .audio
                .iter()
                .all(|codec| audio_allowed.contains(&codec.as_str()))
    });

    // `scale` rounds an odd width or height down instead of failing: the
    // yuv420p pixel format every encoder here is given cannot hold an odd size.
    let extension = input
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let mut command = ffmpeg_command(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(extension))
        .arg("-i")
        .arg(input)
        .args(["-map", "0:v?", "-map", "0:a?"]);
    if copy_video {
        command.args(["-c:v", "copy"]);
    } else {
        match target {
            OutputFormat::Mp4 | OutputFormat::Mov | OutputFormat::Mkv => {
                command.args([
                    "-c:v",
                    "libx264",
                    "-preset",
                    "medium",
                    "-crf",
                    "23",
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                ]);
            }
            OutputFormat::Webm => {
                command.args([
                    "-c:v",
                    "libvpx-vp9",
                    "-crf",
                    "32",
                    "-b:v",
                    "0",
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                ]);
            }
            OutputFormat::Avi => {
                command.args([
                    "-c:v",
                    "mpeg4",
                    "-q:v",
                    "3",
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                ]);
            }
            _ => unreachable!("only a video container reaches encode_container"),
        }
    }
    if copy_audio {
        command.args(["-c:a", "copy"]);
    } else {
        match target {
            OutputFormat::Mp4 | OutputFormat::Mov | OutputFormat::Mkv => {
                command.args(["-c:a", "aac", "-b:a", "128k"]);
            }
            OutputFormat::Webm => {
                command.args(["-c:a", "libopus", "-b:a", "128k"]);
            }
            OutputFormat::Avi => {
                command.args(["-c:a", "mp3", "-b:a", "128k"]);
            }
            _ => unreachable!("only a video container reaches encode_container"),
        }
    }
    match target {
        OutputFormat::Mp4 => {
            command.args(["-movflags", "+faststart", "-f", "mp4"]);
        }
        OutputFormat::Mov => {
            command.args(["-movflags", "+faststart", "-f", "mov"]);
        }
        OutputFormat::Webm => {
            command.args(["-f", "webm"]);
        }
        OutputFormat::Avi => {
            command.args(["-f", "avi"]);
        }
        OutputFormat::Mkv => {
            command.args(["-f", "matroska"]);
        }
        _ => unreachable!("only a video container reaches encode_container"),
    }
    command.arg(output);

    let result = run_encode(&mut command, ffmpeg, control.as_deref_mut());
    let Err(error) = result else {
        return Ok(());
    };
    // Only a build without libx264 is worth a second attempt: any other
    // failure would fail the same way with a different encoder.
    if !matches!(
        target,
        OutputFormat::Mp4 | OutputFormat::Mov | OutputFormat::Mkv
    ) || !matches!(&error, ConvertError::FfmpegFailed { stderr, .. } if h264_missing(stderr))
    {
        return Err(error);
    }
    let mut retry = ffmpeg_command(ffmpeg);
    retry
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(extension))
        .arg("-i")
        .arg(input)
        .args(["-map", "0:v?", "-map", "0:a?"]);
    if copy_video {
        retry.args(["-c:v", "copy"]);
    } else {
        retry.args([
            "-c:v",
            "mpeg4",
            "-q:v",
            "3",
            "-pix_fmt",
            "yuv420p",
            "-vf",
            "scale=trunc(iw/2)*2:trunc(ih/2)*2",
        ]);
    }
    if copy_audio {
        retry.args(["-c:a", "copy"]);
    } else {
        retry.args(["-c:a", "aac", "-b:a", "128k"]);
    }
    match target {
        OutputFormat::Mp4 => {
            retry.args(["-movflags", "+faststart", "-f", "mp4"]);
        }
        OutputFormat::Mov => {
            retry.args(["-movflags", "+faststart", "-f", "mov"]);
        }
        OutputFormat::Mkv => {
            retry.args(["-f", "matroska"]);
        }
        _ => unreachable!("only MP4, MOV and MKV retry without libx264"),
    }
    retry.arg(output);
    run_encode(&mut retry, ffmpeg, control)
}

/// Encodes a GIF in two passes: `palettegen` derives a 256-colour palette from
/// the frames the GIF will hold, and `paletteuse` maps each frame onto it. A
/// single-pass GIF shares ffmpeg's default 32-colour web palette, which is what
/// makes a naive video-to-GIF conversion look banded.
fn encode_gif(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    mut control: Option<&mut VideoControl<'_>>,
) -> Result<(), ConvertError> {
    let palette = TempVideoPath::new("png");
    let filter = gif_filter();
    let extension = input
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let mut analysis = ffmpeg_command(ffmpeg);
    analysis
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(extension))
        .arg("-i")
        .arg(input)
        .args(["-vf", &format!("{filter},palettegen=stats_mode=diff")])
        .args(["-frames:v", "1"])
        .arg(palette.path());
    run_encode(&mut analysis, ffmpeg, control.as_deref_mut())?;

    let mut render = ffmpeg_command(ffmpeg);
    render
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(extension))
        .arg("-i")
        .arg(input)
        .arg("-i")
        .arg(palette.path())
        .args([
            "-lavfi",
            &format!("{filter}[x];[x][1:v]paletteuse=dither=sierra2_4a"),
        ])
        .args(["-loop", "0"])
        .arg(output);
    run_encode(&mut render, ffmpeg, control)
}

/// Encodes an animated PNG with the same frame rate and width bound as the GIF
/// path, keeping full colour and alpha instead of a 256-colour palette.
fn encode_apng(
    ffmpeg: &Path,
    input: &Path,
    output: &Path,
    control: Option<&mut VideoControl<'_>>,
) -> Result<(), ConvertError> {
    let filter = gif_filter();
    let extension = input
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let mut command = ffmpeg_command(ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(input_format_args(extension))
        .arg("-i")
        .arg(input)
        .args(["-vf", &filter])
        .args(["-plays", "0", "-f", "apng"])
        .arg(output);
    run_encode(&mut command, ffmpeg, control)
}

/// Encodes a sequence of PNG pages as a video, one second per page. This is
/// how a document becomes MP4, WebM, MOV, AVI or MKV: the pages are rendered
/// first and ffmpeg turns them into frames, with no audio track.
pub(crate) fn encode_pages_to_video(
    input_name: &str,
    pages: &[Vec<u8>],
    target: OutputFormat,
    video: &VideoToolConfig,
    mut control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if pages.is_empty() {
        return Err(ConvertError::FfmpegEmptyOutput);
    }
    let ffmpeg = resolve_ffmpeg(video)?;
    let directory = TempPageDir::new();
    std::fs::create_dir_all(&directory.path)?;
    for (index, page) in pages.iter().enumerate() {
        std::fs::write(
            directory.path.join(format!("page_{:04}.png", index + 1)),
            page,
        )?;
    }
    let output_path = TempVideoPath::new(target.extension());
    let pattern = directory.path.join("page_%04d.png");
    let mut command = ffmpeg_command(&ffmpeg);
    command
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(progress_args(control.is_some()))
        .args(["-framerate", "1", "-i"])
        .arg(&pattern)
        .args(["-an"]);
    match target {
        OutputFormat::Mp4 | OutputFormat::Mov | OutputFormat::Mkv => {
            command.args([
                "-c:v",
                "libx264",
                "-preset",
                "medium",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            ]);
        }
        OutputFormat::Webm => {
            command.args([
                "-c:v",
                "libvpx-vp9",
                "-crf",
                "32",
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            ]);
        }
        OutputFormat::Avi => {
            command.args([
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            ]);
        }
        _ => unreachable!("only a video container reaches encode_pages_to_video"),
    }
    match target {
        OutputFormat::Mp4 => {
            command.args(["-movflags", "+faststart", "-f", "mp4"]);
        }
        OutputFormat::Mov => {
            command.args(["-movflags", "+faststart", "-f", "mov"]);
        }
        OutputFormat::Webm => {
            command.args(["-f", "webm"]);
        }
        OutputFormat::Avi => {
            command.args(["-f", "avi"]);
        }
        OutputFormat::Mkv => {
            command.args(["-f", "matroska"]);
        }
        _ => unreachable!("only a video container reaches encode_pages_to_video"),
    }
    command.arg(output_path.path());
    let result = run_encode(&mut command, &ffmpeg, control.as_deref_mut());
    if let Err(error) = result {
        if !matches!(
            target,
            OutputFormat::Mp4 | OutputFormat::Mov | OutputFormat::Mkv
        ) || !matches!(&error, ConvertError::FfmpegFailed { stderr, .. } if h264_missing(stderr))
        {
            return Err(error);
        }
        let mut retry = ffmpeg_command(&ffmpeg);
        retry
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
            .args(progress_args(control.is_some()))
            .args(["-framerate", "1", "-i"])
            .arg(&pattern)
            .args([
                "-an",
                "-c:v",
                "mpeg4",
                "-q:v",
                "3",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale=trunc(iw/2)*2:trunc(ih/2)*2",
            ]);
        match target {
            OutputFormat::Mp4 => {
                retry.args(["-movflags", "+faststart", "-f", "mp4"]);
            }
            OutputFormat::Mov => {
                retry.args(["-movflags", "+faststart", "-f", "mov"]);
            }
            OutputFormat::Mkv => {
                retry.args(["-f", "matroska"]);
            }
            _ => unreachable!("only MP4, MOV and MKV retry without libx264"),
        }
        retry.arg(output_path.path());
        run_encode(&mut retry, &ffmpeg, control)?;
    }
    let bytes = std::fs::read(output_path.path()).map_err(|_| ConvertError::FfmpegEmptyOutput)?;
    validate_video_output(&bytes, target)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

struct TempPageDir {
    path: PathBuf,
}

impl TempPageDir {
    fn new() -> Self {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "convert2it-pages-{}-{sequence}",
                std::process::id()
            )),
        }
    }
}

impl Drop for TempPageDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn extract_video_frame(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
    video: &VideoToolConfig,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let ffmpeg = resolve_ffmpeg(video)?;
    let extension = file_extension(input_name);
    let input_path = TempVideoPath::new(if extension.is_empty() {
        "bin"
    } else {
        &extension
    });
    std::fs::write(input_path.path(), input)?;

    let frame_time_ms = options
        .video_frame_time_ms
        .min(ConversionOptions::MAX_VIDEO_FRAME_TIME_MS);
    let mut command = ffmpeg_command(&ffmpeg);
    command.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    if frame_time_ms > 0 {
        command
            .arg("-ss")
            .arg(format!("{:.3}", frame_time_ms as f64 / 1_000.0));
    }
    command
        .args(input_format_args(&extension))
        .arg("-i")
        .arg(input_path.path())
        .args(["-map", "0:v:0", "-frames:v", "1", "-an"]);
    let width = options
        .video_thumbnail_width
        .min(ConversionOptions::MAX_VIDEO_THUMBNAIL_WIDTH);
    if width > 0 {
        command.args(["-vf", &format!("scale={}:-2:flags=lanczos", width.max(16))]);
    }
    command.args(["-f", "image2pipe", "-vcodec", "png", "pipe:1"]);

    let output = run_ffmpeg(&mut command, &ffmpeg)?;
    if output.stdout.is_empty() {
        return Err(ConvertError::FfmpegEmptyOutput);
    }
    let image = image::load_from_memory(&output.stdout)?;
    if target == OutputFormat::Mpc {
        let (mpc, cache) = crate::extra_images::encode_mpc(&image)?;
        return Ok(vec![
            ConvertedFile {
                name: output_name(input_name, "mpc"),
                bytes: mpc,
            },
            ConvertedFile {
                name: output_name(input_name, "cache"),
                bytes: cache,
            },
        ]);
    }
    let bytes = encode_image(image, target, options)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

#[derive(Default)]
pub(crate) struct VideoCodecs {
    pub(crate) video: Vec<String>,
    pub(crate) audio: Vec<String>,
    pub(crate) unknown_video: bool,
    pub(crate) unknown_audio: bool,
}

pub(crate) fn mp4_video_codecs(input: &[u8]) -> Option<VideoCodecs> {
    let moov = mp4_find(input, b"moov")?;
    let mut codecs = VideoCodecs::default();
    for (kind, trak) in mp4_child_boxes(moov) {
        if kind != *b"trak" {
            continue;
        }
        let mdia = match mp4_find(trak, b"mdia") {
            Some(mdia) => mdia,
            None => continue,
        };
        let handler = mp4_find(mdia, b"hdlr")
            .and_then(|hdlr| hdlr.get(8..12))
            .unwrap_or(b"");
        let stsd = mp4_find(mdia, b"minf")
            .and_then(|minf| mp4_find(minf, b"stbl"))
            .and_then(|stbl| mp4_find(stbl, b"stsd"));
        let Some(stsd) = stsd else {
            continue;
        };
        let entries = stsd
            .get(4..8)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_be_bytes)
            .unwrap_or(0) as usize;
        let mut position = 8;
        for _ in 0..entries {
            let Some(size_bytes) = stsd.get(position..position + 4) else {
                break;
            };
            let size = u32::from_be_bytes(size_bytes.try_into().ok()?) as usize;
            if size < 8 || position + size > stsd.len() {
                break;
            }
            let format = stsd.get(position + 4..position + 8)?;
            match handler {
                b"vide" => match mp4_codec_name(format) {
                    Some(codec) => codecs.video.push(codec.to_owned()),
                    None => codecs.unknown_video = true,
                },
                b"soun" => match mp4_codec_name(format) {
                    Some(codec) => codecs.audio.push(codec.to_owned()),
                    None => codecs.unknown_audio = true,
                },
                _ => {}
            }
            position += size;
        }
    }
    Some(codecs)
}

pub(crate) fn mp4_codec_name(format: &[u8]) -> Option<&'static str> {
    match format {
        b"avc1" | b"avc3" => Some("h264"),
        b"hvc1" | b"hev1" => Some("hevc"),
        b"vp08" => Some("vp8"),
        b"vp09" => Some("vp9"),
        b"av01" => Some("av1"),
        b"mp4a" => Some("aac"),
        b"Opus" => Some("opus"),
        b"ac-3" => Some("ac3"),
        b"ec-3" => Some("eac3"),
        b"mp3 " => Some("mp3"),
        b"vorb" => Some("vorbis"),
        _ => None,
    }
}

pub(crate) fn matroska_video_codecs(input: &[u8]) -> Option<VideoCodecs> {
    let mut position = 0;
    let (segment_start, segment_end) = loop {
        let (id, size) = read_ebml_element(input, &mut position)?;
        if id == 0x1853_8067 {
            let end = ebml_element_end(position, size, input.len());
            break (position, end);
        }
        skip_ebml_element(input, &mut position, size)?;
    };
    let mut codecs = VideoCodecs::default();
    let mut scan = segment_start;
    while scan < segment_end {
        let (id, size) = read_ebml_element(input, &mut scan)?;
        let end = ebml_element_end(scan, size, segment_end);
        if id == 0x1654_AE6B {
            parse_matroska_tracks(&input[scan..end], &mut codecs);
        }
        scan = end;
    }
    Some(codecs)
}

pub(crate) fn parse_matroska_tracks(data: &[u8], codecs: &mut VideoCodecs) {
    let mut position = 0;
    while position < data.len() {
        let Some((id, size)) = read_ebml_element(data, &mut position) else {
            break;
        };
        let end = ebml_element_end(position, size, data.len());
        if id == 0xAE {
            parse_matroska_track(&data[position..end], codecs);
        }
        position = end;
    }
}

pub(crate) fn parse_matroska_track(data: &[u8], codecs: &mut VideoCodecs) {
    let mut track_type = None;
    let mut codec_id = None;
    let mut position = 0;
    while position < data.len() {
        let Some((id, size)) = read_ebml_element(data, &mut position) else {
            break;
        };
        let end = ebml_element_end(position, size, data.len());
        match id {
            0x83 => track_type = size.and_then(|size| read_ebml_uint(data, position, size)),
            0x86 => {
                codec_id = size.and_then(|size| {
                    data.get(position..position + size as usize)
                        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                })
            }
            _ => {}
        }
        position = end;
    }
    let Some(codec) = codec_id.as_deref().and_then(matroska_codec_name) else {
        match track_type {
            Some(1) => codecs.unknown_video = true,
            Some(2) => codecs.unknown_audio = true,
            _ => {}
        }
        return;
    };
    match track_type {
        Some(1) => codecs.video.push(codec.to_owned()),
        Some(2) => codecs.audio.push(codec.to_owned()),
        _ => {}
    }
}

pub(crate) fn matroska_codec_name(codec: &str) -> Option<&'static str> {
    match codec {
        "V_VP8" => Some("vp8"),
        "V_VP9" => Some("vp9"),
        "V_AV1" => Some("av1"),
        "V_MPEG4/ISO/AVC" => Some("h264"),
        "V_MPEGH/ISO/HEVC" => Some("hevc"),
        "A_OPUS" => Some("opus"),
        "A_VORBIS" => Some("vorbis"),
        "A_AAC" => Some("aac"),
        "A_MPEG/L3" => Some("mp3"),
        "A_AC3" => Some("ac3"),
        "A_EAC3" => Some("eac3"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioBitDepth, AudioChannels, Mp3Bitrate};
    use crate::convert::convert_bytes_with_video_config;
    use crate::error::ConvertError;
    use crate::format::OutputFormat;
    use crate::options::ConversionOptions;

    use crate::test_support::png_fixture;
    use std::{
        ffi::{OsStr, OsString},
        path::{Path, PathBuf},
        sync::{Mutex, OnceLock},
    };
    static VIDEO_ENV_LOCK: Mutex<()> = Mutex::new(());
    fn video_testdata(name: &str) -> Vec<u8> {
        std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(name),
        )
        .unwrap()
    }
    fn real_ffmpeg() -> Option<PathBuf> {
        let path = VideoToolConfig::default().resolve()?;
        let output = std::process::Command::new(&path)
            .arg("-version")
            .output()
            .ok()?;
        let version = String::from_utf8_lossy(&output.stdout);
        (output.status.success() && version.contains("ffmpeg version")).then_some(path)
    }
    /// A test that cannot run has to say so where the log will show it.
    /// libtest captures the `print!` macros for a test that passes, so an
    /// `eprintln!` notice never leaves the harness and the skip reads as `ok`.
    /// Writing to the handle directly is not captured. Setting
    /// `CONVERT2IT_REQUIRE_FFMPEG=1` turns the skip into a failure, so a job
    /// that is supposed to have ffmpeg cannot go green without running these.
    fn ffmpeg_for_real_test(test: &str) -> Option<PathBuf> {
        if let Some(ffmpeg) = real_ffmpeg() {
            return Some(ffmpeg);
        }
        let notice = format!("skipped real-ffmpeg {test}: ffmpeg is not available");
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), "{notice}");
        }
        if std::env::var("CONVERT2IT_REQUIRE_FFMPEG").is_ok_and(|value| value == "1") {
            panic!("{notice} (CONVERT2IT_REQUIRE_FFMPEG is set)");
        }
        None
    }

    fn ffmpeg_supports_libopenmpt(ffmpeg: &Path) -> bool {
        let output = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-demuxers"])
            .output();
        output.is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("libopenmpt")
        })
    }

    /// Module music needs an ffmpeg built with `--enable-libopenmpt`. A
    /// distro or custom ffmpeg can be present without it, so that is an
    /// explicit skip rather than a panic under `CONVERT2IT_REQUIRE_FFMPEG`.
    fn ffmpeg_with_libopenmpt_for_real_test(test: &str) -> Option<PathBuf> {
        let ffmpeg = ffmpeg_for_real_test(test)?;
        if ffmpeg_supports_libopenmpt(&ffmpeg) {
            return Some(ffmpeg);
        }
        let notice = format!("skipped real-ffmpeg {test}: ffmpeg was built without libopenmpt");
        {
            use std::io::Write as _;
            let _ = writeln!(std::io::stderr(), "{notice}");
        }
        None
    }

    fn generate_real_video(ffmpeg: &Path, path: &Path) {
        let output = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "libvpx-vp9",
                "-b:v",
                "300k",
                "-c:a",
                "libopus",
                "-shortest",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not generate the synthetic sample: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fn generate_real_avi(ffmpeg: &Path, path: &Path) {
        // MPEG-4 Part 2 video and uncompressed PCM audio: neither stream may be
        // copied into MP4, and both encoders are built into ffmpeg, so the
        // fixture needs no external encoder of its own.
        let output = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=10:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "mpeg4",
                "-q:v",
                "5",
                "-c:a",
                "pcm_s16le",
                "-shortest",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not generate the AVI sample: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    fn ffprobe_streams(ffprobe: &Path, path: &Path) -> String {
        let output = std::process::Command::new(ffprobe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,codec_type,width,height,nb_frames",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
        String::from_utf8_lossy(&output.stdout).into_owned()
    }
    fn ffprobe_for(ffmpeg: &Path) -> Option<PathBuf> {
        let name = if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        };
        let path = ffmpeg.with_file_name(name);
        path.is_file().then_some(path)
    }
    /// FFmpeg 8.0.1 prints a spurious Opus parser error when a Matroska decode
    /// reaches EOF; the stream still decodes and later 8.0.x releases fixed it.
    /// Ignore only that exact diagnostic so any other decoder error still fails.
    fn matroska_decode_stderr_is_clean(stderr: &[u8]) -> bool {
        String::from_utf8_lossy(stderr).lines().all(|line| {
            line.trim().is_empty()
                || (line.starts_with("[opus @ ")
                    && line.ends_with("Error parsing Opus packet header."))
        })
    }
    #[test]
    fn matroska_decode_stderr_filter_ignores_only_the_ffmpeg_8_opus_eof_line() {
        assert!(matroska_decode_stderr_is_clean(b""));
        assert!(matroska_decode_stderr_is_clean(
            b"[opus @ 0x55] Error parsing Opus packet header.\n"
        ));
        assert!(!matroska_decode_stderr_is_clean(
            b"[opus @ 0x55] Error parsing Opus packet header.\n[opus @ 0x55] real failure\n"
        ));
        assert!(!matroska_decode_stderr_is_clean(b"some other error\n"));
    }
    fn ffmpeg_stub() -> &'static Path {
        static STUB: OnceLock<PathBuf> = OnceLock::new();
        STUB.get_or_init(|| {
            let directory =
                std::env::temp_dir().join(format!("convert2it-ffmpeg-stub-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let source = directory.join("ffmpeg_stub.rs");
            std::fs::write(
                &source,
                r#"
    use std::{env, fs, io::{self, Write}, process, thread, time::Duration};
    fn main() {
        let args: Vec<String> = env::args().skip(1).collect();
        if let Ok(log) = env::var("STUB_LOG") {
            let mut options = fs::OpenOptions::new();
            options.create(true).write(true);
            if env::var_os("STUB_LOG_APPEND").is_some() {
                options.append(true);
            } else {
                options.truncate(true);
            }
            if let Ok(mut file) = options.open(log) {
                let _ = writeln!(file, "{}", args.join("\n"));
            }
        }
        if let Ok(marker) = env::var("STUB_FAIL_ONCE") {
            if !fs::metadata(&marker).is_ok_and(|metadata| metadata.len() > 0) {
                let _ = fs::write(&marker, b"1");
                if let Ok(stderr) = env::var("STUB_STDERR") {
                    eprintln!("{stderr}");
                }
                process::exit(1);
            }
        }
        if let Ok(code) = env::var("STUB_EXIT") {
            if let Ok(stderr) = env::var("STUB_STDERR") {
                eprintln!("{stderr}");
            }
            process::exit(code.parse().unwrap_or(1));
        }
        if let Ok(duration) = env::var("STUB_DURATION") {
            eprintln!("Duration: {duration}");
        }
        if let Ok(progress) = env::var("STUB_PROGRESS") {
            for line in progress.split('|') {
                println!("{line}");
            }
        }
        if let Ok(milliseconds) = env::var("STUB_SLEEP_MS") {
            thread::sleep(Duration::from_millis(milliseconds.parse().unwrap_or(0)));
        }
        if args.iter().any(|arg| arg == "image2pipe") {
            let path = env::var("STUB_PNG").unwrap();
            io::stdout().write_all(&fs::read(path).unwrap()).unwrap();
            return;
        }
        if let Some(output) = args.last() {
            if env::var_os("STUB_EMPTY").is_some() {
                let _ = fs::write(output, b"");
            } else if let Ok(prepared) = env::var("STUB_OUTPUT") {
                fs::copy(prepared, output).unwrap();
            }
        }
    }
    "#,
            )
            .unwrap();
            let executable = directory.join(if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            });
            let status = std::process::Command::new("rustc")
                .arg("--edition=2021")
                .arg(&source)
                .arg("-o")
                .arg(&executable)
                .status()
                .expect("rustc must be available to build the ffmpeg test stub");
            assert!(status.success(), "could not build the ffmpeg test stub");
            executable
        })
    }
    struct EnvVars(Vec<(&'static str, Option<OsString>)>);
    impl EnvVars {
        fn new() -> Self {
            Self(Vec::new())
        }

        fn set(&mut self, key: &'static str, value: impl AsRef<OsStr>) -> &mut Self {
            self.0.push((key, std::env::var_os(key)));
            std::env::set_var(key, value);
            self
        }

        fn remove(&mut self, key: &'static str) -> &mut Self {
            self.0.push((key, std::env::var_os(key)));
            std::env::remove_var(key);
            self
        }
    }
    impl Drop for EnvVars {
        fn drop(&mut self) {
            for (key, value) in self.0.drain(..).rev() {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
    #[test]
    fn video_thumbnail_uses_the_ffmpeg_argument_pipeline() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-thumb-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let png = directory.join("thumb.png");
        let log = directory.join("args.log");
        std::fs::write(&png, png_fixture()).unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_PNG", &png)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let result = convert_bytes_with_video_config(
            "movie.mp4",
            &video_testdata("sample-video.mp4"),
            OutputFormat::Png,
            ConversionOptions {
                video_frame_time_ms: 1_500,
                video_thumbnail_width: 640,
                ..Default::default()
            },
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("movie.png"));
        assert_eq!(
            image::load_from_memory(&result[0].bytes).unwrap().width(),
            2
        );

        let args = std::fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-ss", "1.500"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["-vf", "scale=640:-2:flags=lanczos"]));
        assert!(args.contains(&"image2pipe"));
        assert!(args.windows(2).any(|pair| pair == ["-frames:v", "1"]));
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn remux_copies_streams_and_rejects_empty_ffmpeg_output() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-remux-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.webm");
        let log = directory.join("args.log");
        let prepared_bytes = b"\x1aE\xdf\xa3stub-webm".to_vec();
        std::fs::write(&prepared, &prepared_bytes).unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let result = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &video_testdata("sample-vp9-opus.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-vp9-opus.webm"));
        assert_eq!(result[0].bytes, prepared_bytes);
        let args = std::fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-c", "copy"]));
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:v?"]));
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:a?"]));
        assert!(args.windows(2).any(|pair| pair == ["-f", "webm"]));

        env.set("STUB_EMPTY", "1");
        let error = convert_bytes_with_video_config(
            "sample-vp9-opus.webm",
            &video_testdata("sample-vp9-opus.webm"),
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap_err();
        assert!(matches!(error, ConvertError::FfmpegEmptyOutput));

        let invalid = directory.join("invalid.webm");
        std::fs::write(&invalid, b"not-a-container").unwrap();
        env.remove("STUB_EMPTY").set("STUB_OUTPUT", &invalid);
        let error = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &video_testdata("sample-vp9-opus.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ConvertError::FfmpegInvalidOutput { container: "webm" }
        ));
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn remux_surfaces_ffmpeg_stderr_and_missing_binary() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-failure-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_EXIT", "7")
            .set("STUB_STDERR", "stub failure details")
            .remove("STUB_EMPTY");

        let error = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &video_testdata("sample-vp9-opus.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap_err();
        match error {
            ConvertError::FfmpegFailed { status, stderr } => {
                assert_eq!(status, "7");
                assert!(stderr.contains("stub failure details"), "{stderr}");
            }
            other => panic!("expected FfmpegFailed, got {other}"),
        }

        let missing = directory.join("does-not-exist");
        let error = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &video_testdata("sample-vp9-opus.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(missing),
        )
        .unwrap_err();
        assert!(matches!(error, ConvertError::FfmpegNotFound { .. }));
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn ffmpeg_is_discovered_on_path_and_the_route_follows_the_codecs() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-path-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.mp4");
        let log = directory.join("args.log");
        std::fs::write(&prepared, b"\0\0\0\x18ftypstub").unwrap();
        let stub_directory = ffmpeg_stub().parent().unwrap();
        let mut env = EnvVars::new();
        env.set("PATH", stub_directory)
            .set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("CONVERT2IT_FFMPEG")
            .remove("FFMPEG")
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let result = convert_bytes_with_video_config(
            "sample-vp9-opus.webm",
            &video_testdata("sample-vp9-opus.webm"),
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &VideoToolConfig::default(),
        )
        .unwrap();
        assert_eq!(result[0].bytes, b"\0\0\0\x18ftypstub");

        assert_eq!(
            plan_video(
                &video_testdata("sample-video.mp4"),
                "mp4",
                OutputFormat::Webm,
                AudioContainerCodec::Auto
            ),
            VideoPlan::Encode
        );
        assert_eq!(
            plan_video(
                &video_testdata("sample-vp9-opus.mp4"),
                "mp4",
                OutputFormat::Webm,
                AudioContainerCodec::Auto
            ),
            VideoPlan::Remux
        );
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn incompatible_pairs_need_ffmpeg_instead_of_the_stream_copy() {
        let missing_ffmpeg = std::env::temp_dir().join("convert2it-definitely-missing-ffmpeg");
        for name in ["sample-even-h264.mp4", "sample-multitrack-h264.mp4"] {
            let error = convert_bytes_with_video_config(
                name,
                &video_testdata(name),
                OutputFormat::Webm,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(&missing_ffmpeg),
            )
            .unwrap_err();
            match error {
                ConvertError::FfmpegNotFound { path } => assert!(path.contains("ffmpeg"), "{path}"),
                other => panic!("{name}: expected a missing-ffmpeg error, got {other:?}"),
            }
        }
    }

    #[test]
    fn h264_mp4_to_webm_is_encoded_instead_of_rejected() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-encode-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.webm");
        let log = directory.join("args.log");
        std::fs::write(&prepared, b"\x1aE\xdf\xa3stub-encoded-webm").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let result = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-even-h264.webm"));
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("-c:v\nlibvpx-vp9"), "{args}");
        assert!(args.contains("-c:a\nlibopus"), "{args}");
        assert!(args.contains("-crf\n32"), "{args}");
        assert!(!args.contains("-c\ncopy"), "{args}");
        assert!(!args.contains("copy"), "{args}");
        assert!(args.contains("-map\n0:v?"), "{args}");
        assert!(args.contains("-f\nwebm"), "{args}");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn gif_output_encodes_a_palette_and_the_animation() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-gif-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.gif");
        let log = directory.join("args.log");
        std::fs::write(&prepared, b"GIF89a-stub-animation").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_LOG_APPEND", "1")
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let result = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Gif,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-even-h264.gif"));
        assert_eq!(result[0].bytes, b"GIF89a-stub-animation");

        let log = std::fs::read_to_string(&log).unwrap();
        let palette_pass = log
            .split("paletteuse")
            .next()
            .expect("the log holds both passes");
        assert!(palette_pass.contains("palettegen=stats_mode=diff"), "{log}");
        assert!(palette_pass.contains("fps=12"), "{log}");
        assert!(palette_pass.contains("scale=min(480\\,iw)"), "{log}");
        assert!(palette_pass.contains("-frames:v"), "{log}");
        assert!(log.contains("paletteuse=dither=sierra2_4a"), "{log}");
        assert!(log.contains("-loop\n0"), "{log}");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn a_gif_and_an_audio_file_fill_the_mp4_container() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory = std::env::temp_dir().join(format!(
            "convert2it-container-source-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.mp4");
        let log = directory.join("args.log");
        std::fs::write(&prepared, b"\0\0\0\x18ftypstub-container").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        assert_eq!(
            video_container_source(OutputFormat::Mp4, "gif"),
            Some(VideoContainerSource::Image)
        );
        assert_eq!(
            video_container_source(OutputFormat::Mp4, "mp3"),
            Some(VideoContainerSource::Audio)
        );
        assert_eq!(
            video_container_source(OutputFormat::Mp4, "m4a"),
            Some(VideoContainerSource::Audio)
        );
        // An image source fills any video container by encoding its frames.
        assert_eq!(
            video_container_source(OutputFormat::Webm, "gif"),
            Some(VideoContainerSource::Image)
        );
        assert_eq!(
            video_container_source(OutputFormat::Mp4, "png"),
            Some(VideoContainerSource::Image)
        );
        assert_eq!(
            video_container_source(OutputFormat::Mov, "jpeg"),
            Some(VideoContainerSource::Image)
        );
        assert_eq!(video_container_source(OutputFormat::Webm, "mp3"), None);
        assert_eq!(video_container_source(OutputFormat::Mp4, "flac"), None);

        // The audio setting is offered for MP3 and inert for M4A, whose AAC is
        // what the container plays everywhere.
        assert!(audio_container_setting_applies(OutputFormat::Mp4, "mp3"));
        assert!(!audio_container_setting_applies(OutputFormat::Mp4, "m4a"));
        assert!(!audio_container_setting_applies(OutputFormat::Mp4, "gif"));
        assert_eq!(
            audio_container_path(OutputFormat::Mp4, "mp3", AudioContainerCodec::Auto),
            Some(AudioContainerPath::EncodeAac)
        );
        assert_eq!(
            audio_container_path(OutputFormat::Mp4, "mp3", AudioContainerCodec::Copy),
            Some(AudioContainerPath::Copy)
        );
        assert_eq!(
            audio_container_path(OutputFormat::Mp4, "mp3", AudioContainerCodec::Aac),
            Some(AudioContainerPath::EncodeAac)
        );
        for codec in AudioContainerCodec::ALL {
            assert_eq!(
                audio_container_path(OutputFormat::Mp4, "m4a", codec),
                Some(AudioContainerPath::Copy),
                "an M4A's AAC must copy under {codec:?}"
            );
        }
        assert_eq!(
            audio_container_path(OutputFormat::Webm, "mp3", AudioContainerCodec::Auto),
            None
        );

        // A GIF is encoded: an MP4 holds no frame of an image.
        let result = convert_bytes_with_video_config(
            "clip.gif",
            b"GIF89a-the-stub-never-reads-this",
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("clip.mp4"));
        assert_eq!(result[0].bytes, b"\0\0\0\x18ftypstub-container");
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("-c:v\nlibx264"), "{args}");
        assert!(args.contains("-pix_fmt\nyuv420p"), "{args}");
        assert!(args.contains("-movflags\n+faststart"), "{args}");
        assert!(!args.contains("copy"), "{args}");

        // An audio source follows the setting, and a cover picture stays an
        // attached picture instead of becoming a video track.
        for (input, output, codec, copy) in [
            ("song.mp3", "song.mp4", AudioContainerCodec::Auto, false),
            ("song.mp3", "song.mp4", AudioContainerCodec::Copy, true),
            ("song.mp3", "song.mp4", AudioContainerCodec::Aac, false),
            ("track.m4a", "track.mp4", AudioContainerCodec::Auto, true),
            ("track.m4a", "track.mp4", AudioContainerCodec::Aac, true),
        ] {
            let result = convert_bytes_with_video_config(
                input,
                b"\xff\xfb-the-stub-never-reads-this",
                OutputFormat::Mp4,
                ConversionOptions {
                    audio_container_codec: codec,
                    ..Default::default()
                },
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap();
            assert_eq!(result[0].name, PathBuf::from(output));
            let args = std::fs::read_to_string(&log).unwrap();
            assert!(args.contains("-map\n0:a"), "{input} {codec:?}: {args}");
            assert!(args.contains("-map\n0:v:0?"), "{input} {codec:?}: {args}");
            assert!(
                args.contains("-disposition:v:0\nattached_pic"),
                "{input} {codec:?}: {args}"
            );
            assert!(args.contains("-f\nmp4"), "{input} {codec:?}: {args}");
            if copy {
                assert!(
                    args.contains("-c\ncopy") && !args.contains("-c:a\naac"),
                    "{input} {codec:?} must copy: {args}"
                );
            } else {
                assert!(
                    args.contains("-c:a\naac") && args.contains("-b:a\n192k"),
                    "{input} {codec:?} must encode: {args}"
                );
                assert!(
                    args.contains("-c:v\ncopy") && !args.contains("libx264"),
                    "{input} {codec:?}: the picture is still copied: {args}"
                );
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn cancelling_an_encode_kills_ffmpeg_and_reports_progress() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-cancel-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_PROGRESS", "out_time_us=500000|progress=continue")
            .set("STUB_SLEEP_MS", "5000")
            .remove("STUB_LOG")
            .remove("STUB_OUTPUT")
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut updates = Vec::new();
        let started = std::time::Instant::now();
        let mut on_progress = |progress: VideoProgress| {
            updates.push(progress);
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        };
        let mut control = VideoControl {
            cancel: &cancel,
            on_progress: &mut on_progress,
        };
        let error = crate::convert::convert_bytes_with_video_control(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            Some(&mut control),
        )
        .unwrap_err();
        assert!(matches!(error, ConvertError::Cancelled), "{error:?}");
        assert!(
            started.elapsed() < std::time::Duration::from_millis(2_500),
            "the stub sleeps for 5 s, so the cancel did not kill it"
        );
        assert_eq!(
            updates.first(),
            Some(&VideoProgress {
                out_time: std::time::Duration::from_millis(500),
                total: None,
            })
        );
        assert_eq!(updates[0].fraction(), None);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn ffmpeg_without_libx264_falls_back_to_the_mpeg4_encoder() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-fallback-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.mp4");
        let log = directory.join("args.log");
        let marker = directory.join("first-run");
        std::fs::write(&prepared, b"\0\0\0\x18ftypstub").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_LOG_APPEND", "1")
            .set("STUB_OUTPUT", &prepared)
            .set("STUB_FAIL_ONCE", &marker)
            .set("STUB_STDERR", "Unknown encoder 'libx264'")
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        // An AVI always encodes: the native parser cannot prove a stream copy
        // would be legal, so this is the H.264-first path the fallback covers.
        let result = convert_bytes_with_video_config(
            "sample.avi",
            b"stub avi bytes",
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample.mp4"));
        assert_eq!(result[0].bytes, b"\0\0\0\x18ftypstub");
        let log = std::fs::read_to_string(&log).unwrap();
        assert!(log.contains("libx264"), "{log}");
        assert!(log.contains("-c:v\nmpeg4"), "{log}");
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn raw_av1_inputs_reach_the_mp4_encode_path() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-av1-encode-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.mp4");
        std::fs::write(&prepared, b"\0\0\0\x18ftypstub").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");
        for extension in ["av1", "ivf", "obu"] {
            let log = directory.join(format!("args-{extension}.log"));
            env.set("STUB_LOG", &log);
            let input_name = format!("sample.{extension}");
            let result = convert_bytes_with_video_config(
                &input_name,
                b"stub raw av1 bytes",
                OutputFormat::Mp4,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap();
            assert_eq!(result[0].name, PathBuf::from("sample.mp4"));
            assert_eq!(result[0].bytes, b"\0\0\0\x18ftypstub");
            let args = std::fs::read_to_string(&log).unwrap();
            assert!(args.contains("-c:v\nlibx264"), "{extension}: {args}");
            assert!(args.contains("-f\nmp4"), "{extension}: {args}");
            assert!(
                args.contains(&format!(".{extension}")),
                "{extension}: {args}"
            );
            assert!(!args.contains("-c\ncopy"), "{extension}: {args}");
            assert!(!args.contains("-c:v\ncopy"), "{extension}: {args}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn h264_mp4_to_mp4_remuxes_with_stream_copy() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-mp4-remux-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.mp4");
        let log = directory.join("args.log");
        std::fs::write(&prepared, b"\0\0\0\x18ftypstub").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let result = convert_bytes_with_video_config(
            "sample-odd-h264.mp4",
            &video_testdata("sample-odd-h264.mp4"),
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-odd-h264.mp4"));
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("-c\ncopy"), "{args}");
        assert!(args.contains("-map\n0:v?"), "{args}");
        assert!(args.contains("-map\n0:a?"), "{args}");
        assert!(!args.contains("libvpx"), "{args}");
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn mp4_to_mov_and_avi_follow_the_route_table() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-mov-avi-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared_mov = directory.join("prepared.mov");
        let prepared_avi = directory.join("prepared.avi");
        let log = directory.join("args.log");
        std::fs::write(&prepared_mov, b"\0\0\0\x14ftypqt  \0\0\0\0").unwrap();
        std::fs::write(&prepared_avi, b"RIFF\0\0\0\0AVI LIST").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared_mov)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        // H.264/AAC MP4 fits MOV, so the streams are copied.
        let result = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Mov,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-even-h264.mov"));
        assert_eq!(result[0].bytes, b"\0\0\0\x14ftypqt  \0\0\0\0");
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("-c\ncopy"), "{args}");
        assert!(args.contains("-map\n0:v?"), "{args}");
        assert!(args.contains("-map\n0:a?"), "{args}");
        assert!(args.contains("-f\nmov"), "{args}");
        assert!(args.contains("-movflags\n+faststart"), "{args}");
        assert!(!args.contains("libx264"), "{args}");

        // VP9/Opus MP4 does not fit ffmpeg's MOV muxer, so it encodes.
        let result = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &video_testdata("sample-vp9-opus.mp4"),
            OutputFormat::Mov,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-vp9-opus.mov"));
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("-c:v\nlibx264"), "{args}");
        assert!(args.contains("-c:a\naac"), "{args}");
        assert!(args.contains("-f\nmov"), "{args}");
        assert!(!args.contains("-c\ncopy"), "{args}");
        assert!(!args.contains("-c:v\ncopy"), "{args}");

        // AVI always encodes to MPEG-4 Part 2 video and MP3 audio.
        env.set("STUB_OUTPUT", &prepared_avi);
        let result = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Avi,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(result[0].name, PathBuf::from("sample-even-h264.avi"));
        assert_eq!(result[0].bytes, b"RIFF\0\0\0\0AVI LIST");
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("-c:v\nmpeg4"), "{args}");
        assert!(args.contains("-q:v\n3"), "{args}");
        assert!(args.contains("-c:a\nmp3"), "{args}");
        assert!(args.contains("-b:a\n128k"), "{args}");
        assert!(args.contains("-f\navi"), "{args}");
        assert!(!args.contains("-c\ncopy"), "{args}");
        assert!(!args.contains("-c:v\ncopy"), "{args}");

        // Invalid container bytes are rejected.
        let invalid = directory.join("invalid.mov");
        std::fs::write(&invalid, b"not-a-mov").unwrap();
        env.set("STUB_OUTPUT", &invalid);
        let error = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Mov,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ConvertError::FfmpegInvalidOutput { container: "mov" }
        ));

        let invalid_avi = directory.join("invalid.avi");
        std::fs::write(&invalid_avi, b"not-an-avi").unwrap();
        env.set("STUB_OUTPUT", &invalid_avi);
        let error = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Avi,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ConvertError::FfmpegInvalidOutput { container: "avi" }
        ));

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_converts_mp4_to_mov_and_avi() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("MOV/AVI test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-real-mov-avi-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);

        let source_name = "sample-even-h264.mp4";
        let source = video_testdata(source_name);
        let source_path = directory.join(source_name);
        std::fs::write(&source_path, &source).unwrap();
        let source_audio = copied_stream_md5(&ffmpeg, &source_path, "0:a");
        let source_video = copied_stream_md5(&ffmpeg, &source_path, "0:v");

        // MP4 -> MOV copies H.264/AAC bit for bit.
        let mov = convert_bytes_with_video_config(
            source_name,
            &source,
            OutputFormat::Mov,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(mov[0].name, PathBuf::from("sample-even-h264.mov"));
        assert_eq!(mov[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
        assert_eq!(mov[0].bytes.get(8..12), Some(b"qt  ".as_slice()));
        let mov_path = directory.join("converted.mov");
        std::fs::write(&mov_path, &mov[0].bytes).unwrap();
        assert_eq!(copied_stream_md5(&ffmpeg, &mov_path, "0:a"), source_audio);
        assert_eq!(copied_stream_md5(&ffmpeg, &mov_path, "0:v"), source_video);
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &mov_path);
            assert!(probe.contains("codec_name=h264"), "{probe}");
            assert!(probe.contains("codec_name=aac"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
        }

        // MP4 -> AVI re-encodes to MPEG-4 Part 2 + MP3.
        let avi = convert_bytes_with_video_config(
            source_name,
            &source,
            OutputFormat::Avi,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(avi[0].name, PathBuf::from("sample-even-h264.avi"));
        assert!(avi[0].bytes.starts_with(b"RIFF"));
        assert_eq!(avi[0].bytes.get(8..12), Some(b"AVI ".as_slice()));
        let avi_path = directory.join("converted.avi");
        std::fs::write(&avi_path, &avi[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &avi_path);
            assert!(probe.contains("codec_name=mpeg4"), "{probe}");
            assert!(probe.contains("codec_name=mp3"), "{probe}");
            assert!(probe.contains("codec_type=video"), "{probe}");
            assert!(probe.contains("codec_type=audio"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
        }
        let decoded = std::process::Command::new(&ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&avi_path)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success() && decoded.stderr.is_empty(),
            "the AVI does not decode cleanly: {}",
            String::from_utf8_lossy(&decoded.stderr)
        );

        // VP9/Opus MP4 cannot be copied into MOV by ffmpeg's muxer, so it is
        // re-encoded to H.264/AAC.
        let vp9 = video_testdata("sample-vp9-opus.mp4");
        let mov_encoded = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &vp9,
            OutputFormat::Mov,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(mov_encoded[0].name, PathBuf::from("sample-vp9-opus.mov"));
        let mov_encoded_path = directory.join("vp9.mov");
        std::fs::write(&mov_encoded_path, &mov_encoded[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &mov_encoded_path);
            assert!(probe.contains("codec_name=h264"), "{probe}");
            assert!(probe.contains("codec_name=aac"), "{probe}");
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_encodes_what_stream_copy_cannot() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("encode test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-real-encode-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);

        let avi_path = directory.join("synthetic.avi");
        generate_real_avi(&ffmpeg, &avi_path);
        let avi = std::fs::read(&avi_path).unwrap();

        let mp4 = convert_bytes_with_video_config(
            "synthetic.avi",
            &avi,
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(mp4[0].name, PathBuf::from("synthetic.mp4"));
        assert_eq!(mp4[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
        let mp4_path = directory.join("encoded.mp4");
        std::fs::write(&mp4_path, &mp4[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &mp4_path);
            // libx264 is what every full ffmpeg build ships; an LGPL-only build
            // falls back to the MPEG-4 Part 2 encoder and is still valid MP4.
            assert!(
                probe.contains("codec_name=h264") || probe.contains("codec_name=mpeg4"),
                "{probe}"
            );
            assert!(probe.contains("codec_name=aac"), "{probe}");
            assert!(probe.contains("codec_type=video"), "{probe}");
            assert!(probe.contains("codec_type=audio"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
        }

        let webm = convert_bytes_with_video_config(
            "sample-even-h264.mp4",
            &video_testdata("sample-even-h264.mp4"),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(webm[0].name, PathBuf::from("sample-even-h264.webm"));
        assert!(webm[0].bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
        let webm_path = directory.join("encoded.webm");
        std::fs::write(&webm_path, &webm[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &webm_path);
            assert!(probe.contains("codec_name=vp9"), "{probe}");
            assert!(probe.contains("codec_name=opus"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
        }

        let gif = convert_bytes_with_video_config(
            "synthetic.avi",
            &avi,
            OutputFormat::Gif,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(gif[0].name, PathBuf::from("synthetic.gif"));
        assert!(
            gif[0].bytes.starts_with(b"GIF89a") || gif[0].bytes.starts_with(b"GIF87a"),
            "not a GIF"
        );
        let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&gif[0].bytes))
            .expect("the encoded bytes decode as a GIF");
        let frames = image::AnimationDecoder::into_frames(decoder)
            .collect_frames()
            .expect("every GIF frame decodes");
        // 12 fps over a one-second source. ffmpeg rounds the last interval, so
        // the count is 12 or 13 depending on its version; the source is 320 px
        // wide, so the width cap must not upscale it.
        assert!(
            (11..=13).contains(&frames.len()),
            "expected about 12 frames for a one-second source, got {}",
            frames.len()
        );
        let first = frames[0].buffer();
        assert_eq!((first.width(), first.height()), (320, 240));
        assert_ne!(
            frames[0].buffer().as_raw(),
            frames[6].buffer().as_raw(),
            "the frames are identical, so the animation carries a single image"
        );
        let gif_path = directory.join("encoded.gif");
        std::fs::write(&gif_path, &gif[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &gif_path);
            assert!(probe.contains("codec_name=gif"), "{probe}");
            let counted: u32 = probe
                .lines()
                .find_map(|line| line.strip_prefix("nb_frames="))
                .and_then(|value| value.parse().ok())
                .expect("ffprobe reports the GIF frame count");
            assert!(
                (11..=13).contains(&counted),
                "expected about 12 frames, ffprobe counted {counted}"
            );
            assert!(probe.contains("width=320"), "{probe}");
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_encodes_raw_av1_into_mp4() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("raw AV1 encode test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-real-av1-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join("sample-opus.mp4");
        for (extension, format) in [("av1", "obu"), ("ivf", "ivf"), ("obu", "obu")] {
            let raw_path = directory.join(format!("raw.{extension}"));
            let output = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&source)
                .args(["-map", "0:v:0", "-c:v", "copy", "-f", format])
                .arg(&raw_path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "ffmpeg could not extract raw AV1 .{extension}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let raw = std::fs::read(&raw_path).unwrap();
            let converted = convert_bytes_with_video_config(
                &format!("raw.{extension}"),
                &raw,
                OutputFormat::Mp4,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            assert_eq!(converted[0].name, PathBuf::from("raw.mp4"));
            assert_eq!(converted[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
            let mp4_path = directory.join(format!("encoded-{extension}.mp4"));
            std::fs::write(&mp4_path, &converted[0].bytes).unwrap();
            if let Some(ffprobe) = ffprobe.as_ref() {
                let probe = ffprobe_streams(ffprobe, &mp4_path);
                assert!(
                    probe.contains("codec_name=h264") || probe.contains("codec_name=mpeg4"),
                    "{extension}: {probe}"
                );
                assert!(probe.contains("codec_type=video"), "{extension}: {probe}");
                assert!(probe.contains("width=320"), "{extension}: {probe}");
                assert!(probe.contains("height=240"), "{extension}: {probe}");
                assert!(probe.contains("nb_frames=82"), "{extension}: {probe}");
                assert!(!probe.contains("codec_type=audio"), "{extension}: {probe}");
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_generated_media_remux_and_thumbnails_when_available() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("library test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-real-video-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let input_path = directory.join("synthetic.mp4");
        generate_real_video(&ffmpeg, &input_path);
        let input = std::fs::read(&input_path).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);

        let webm = convert_bytes_with_video_config(
            "synthetic.mp4",
            &input,
            OutputFormat::Webm,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(webm[0].name, PathBuf::from("synthetic.webm"));
        assert!(!webm[0].bytes.is_empty());
        assert!(webm[0].bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
        let webm_path = directory.join("synthetic.webm");
        std::fs::write(&webm_path, &webm[0].bytes).unwrap();
        let ffprobe = ffprobe_for(&ffmpeg);
        let mut webm_streams = None;
        if let Some(ffprobe) = ffprobe.as_ref() {
            let output = std::process::Command::new(ffprobe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=format_name:stream=codec_name,codec_type,width,height,channels",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&webm_path)
                .output()
                .unwrap();
            assert!(output.status.success());
            let probe = String::from_utf8_lossy(&output.stdout);
            assert!(probe.contains("format_name=matroska,webm"), "{probe}");
            assert!(probe.contains("codec_name=vp9"), "{probe}");
            assert!(probe.contains("codec_name=opus"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
            let streams = probe
                .lines()
                .filter(|line| !line.starts_with("format_name="))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(streams.contains("codec_type=video"), "{streams}");
            assert!(streams.contains("codec_type=audio"), "{streams}");
            webm_streams = Some(streams);
        }

        let back = convert_bytes_with_video_config(
            "synthetic.webm",
            &webm[0].bytes,
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(back[0].name, PathBuf::from("synthetic.mp4"));
        assert_eq!(back[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
        let back_path = directory.join("synthetic-roundtrip.mp4");
        std::fs::write(&back_path, &back[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let output = std::process::Command::new(ffprobe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=format_name:stream=codec_name,codec_type,width,height,channels",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&back_path)
                .output()
                .unwrap();
            assert!(output.status.success());
            let probe = String::from_utf8_lossy(&output.stdout);
            assert!(
                probe.contains("format_name=") && probe.contains("mp4"),
                "{probe}"
            );
            assert!(probe.contains("codec_name=vp9"), "{probe}");
            assert!(probe.contains("codec_name=opus"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
            let streams = probe
                .lines()
                .filter(|line| !line.starts_with("format_name="))
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(webm_streams) = webm_streams.as_deref() {
                assert_eq!(webm_streams, streams);
            }
        }

        let thumbnails = [
            (OutputFormat::Png, image::ImageFormat::Png),
            (OutputFormat::Jpeg, image::ImageFormat::Jpeg),
            (OutputFormat::Webp, image::ImageFormat::WebP),
        ];
        for (target, format) in thumbnails {
            let thumbnail = convert_bytes_with_video_config(
                "synthetic.mp4",
                &input,
                target,
                ConversionOptions {
                    video_frame_time_ms: 500,
                    video_thumbnail_width: 160,
                    ..Default::default()
                },
                &config,
            )
            .unwrap();
            assert!(!thumbnail[0].bytes.is_empty());
            assert_eq!(image::guess_format(&thumbnail[0].bytes).unwrap(), format);
            let decoded = image::load_from_memory(&thumbnail[0].bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (160, 120));
        }

        let at_zero = convert_bytes_with_video_config(
            "synthetic.mp4",
            &input,
            OutputFormat::Png,
            ConversionOptions {
                video_frame_time_ms: 0,
                video_thumbnail_width: 160,
                ..Default::default()
            },
            &config,
        )
        .unwrap();
        let at_half_second = convert_bytes_with_video_config(
            "synthetic.mp4",
            &input,
            OutputFormat::Png,
            ConversionOptions {
                video_frame_time_ms: 500,
                video_thumbnail_width: 160,
                ..Default::default()
            },
            &config,
        )
        .unwrap();
        assert_ne!(at_zero[0].bytes, at_half_second[0].bytes);

        let error = convert_bytes_with_video_config(
            "synthetic.mp4",
            &input,
            OutputFormat::Png,
            ConversionOptions {
                video_frame_time_ms: 10_000,
                video_thumbnail_width: 160,
                ..Default::default()
            },
            &config,
        )
        .unwrap_err();
        assert!(matches!(error, ConvertError::FfmpegEmptyOutput));
        assert_eq!(error.to_string(), "ffmpeg produced no output");

        let error = convert_bytes_with_video_config(
            "broken.mp4",
            b"not a movie",
            OutputFormat::Webm,
            ConversionOptions::default(),
            &config,
        )
        .unwrap_err();
        match error {
            ConvertError::FfmpegFailed { status, stderr } => {
                assert_ne!(status, "0");
                assert!(!stderr.is_empty());
            }
            other => panic!("expected a real ffmpeg failure, got {other}"),
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// One stream, copied out with ffmpeg and hashed, so a remux that
    /// re-encoded or dropped it cannot pass.
    fn copied_stream_md5(ffmpeg: &Path, path: &Path, stream: &str) -> String {
        let output = std::process::Command::new(ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", stream, "-c", "copy", "-f", "md5", "-"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not hash {stream} of {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// The audio stream, copied out with ffmpeg and hashed, so a remux that
    /// re-encoded or dropped it cannot pass.
    fn copied_audio_md5(ffmpeg: &Path, path: &Path) -> String {
        copied_stream_md5(ffmpeg, path, "0:a")
    }

    #[test]
    fn real_ffmpeg_encodes_images_into_video_containers() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("library image-to-video test") else {
            return;
        };
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let png = crate::test_support::png_fixture();
        for target in [
            OutputFormat::Mp4,
            OutputFormat::Webm,
            OutputFormat::Mov,
            OutputFormat::Avi,
            OutputFormat::Mkv,
        ] {
            let converted = convert_bytes_with_video_config(
                "still.png",
                &png,
                target,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("still.{}", target.extension()))
            );
            assert!(!converted[0].bytes.is_empty());
        }
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"32\"><rect width=\"32\" height=\"32\" fill=\"red\"/></svg>";
        let converted = convert_bytes_with_video_config(
            "logo.svg",
            svg,
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("logo.mp4"));
        assert_eq!(converted[0].bytes.get(4..8), Some(&b"ftyp"[..]));
    }

    #[test]
    fn real_ffmpeg_encodes_document_pages_into_video_containers() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("library document-to-video test") else {
            return;
        };
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let html = convert_bytes_with_video_config(
            "page.html",
            b"<h1>Hello video</h1><p>One page.</p>",
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(html[0].name, PathBuf::from("page.mp4"));
        assert_eq!(html[0].bytes.get(4..8), Some(&b"ftyp"[..]));

        let pdf =
            crate::convert::convert_bytes("note.txt", b"Hello video", OutputFormat::Pdf).unwrap();
        let video = convert_bytes_with_video_config(
            "note.pdf",
            &pdf[0].bytes,
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(video[0].name, PathBuf::from("note.mp4"));
        assert_eq!(video[0].bytes.get(4..8), Some(&b"ftyp"[..]));

        let data = convert_bytes_with_video_config(
            "people.json",
            b"[{\"name\":\"Ada\",\"age\":36}]",
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(data[0].name, PathBuf::from("people.mp4"));
        assert_eq!(data[0].bytes.get(4..8), Some(&b"ftyp"[..]));

        let pptx = convert_bytes_with_video_config(
            "clip.mp4",
            &std::fs::read(crate::test_support::fixture_path("sample-vp9-opus.mp4")).unwrap(),
            OutputFormat::Pptx,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(pptx[0].name, PathBuf::from("clip.pptx"));
        assert!(pptx[0].bytes.starts_with(b"PK"));
    }

    #[test]
    fn real_ffmpeg_makes_a_pdf_from_a_video_frame() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("library video-to-PDF test") else {
            return;
        };
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let input =
            std::fs::read(crate::test_support::fixture_path("sample-vp9-opus.mp4")).unwrap();
        let pdf = convert_bytes_with_video_config(
            "clip.mp4",
            &input,
            OutputFormat::Pdf,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(pdf[0].name, PathBuf::from("clip.pdf"));
        assert!(pdf[0].bytes.starts_with(b"%PDF-"));

        let avif = convert_bytes_with_video_config(
            "clip.mp4",
            &input,
            OutputFormat::Avif,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(avif[0].name, PathBuf::from("clip.avif"));
        assert_eq!(avif[0].bytes.get(4..8), Some(&b"ftyp"[..]));
    }

    #[test]
    fn real_ffmpeg_makes_an_animated_gif_from_mp4_mov_and_webm() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("library video-to-GIF test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-video-to-gif-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);

        // A moving MPEG-4 Part 2 clip, which every ffmpeg build can encode,
        // and a stream copy of it in a MOV container. The WebM source is the
        // committed VP9/Opus fixture, so each of the three demanded containers
        // is read as its own container rather than as one sniffed shape.
        let mp4_path = directory.join("moving.mp4");
        let output = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=10:duration=1",
                "-c:v",
                "mpeg4",
                "-q:v",
                "5",
                "-an",
            ])
            .arg(&mp4_path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not generate the MP4 sample: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mov_path = directory.join("moving.mov");
        let output = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&mp4_path)
            .args(["-map", "0:v?", "-c", "copy"])
            .arg(&mov_path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not write the MOV sample: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let webm_path = directory.join("moving.webm");
        generate_real_video(&ffmpeg, &webm_path);

        for name in ["moving.mp4", "moving.mov", "moving.webm"] {
            let bytes = std::fs::read(directory.join(name)).unwrap();
            let converted = convert_bytes_with_video_config(
                name,
                &bytes,
                OutputFormat::Gif,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            let expected = format!("{}.gif", &name[..name.rfind('.').unwrap()]);
            assert_eq!(converted[0].name, PathBuf::from(&expected));
            assert!(
                converted[0].bytes.starts_with(b"GIF89a")
                    || converted[0].bytes.starts_with(b"GIF87a"),
                "{name} did not produce a GIF"
            );
            let decoder =
                image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&converted[0].bytes))
                    .expect("the encoded bytes decode as a GIF");
            let frames = image::AnimationDecoder::into_frames(decoder)
                .collect_frames()
                .expect("every GIF frame decodes");
            assert!(
                (11..=13).contains(&frames.len()),
                "{name}: expected about twelve frames for a one-second source, got {}",
                frames.len()
            );
            assert_eq!(
                (frames[0].buffer().width(), frames[0].buffer().height()),
                (320, 240),
                "{name}"
            );
            assert!(
                frames[0].buffer().as_raw() != frames[6].buffer().as_raw(),
                "{name}: the frames are identical, so the animation carries one image"
            );

            let apng = convert_bytes_with_video_config(
                name,
                &bytes,
                OutputFormat::Apng,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            let expected = format!("{}.apng", &name[..name.rfind('.').unwrap()]);
            assert_eq!(apng[0].name, PathBuf::from(&expected));
            assert!(apng[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            let animation = crate::images::decode_animation(&apng[0].bytes)
                .unwrap()
                .expect("the encoded bytes are an APNG");
            assert!(
                (11..=13).contains(&animation.frames.len()),
                "{name}: expected about twelve APNG frames, got {}",
                animation.frames.len()
            );
            assert_eq!((animation.width, animation.height), (320, 240), "{name}");
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// How many attached pictures the output carries, so a cover that stayed
    /// album art can be told from one that became a video track.
    fn attached_picture_count(ffprobe: &Path, path: &Path) -> usize {
        let output = std::process::Command::new(ffprobe)
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream_disposition=attached_pic",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(path)
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .matches("attached_pic=1")
            .count()
    }

    #[test]
    fn real_ffmpeg_wraps_audio_and_encodes_a_gif_into_mp4() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("library container-source test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-container-source-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);

        // An MP3: Auto and AAC encode the stream, Copy keeps it bit for bit.
        // `metadata-tone.mp3` carries an ID3 APIC frame, so the cover picture
        // has to survive both paths.
        let mp3_name = "metadata-tone.mp3";
        let mp3 = video_testdata(mp3_name);
        let mp3_path = directory.join(mp3_name);
        std::fs::write(&mp3_path, &mp3).unwrap();
        let mp3_md5 = copied_audio_md5(&ffmpeg, &mp3_path);
        for (codec, copy) in [
            (AudioContainerCodec::Auto, false),
            (AudioContainerCodec::Copy, true),
            (AudioContainerCodec::Aac, false),
        ] {
            let converted = convert_bytes_with_video_config(
                mp3_name,
                &mp3,
                OutputFormat::Mp4,
                ConversionOptions {
                    audio_container_codec: codec,
                    ..Default::default()
                },
                &config,
            )
            .unwrap();
            assert_eq!(converted[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
            let output_path = directory.join(format!("tone-{}.mp4", codec.token()));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let output_md5 = copied_audio_md5(&ffmpeg, &output_path);
            if copy {
                assert_eq!(
                    mp3_md5, output_md5,
                    "Copy must carry the MP3 stream as it is"
                );
            } else {
                assert_ne!(mp3_md5, output_md5, "{codec:?} must re-encode the stream");
            }
            // The encoded file has to decode, not merely exist.
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-map", "0:a", "-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success() && decoded.stderr.is_empty(),
                "{codec:?} left an MP3-to-MP4 file that does not decode cleanly: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            if let Some(ffprobe) = ffprobe.as_ref() {
                let probe = ffprobe_streams(ffprobe, &output_path);
                let expected = if copy {
                    "codec_name=mp3"
                } else {
                    "codec_name=aac"
                };
                assert!(probe.contains(expected), "{codec:?}: {probe}");
                let attached = attached_picture_count(ffprobe, &output_path);
                assert_eq!(attached, 1, "{codec:?} dropped the cover picture");
            }
        }

        // An M4A already carries what MP4 plays everywhere, so every value of
        // the setting copies it: bit-exact audio and never an AAC re-encode.
        for name in [
            "metadata-tone.m4a",
            "sample-aac.m4a",
            // Six channels, so a downmix or an encoder slip cannot pass.
            "sample-aac-51.m4a",
        ] {
            let input = video_testdata(name);
            let source_path = directory.join(name);
            std::fs::write(&source_path, &input).unwrap();
            let source_md5 = copied_audio_md5(&ffmpeg, &source_path);
            for codec in AudioContainerCodec::ALL {
                let converted = convert_bytes_with_video_config(
                    name,
                    &input,
                    OutputFormat::Mp4,
                    ConversionOptions {
                        audio_container_codec: codec,
                        ..Default::default()
                    },
                    &config,
                )
                .unwrap();
                let output_name = format!(
                    "{}-{}.mp4",
                    &name[..name.rfind('.').unwrap()],
                    codec.token()
                );
                assert_eq!(
                    converted[0].name,
                    PathBuf::from(format!("{}.mp4", &name[..name.rfind('.').unwrap()]))
                );
                let output_path = directory.join(&output_name);
                std::fs::write(&output_path, &converted[0].bytes).unwrap();
                assert_eq!(
                    source_md5,
                    copied_audio_md5(&ffmpeg, &output_path),
                    "{name} under {codec:?} did not copy the audio stream"
                );
                if let Some(ffprobe) = ffprobe.as_ref() {
                    let probe = ffprobe_streams(ffprobe, &output_path);
                    assert!(
                        probe.contains("codec_name=aac"),
                        "{name} {codec:?}: {probe}"
                    );
                    let attached = attached_picture_count(ffprobe, &output_path);
                    let expected = if name.starts_with("metadata-tone") {
                        1
                    } else {
                        0
                    };
                    assert_eq!(attached, expected, "{name} {codec:?}");
                }
            }
        }

        // A GIF becomes an H.264 MP4 that keeps the animation's frames and
        // timing.
        let gif_path = directory.join("animation.gif");
        let output = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=10:duration=1",
                "-loop",
                "0",
            ])
            .arg(&gif_path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not generate the GIF sample: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let gif = std::fs::read(&gif_path).unwrap();
        let converted = convert_bytes_with_video_config(
            "animation.gif",
            &gif,
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("animation.mp4"));
        assert_eq!(converted[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
        let mp4_path = directory.join("animation.mp4");
        std::fs::write(&mp4_path, &converted[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let probe = ffprobe_streams(ffprobe, &mp4_path);
            assert!(probe.contains("codec_name=h264"), "{probe}");
            assert!(probe.contains("width=320"), "{probe}");
            assert!(probe.contains("height=240"), "{probe}");
            let frames: u32 = probe
                .lines()
                .find_map(|line| line.strip_prefix("nb_frames="))
                .and_then(|value| value.parse().ok())
                .expect("ffprobe reports the MP4 frame count");
            assert!(
                (9..=11).contains(&frames),
                "expected about ten frames for a one-second ten-fps GIF, got {frames}"
            );
            let duration = std::process::Command::new(ffprobe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "default=noprint_wrappers=1:nokey=1",
                ])
                .arg(&mp4_path)
                .output()
                .unwrap();
            let seconds: f64 = String::from_utf8_lossy(&duration.stdout)
                .trim()
                .parse()
                .expect("ffprobe reports a duration");
            assert!(
                (0.9..=1.1).contains(&seconds),
                "expected about one second of animation, got {seconds}"
            );
        }

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn audio_targets_encode_aac_through_ffmpeg() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-audio-target-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let m4a = directory.join("prepared.m4a");
        let aac = directory.join("prepared.aac");
        let m4a_bytes = b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00M4A isom".to_vec();
        let aac_bytes = vec![0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc];
        std::fs::write(&m4a, &m4a_bytes).unwrap();
        std::fs::write(&aac, &aac_bytes).unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &m4a)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let converted = convert_bytes_with_video_config(
            "tone.mp3",
            &video_testdata("metadata-tone.mp3"),
            OutputFormat::M4a,
            ConversionOptions {
                audio_sample_rate: Some(48_000),
                audio_channels: Some(AudioChannels::Mono),
                audio_track: Some(0),
                ..Default::default()
            },
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("tone.m4a"));
        assert_eq!(converted[0].bytes, m4a_bytes);
        let args = std::fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:a:0"]));
        assert!(args.contains(&"-vn"));
        assert!(args.windows(2).any(|pair| pair == ["-c:a", "aac"]));
        assert!(args.windows(2).any(|pair| pair == ["-b:a", "192k"]));
        assert!(args.windows(2).any(|pair| pair == ["-ar", "48000"]));
        assert!(args.windows(2).any(|pair| pair == ["-ac", "1"]));
        assert!(args.windows(2).any(|pair| pair == ["-f", "ipod"]));

        env.set("STUB_OUTPUT", &aac);
        let converted = convert_bytes_with_video_config(
            "tone.mp3",
            &video_testdata("metadata-tone.mp3"),
            OutputFormat::Aac,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("tone.aac"));
        assert_eq!(converted[0].bytes, aac_bytes);
        let args = std::fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-f", "adts"]));

        let invalid = directory.join("invalid.bin");
        std::fs::write(&invalid, b"not-audio").unwrap();
        env.set("STUB_OUTPUT", &invalid);
        let error = convert_bytes_with_video_config(
            "tone.mp3",
            &video_testdata("metadata-tone.mp3"),
            OutputFormat::M4a,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ConvertError::FfmpegInvalidOutput { container: "m4a" }
        ));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn matroska_remuxes_compatible_video_and_audio() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-mkv-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let prepared = directory.join("prepared.mkv");
        let log = directory.join("args.log");
        let prepared_bytes = b"\x1aE\xdf\xa3stub-mkv".to_vec();
        std::fs::write(&prepared, &prepared_bytes).unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let converted = convert_bytes_with_video_config(
            "sample-vp9-opus.mp4",
            &video_testdata("sample-vp9-opus.mp4"),
            OutputFormat::Mkv,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("sample-vp9-opus.mkv"));
        assert_eq!(converted[0].bytes, prepared_bytes);
        let args = std::fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-c", "copy"]));
        assert!(args.windows(2).any(|pair| pair == ["-f", "matroska"]));

        let converted = convert_bytes_with_video_config(
            "metadata-tone.mp3",
            &video_testdata("metadata-tone.mp3"),
            OutputFormat::Mkv,
            ConversionOptions::default(),
            &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("metadata-tone.mkv"));
        let args = std::fs::read_to_string(&log).unwrap();
        let args: Vec<&str> = args.lines().collect();
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:a"]));
        assert!(args.windows(2).any(|pair| pair == ["-c", "copy"]));
        assert!(args.windows(2).any(|pair| pair == ["-f", "matroska"]));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_writes_matroska_from_video_and_audio() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("matroska test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-real-mkv-test-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);
        for (name, expected) in [
            ("sample-vp9-opus.mp4", "codec_name=vp9"),
            ("metadata-tone.mp3", "codec_name=mp3"),
        ] {
            let input = video_testdata(name);
            let converted = convert_bytes_with_video_config(
                name,
                &input,
                OutputFormat::Mkv,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            assert!(converted[0].bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
            let output_path = directory.join(format!("{}.mkv", &name[..name.rfind('.').unwrap()]));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success() && matroska_decode_stderr_is_clean(&decoded.stderr),
                "{name} -> mkv does not decode cleanly: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            if let Some(ffprobe) = ffprobe.as_ref() {
                let probe = ffprobe_streams(ffprobe, &output_path);
                assert!(probe.contains(expected), "{name}: {probe}");
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_reads_more_video_containers() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("video container input test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-video-inputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let source = directory.join("source.mp4");
        std::fs::write(&source, video_testdata("sample-video.mp4")).unwrap();
        for (extension, muxer) in [("ts", "mpegts"), ("flv", "flv"), ("3gp", "3gp")] {
            let path = directory.join(format!("clip.{extension}"));
            let output = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&source)
                .args(["-c", "copy", "-f", muxer])
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "ffmpeg could not make a {extension} fixture: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let input = std::fs::read(&path).unwrap();
            let name = format!("clip.{extension}");
            let converted = convert_bytes_with_video_config(
                &name,
                &input,
                OutputFormat::Mp4,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            assert_eq!(converted[0].name, PathBuf::from("clip.mp4"));
            assert_eq!(converted[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
            let output_path = directory.join(format!("out-{extension}.mp4"));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success() && decoded.stderr.is_empty(),
                "{name} -> mp4 does not decode cleanly: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn ffmpeg_audio_targets_use_the_right_codecs() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-ffmpeg-audio-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let prepared = directory.join("prepared.bin");
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");

        let cases: [(OutputFormat, &[u8], &[&str]); 9] = [
            (
                OutputFormat::Wav,
                b"RIFF\x00\x00\x00\x00WAVEfmt ",
                &["-c:a", "pcm_s24le", "-f", "wav"],
            ),
            (
                OutputFormat::Flac,
                b"fLaC\x00\x00\x00\x00",
                &["-c:a", "flac", "-sample_fmt", "s32", "-f", "flac"],
            ),
            (
                OutputFormat::Aiff,
                b"FORM\x00\x00\x00\x00AIFF",
                &["-c:a", "pcm_s24be", "-f", "aiff"],
            ),
            (
                OutputFormat::Au,
                b".snd\x00\x00\x00\x00",
                &["-c:a", "pcm_s24be", "-f", "au"],
            ),
            (
                OutputFormat::Opus,
                b"OggS\x00\x00\x00\x00",
                &["-c:a", "libopus", "-b:a", "128k", "-f", "ogg"],
            ),
            (
                OutputFormat::Ogg,
                b"OggS\x00\x00\x00\x00",
                &["-c:a", "libopus", "-b:a", "128k", "-f", "ogg"],
            ),
            (
                OutputFormat::Mp3,
                b"ID3\x04\x00\x00\x00\x00\x00\x00",
                &["-c:a", "libmp3lame", "-b:a", "256k", "-f", "mp3"],
            ),
            (
                OutputFormat::M4a,
                b"\x00\x00\x00\x18ftypM4A \x00\x00\x00\x00M4A isom",
                &["-c:a", "aac", "-b:a", "192k", "-f", "ipod"],
            ),
            (
                OutputFormat::Aac,
                &[0xff, 0xf1, 0x50, 0x80, 0x02, 0x1f, 0xfc],
                &["-c:a", "aac", "-b:a", "192k", "-f", "adts"],
            ),
        ];
        for (target, bytes, expected) in cases {
            std::fs::write(&prepared, bytes).unwrap();
            let converted = convert_bytes_with_video_config(
                "clip.amr",
                b"not-really-amr",
                target,
                ConversionOptions {
                    audio_sample_rate: Some(48_000),
                    audio_channels: Some(AudioChannels::Stereo),
                    audio_track: Some(1),
                    audio_bit_depth: AudioBitDepth::Bit24,
                    mp3_bitrate: Mp3Bitrate::Kbps256,
                    ..Default::default()
                },
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap();
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("clip.{}", target.extension()))
            );
            assert_eq!(converted[0].bytes, bytes, "{target:?}");
            let args = std::fs::read_to_string(&log).unwrap();
            let args: Vec<&str> = args.lines().collect();
            assert!(
                args.windows(2).any(|pair| pair == ["-map", "0:a:1"]),
                "{target:?}: {args:?}"
            );
            assert!(args.contains(&"-vn"), "{target:?}: {args:?}");
            assert!(
                args.windows(2).any(|pair| pair == ["-ar", "48000"]),
                "{target:?}: {args:?}"
            );
            assert!(
                args.windows(2).any(|pair| pair == ["-ac", "2"]),
                "{target:?}: {args:?}"
            );
            for pair in expected.chunks(2) {
                assert!(
                    args.windows(2).any(|window| window == pair),
                    "{target:?} is missing {pair:?}: {args:?}"
                );
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_extracts_audio_from_ffmpeg_containers() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("ffmpeg audio input test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-ffmpeg-audio-inputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let source = directory.join("source.mp4");
        std::fs::write(&source, video_testdata("sample-video.mp4")).unwrap();
        for (extension, muxer, copy) in [
            ("flv", "flv", true),
            ("ts", "mpegts", true),
            ("3gp", "3gp", true),
            ("caf", "caf", false),
        ] {
            let path = directory.join(format!("clip.{extension}"));
            let mut command = std::process::Command::new(&ffmpeg);
            command
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&source);
            if copy {
                command.args(["-c", "copy"]);
            } else {
                command.args(["-vn", "-c:a", "pcm_s16le"]);
            }
            command.args(["-f", muxer]).arg(&path);
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "ffmpeg could not make a {extension} fixture: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let input = std::fs::read(&path).unwrap();
            let name = format!("clip.{extension}");
            let converted = convert_bytes_with_video_config(
                &name,
                &input,
                OutputFormat::Mp3,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            assert_eq!(converted[0].name, PathBuf::from("clip.mp3"));
            assert!(
                converted[0].bytes.starts_with(b"ID3")
                    || (converted[0].bytes[0] == 0xff && (converted[0].bytes[1] & 0xe0) == 0xe0),
                "{name} did not produce an MP3"
            );
            let output_path = directory.join(format!("out-{extension}.mp3"));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success() && decoded.stderr.is_empty(),
                "{name} -> mp3 does not decode cleanly: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_encodes_ac3_audio_targets() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("AC-3 audio target test") else {
            return;
        };
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let input = video_testdata("metadata-tone.mp3");
        let converted = convert_bytes_with_video_config(
            "metadata-tone.mp3",
            &input,
            OutputFormat::Ac3,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        assert_eq!(converted[0].name, PathBuf::from("metadata-tone.ac3"));
        assert_eq!(converted[0].bytes[0], 0x0b);
        assert_eq!(converted[0].bytes[1], 0x77);
        let directory =
            std::env::temp_dir().join(format!("convert2it-real-ac3-target-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let output_path = directory.join("tone.ac3");
        std::fs::write(&output_path, &converted[0].bytes).unwrap();
        let decoded = std::process::Command::new(&ffmpeg)
            .args(["-v", "error", "-i"])
            .arg(&output_path)
            .args(["-map", "0:a", "-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decoded.status.success() && decoded.stderr.is_empty(),
            "mp3 -> ac3 does not decode cleanly: {}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        if let Some(ffprobe) = ffprobe_for(&ffmpeg) {
            let probe = ffprobe_streams(&ffprobe, &output_path);
            assert!(probe.contains("codec_name=ac3"), "{probe}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_encodes_m4a_and_aac_audio_targets() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("audio target test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-audio-target-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);

        for (name, target) in [
            ("metadata-tone.mp3", OutputFormat::M4a),
            ("metadata-tone.mp3", OutputFormat::Aac),
            ("sample-aac.m4a", OutputFormat::M4a),
        ] {
            let input = video_testdata(name);
            let converted = convert_bytes_with_video_config(
                name,
                &input,
                target,
                ConversionOptions::default(),
                &config,
            )
            .unwrap();
            let stem = &name[..name.rfind('.').unwrap()];
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("{stem}.{}", target.extension()))
            );
            if target == OutputFormat::M4a {
                assert_eq!(converted[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
            } else {
                assert_eq!(converted[0].bytes[0], 0xff);
                assert_eq!(converted[0].bytes[1] & 0xf0, 0xf0);
            }
            let output_path = directory.join(format!("{stem}.{}", target.extension()));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-map", "0:a", "-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success() && decoded.stderr.is_empty(),
                "{name} -> {} does not decode cleanly: {}",
                target.extension(),
                String::from_utf8_lossy(&decoded.stderr)
            );
            if let Some(ffprobe) = ffprobe.as_ref() {
                let probe = ffprobe_streams(ffprobe, &output_path);
                assert!(probe.contains("codec_name=aac"), "{name}: {probe}");
            }
        }

        let converted = convert_bytes_with_video_config(
            "metadata-tone.mp3",
            &video_testdata("metadata-tone.mp3"),
            OutputFormat::M4a,
            ConversionOptions {
                audio_sample_rate: Some(48_000),
                audio_channels: Some(AudioChannels::Mono),
                ..Default::default()
            },
            &config,
        )
        .unwrap();
        let output_path = directory.join("mono.m4a");
        std::fs::write(&output_path, &converted[0].bytes).unwrap();
        if let Some(ffprobe) = ffprobe.as_ref() {
            let output = std::process::Command::new(ffprobe)
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=sample_rate,channels",
                    "-of",
                    "default=noprint_wrappers=1",
                ])
                .arg(&output_path)
                .output()
                .unwrap();
            let probe = String::from_utf8_lossy(&output.stdout);
            assert!(probe.contains("sample_rate=48000"), "{probe}");
            assert!(probe.contains("channels=1"), "{probe}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    fn generate_25fps_sample(ffmpeg: &Path, path: &Path) {
        let output = std::process::Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=25:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=1",
                "-c:v",
                "mpeg4",
                "-q:v",
                "5",
                "-c:a",
                "aac",
                "-ar",
                "44100",
                "-ac",
                "2",
                "-shortest",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "ffmpeg could not generate the 25 fps sample: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn ffmpeg_has(ffmpeg: &Path, kind: &str, name: &str) -> bool {
        let output = std::process::Command::new(ffmpeg)
            .args(["-hide_banner", &format!("-{kind}")])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(name))
    }

    fn minimal_video_output(target: OutputFormat) -> Vec<u8> {
        match target {
            OutputFormat::Wmv | OutputFormat::Asf => {
                vec![0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11]
            }
            OutputFormat::Flv => b"FLV".to_vec(),
            OutputFormat::Mpg | OutputFormat::Vob => vec![0, 0, 1, 0xba],
            OutputFormat::Ts => vec![0x47],
            OutputFormat::Ogv => b"OggS".to_vec(),
            OutputFormat::ThreeGp | OutputFormat::ThreeG2 | OutputFormat::F4v => {
                let mut bytes = vec![0, 0, 0, 0];
                bytes.extend_from_slice(b"ftyp");
                bytes
            }
            OutputFormat::Hevc | OutputFormat::H264 => vec![0, 0, 0, 1],
            OutputFormat::M4v => vec![0, 0, 1, 0xb0],
            OutputFormat::Mxf | OutputFormat::MxfD10 => vec![0x06, 0x0e, 0x2b, 0x34],
            OutputFormat::Wtv => vec![0xb7, 0xd8, 0x00, 0x20, 0x37, 0x49, 0xda, 0x11],
            OutputFormat::Dv => vec![0x1f, 0x07, 0x00],
            OutputFormat::Mjpg => vec![0xff, 0xd8],
            OutputFormat::Mpeg2Video => vec![0, 0, 1, 0xb3],
            OutputFormat::Dirac => b"BBCD".to_vec(),
            OutputFormat::Dnxhd => vec![0, 0, 2, 0x80],
            OutputFormat::H261 => vec![0, 1],
            OutputFormat::H263 => vec![0, 0, 0x80],
            OutputFormat::Nut => b"nut/multimedia container".to_vec(),
            OutputFormat::Rm => b".RMF".to_vec(),
            OutputFormat::Roq => vec![0x84, 0x10, 0xff, 0xff],
            OutputFormat::Swf => b"FWS".to_vec(),
            OutputFormat::Yuv4MpegPipe => b"YUV4MPEG2".to_vec(),
            OutputFormat::Gxf => vec![0, 0, 0, 0, 1, 0xbc],
            OutputFormat::Amv => {
                let mut bytes = b"RIFF".to_vec();
                bytes.extend_from_slice(&[0, 0, 0, 0]);
                bytes.extend_from_slice(b"AMV ");
                bytes
            }
            _ => vec![0, 0, 1],
        }
    }

    fn assert_args_in_order(args: &[&str], expected: &[&str]) {
        let mut position = 0;
        for token in expected {
            let Some(found) = args[position..].iter().position(|arg| arg == token) else {
                panic!("missing {token:?} after position {position} in {args:?}");
            };
            position += found + 1;
        }
    }

    #[test]
    fn real_ffmpeg_encodes_new_video_targets() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("new video target test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-new-video-targets-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let ffprobe = ffprobe_for(&ffmpeg);
        let sample_path = directory.join("sample.mp4");
        generate_25fps_sample(&ffmpeg, &sample_path);
        let sample = std::fs::read(&sample_path).unwrap();
        let cases: [(OutputFormat, &[&str]); 30] = [
            (OutputFormat::Wmv, &["msmpeg4v3", "wmav2"]),
            (OutputFormat::Asf, &["msmpeg4v3", "wmav2"]),
            (OutputFormat::Flv, &["flv1", "mp3"]),
            (OutputFormat::Mpg, &["mpeg1video", "mp2"]),
            (OutputFormat::Ts, &["mpeg2video", "mp2"]),
            (OutputFormat::Ogv, &["theora", "vorbis"]),
            (OutputFormat::ThreeGp, &["h263", "aac"]),
            (OutputFormat::ThreeG2, &["h263", "aac"]),
            (OutputFormat::Hevc, &["hevc"]),
            (OutputFormat::H264, &["h264"]),
            (OutputFormat::M4v, &["mpeg4"]),
            (OutputFormat::Vob, &["mpeg2video", "mp2"]),
            (OutputFormat::Mxf, &["mpeg2video", "pcm_s16le"]),
            (OutputFormat::Wtv, &["mpeg2video", "ac3"]),
            (OutputFormat::F4v, &["h264", "aac"]),
            (OutputFormat::Dv, &["dvvideo", "pcm_s16le"]),
            (OutputFormat::Mjpg, &["mjpeg"]),
            (OutputFormat::Mpeg2Video, &["mpeg2video"]),
            (OutputFormat::Dirac, &["dirac"]),
            (OutputFormat::Dnxhd, &["dnxhd"]),
            (OutputFormat::H261, &["h261"]),
            (OutputFormat::H263, &["h263"]),
            (OutputFormat::Nut, &["mpeg4", "vorbis"]),
            (OutputFormat::Rm, &["rv10", "ac3"]),
            (OutputFormat::Roq, &["roq", "roq_dpcm"]),
            (OutputFormat::Swf, &["flv1", "mp3"]),
            (OutputFormat::Yuv4MpegPipe, &["rawvideo"]),
            (OutputFormat::Gxf, &["mpeg2video", "pcm_s16le"]),
            (OutputFormat::MxfD10, &["mpeg2video", "pcm_s16le"]),
            (OutputFormat::Amv, &["amv", "adpcm_ima_amv"]),
        ];
        for (target, codecs) in cases {
            let converted = convert_bytes_with_video_config(
                "sample.mp4",
                &sample,
                target,
                ConversionOptions::default(),
                &config,
            )
            .unwrap_or_else(|error| panic!("{target:?} failed: {error}"));
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("sample.{}", target.extension()))
            );
            assert!(!converted[0].bytes.is_empty(), "{target:?}");
            let output_path = directory.join(format!("out.{}", target.extension()));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success(),
                "{target:?} does not decode: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            if let Some(ffprobe) = ffprobe.as_ref() {
                let probe = ffprobe_streams(ffprobe, &output_path);
                for codec in codecs {
                    assert!(
                        probe.contains(&format!("codec_name={codec}")),
                        "{target:?}: expected {codec} in {probe}"
                    );
                }
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_handles_video_targets_without_a_stock_encoder() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("video target encoder availability test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-missing-video-encoders-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let sample_path = directory.join("sample.mp4");
        generate_25fps_sample(&ffmpeg, &sample_path);
        let sample = std::fs::read(&sample_path).unwrap();
        let cases: [(OutputFormat, &str, &str); 6] = [
            (OutputFormat::Vc1, "vc1", "vc1"),
            (OutputFormat::Vvc, "libvvenc", "vvc"),
            (OutputFormat::Avs2, "avs2", "avs2"),
            (OutputFormat::Avs3, "avs3", "avs3"),
            (OutputFormat::CavsVideo, "cavs", "cavsvideo"),
            (OutputFormat::Evc, "evc", "evc"),
        ];
        for (target, encoder, muxer) in cases {
            let available =
                ffmpeg_has(&ffmpeg, "encoders", encoder) && ffmpeg_has(&ffmpeg, "muxers", muxer);
            let result = convert_bytes_with_video_config(
                "sample.mp4",
                &sample,
                target,
                ConversionOptions::default(),
                &config,
            );
            if available {
                let converted = result.unwrap_or_else(|error| panic!("{target:?} failed: {error}"));
                assert!(!converted[0].bytes.is_empty(), "{target:?}");
            } else {
                match result {
                    Err(ConvertError::FfmpegFailed { stderr, .. }) => {
                        assert!(!stderr.is_empty(), "{target:?} failed without a diagnostic");
                    }
                    other => {
                        panic!("{target:?} should report the missing {encoder}/{muxer}: {other:?}")
                    }
                }
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn new_video_inputs_route_through_the_ffmpeg_video_path() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory = std::env::temp_dir().join(format!(
            "convert2it-new-video-inputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let prepared = directory.join("prepared.mp4");
        std::fs::write(&prepared, b"\x00\x00\x00\x18ftypmp42").unwrap();
        let mut env = EnvVars::new();
        env.set("STUB_LOG", &log)
            .set("STUB_OUTPUT", &prepared)
            .remove("STUB_EXIT")
            .remove("STUB_EMPTY");
        let inputs = [
            "h264",
            "dv",
            "mjpg",
            "mj2",
            "vc1",
            "vvc",
            "avs2",
            "avs3",
            "cavsvideo",
            "dirac",
            "dnxhd",
            "evc",
            "h261",
            "h263",
            "nut",
            "nsv",
            "rm",
            "roq",
            "rpl",
            "swf",
            "yuv4mpegpipe",
            "gxf",
            "mpegvideo",
            "mpegtsraw",
        ];
        for extension in inputs {
            let converted = convert_bytes_with_video_config(
                &format!("clip.{extension}"),
                b"not-a-real-video",
                OutputFormat::Mp4,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap_or_else(|error| panic!("{extension}: {error}"));
            assert_eq!(converted[0].name, PathBuf::from("clip.mp4"));
            let log_text = std::fs::read_to_string(&log).unwrap();
            let args: Vec<&str> = log_text.lines().collect();
            let input_index = args.iter().position(|arg| *arg == "-i").unwrap();
            assert!(
                args[input_index + 1].ends_with(&format!(".{extension}")),
                "{extension}: {args:?}"
            );
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_reads_new_video_inputs() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("new video input test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-new-video-inputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let sample_path = directory.join("sample.mp4");
        generate_25fps_sample(&ffmpeg, &sample_path);
        let fixtures: [(&str, &[&str]); 15] = [
            ("h264", &["-c:v", "libx264", "-an", "-f", "h264"]),
            (
                "dv",
                &[
                    "-c:v",
                    "dvvideo",
                    "-c:a",
                    "pcm_s16le",
                    "-vf",
                    "scale=720:576",
                    "-r",
                    "25",
                    "-pix_fmt",
                    "yuv420p",
                    "-ac",
                    "2",
                    "-ar",
                    "48000",
                    "-f",
                    "dv",
                ],
            ),
            ("mjpg", &["-c:v", "mjpeg", "-an", "-f", "mjpeg"]),
            ("dirac", &["-c:v", "vc2", "-an", "-f", "dirac"]),
            (
                "dnxhd",
                &[
                    "-c:v",
                    "dnxhd",
                    "-b:v",
                    "90M",
                    "-vf",
                    "scale=1280:720",
                    "-r",
                    "25",
                    "-an",
                    "-f",
                    "dnxhd",
                ],
            ),
            (
                "h261",
                &["-c:v", "h261", "-vf", "scale=352:288", "-an", "-f", "h261"],
            ),
            (
                "h263",
                &["-c:v", "h263", "-vf", "scale=352:288", "-an", "-f", "h263"],
            ),
            ("nut", &["-c:v", "mpeg4", "-c:a", "libvorbis", "-f", "nut"]),
            ("rm", &["-c:v", "rv10", "-c:a", "ac3", "-f", "rm"]),
            (
                "roq",
                &[
                    "-c:v",
                    "roqvideo",
                    "-c:a",
                    "roq_dpcm",
                    "-ar",
                    "22050",
                    "-vf",
                    "scale=256:256",
                    "-f",
                    "roq",
                ],
            ),
            ("swf", &["-c:v", "flv", "-c:a", "libmp3lame", "-f", "swf"]),
            (
                "yuv4mpegpipe",
                &["-pix_fmt", "yuv420p", "-an", "-f", "yuv4mpegpipe"],
            ),
            (
                "gxf",
                &[
                    "-c:v",
                    "mpeg2video",
                    "-c:a",
                    "pcm_s16le",
                    "-vf",
                    "scale=720:576",
                    "-r",
                    "25",
                    "-ar",
                    "48000",
                    "-ac",
                    "1",
                    "-f",
                    "gxf",
                ],
            ),
            (
                "mpegvideo",
                &["-c:v", "mpeg2video", "-an", "-f", "mpeg2video"],
            ),
            (
                "mpegtsraw",
                &["-c:v", "mpeg2video", "-c:a", "mp2", "-f", "mpegts"],
            ),
        ];
        for (extension, args) in fixtures {
            let path = directory.join(format!("clip.{extension}"));
            let output = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&sample_path)
                .args(args)
                .arg(&path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "ffmpeg could not make a {extension} fixture: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let input = std::fs::read(&path).unwrap();
            let name = format!("clip.{extension}");
            let converted = convert_bytes_with_video_config(
                &name,
                &input,
                OutputFormat::Mp4,
                ConversionOptions::default(),
                &config,
            )
            .unwrap_or_else(|error| panic!("{name} -> mp4 failed: {error}"));
            assert_eq!(converted[0].name, PathBuf::from("clip.mp4"));
            assert_eq!(converted[0].bytes.get(4..8), Some(b"ftyp".as_slice()));
            let output_path = directory.join(format!("out-{extension}.mp4"));
            std::fs::write(&output_path, &converted[0].bytes).unwrap();
            let decoded = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(&output_path)
                .args(["-f", "null", "-"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success(),
                "{name} -> mp4 does not decode: {}",
                String::from_utf8_lossy(&decoded.stderr)
            );
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn new_video_targets_pass_the_expected_codec_and_muxer_args() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory = std::env::temp_dir().join(format!(
            "convert2it-new-video-target-args-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let prepared = directory.join("prepared.bin");
        let input = video_testdata("sample-vp9-opus.mp4");
        let cases: [(OutputFormat, &[&str]); 36] = [
            (
                OutputFormat::Wmv,
                &[
                    "-c:v",
                    "msmpeg4v3",
                    "-b:v",
                    "15M",
                    "-c:a",
                    "wmav2",
                    "-b:a",
                    "192k",
                    "-f",
                    "asf",
                ],
            ),
            (
                OutputFormat::Flv,
                &["-c:v", "flv", "-c:a", "libmp3lame", "-f", "flv"],
            ),
            (
                OutputFormat::Mpg,
                &["-c:v", "mpeg1video", "-c:a", "mp2", "-f", "mpeg"],
            ),
            (
                OutputFormat::Ts,
                &["-c:v", "mpeg2video", "-c:a", "mp2", "-f", "mpegts"],
            ),
            (
                OutputFormat::Ogv,
                &["-c:v", "libtheora", "-c:a", "libvorbis", "-f", "ogv"],
            ),
            (
                OutputFormat::ThreeGp,
                &["-c:v", "h263", "-c:a", "aac", "-f", "3gp"],
            ),
            (
                OutputFormat::ThreeG2,
                &["-c:v", "h263", "-c:a", "aac", "-f", "3g2"],
            ),
            (
                OutputFormat::Hevc,
                &["-an", "-c:v", "libx265", "-f", "hevc"],
            ),
            (
                OutputFormat::H264,
                &["-an", "-c:v", "libx264", "-f", "h264"],
            ),
            (OutputFormat::M4v, &["-an", "-c:v", "mpeg4", "-f", "m4v"]),
            (
                OutputFormat::Vob,
                &["-c:v", "mpeg2video", "-c:a", "mp2", "-f", "vob"],
            ),
            (
                OutputFormat::Mxf,
                &[
                    "-c:v",
                    "mpeg2video",
                    "-c:a",
                    "pcm_s16le",
                    "-ar",
                    "48000",
                    "-f",
                    "mxf",
                ],
            ),
            (
                OutputFormat::Asf,
                &[
                    "-c:v",
                    "msmpeg4v3",
                    "-b:v",
                    "15M",
                    "-c:a",
                    "wmav2",
                    "-b:a",
                    "192k",
                    "-f",
                    "asf",
                ],
            ),
            (
                OutputFormat::Wtv,
                &["-c:v", "mpeg2video", "-c:a", "ac3", "-f", "wtv"],
            ),
            (
                OutputFormat::F4v,
                &["-c:v", "libx264", "-c:a", "aac", "-f", "f4v"],
            ),
            (
                OutputFormat::Dv,
                &[
                    "-c:v",
                    "dvvideo",
                    "-c:a",
                    "pcm_s16le",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-f",
                    "dv",
                ],
            ),
            (OutputFormat::Mjpg, &["-an", "-c:v", "mjpeg", "-f", "mjpeg"]),
            (
                OutputFormat::Mpeg2Video,
                &["-an", "-c:v", "mpeg2video", "-f", "mpeg2video"],
            ),
            (OutputFormat::Vc1, &["-an", "-c:v", "vc1", "-f", "vc1"]),
            (OutputFormat::Vvc, &["-an", "-c:v", "libvvenc", "-f", "vvc"]),
            (OutputFormat::Avs2, &["-an", "-c:v", "avs2", "-f", "avs2"]),
            (OutputFormat::Avs3, &["-an", "-c:v", "avs3", "-f", "avs3"]),
            (
                OutputFormat::CavsVideo,
                &["-an", "-c:v", "cavs", "-f", "cavsvideo"],
            ),
            (OutputFormat::Dirac, &["-an", "-c:v", "vc2", "-f", "dirac"]),
            (
                OutputFormat::Dnxhd,
                &["-an", "-c:v", "dnxhd", "-b:v", "90M", "-f", "dnxhd"],
            ),
            (OutputFormat::Evc, &["-an", "-c:v", "evc", "-f", "evc"]),
            (OutputFormat::H261, &["-an", "-c:v", "h261", "-f", "h261"]),
            (OutputFormat::H263, &["-an", "-c:v", "h263", "-f", "h263"]),
            (
                OutputFormat::Nut,
                &["-c:v", "mpeg4", "-c:a", "libvorbis", "-f", "nut"],
            ),
            (
                OutputFormat::Rm,
                &["-c:v", "rv10", "-c:a", "ac3", "-f", "rm"],
            ),
            (
                OutputFormat::Roq,
                &[
                    "-c:v", "roqvideo", "-c:a", "roq_dpcm", "-ar", "22050", "-f", "roq",
                ],
            ),
            (
                OutputFormat::Swf,
                &["-c:v", "flv", "-c:a", "libmp3lame", "-f", "swf"],
            ),
            (
                OutputFormat::Yuv4MpegPipe,
                &["-an", "-c:v", "wrapped_avframe", "-f", "yuv4mpegpipe"],
            ),
            (
                OutputFormat::Gxf,
                &[
                    "-c:v",
                    "mpeg2video",
                    "-c:a",
                    "pcm_s16le",
                    "-ar",
                    "48000",
                    "-ac",
                    "1",
                    "-f",
                    "gxf",
                ],
            ),
            (
                OutputFormat::MxfD10,
                &[
                    "-c:v",
                    "mpeg2video",
                    "-b:v",
                    "50M",
                    "-c:a",
                    "pcm_s16le",
                    "-ar",
                    "48000",
                    "-ac",
                    "2",
                    "-f",
                    "mxf_d10",
                ],
            ),
            (
                OutputFormat::Amv,
                &[
                    "-c:v",
                    "amv",
                    "-c:a",
                    "adpcm_ima_amv",
                    "-ar",
                    "22050",
                    "-ac",
                    "1",
                    "-block_size",
                    "882",
                    "-f",
                    "amv",
                ],
            ),
        ];
        for (target, expected) in cases {
            std::fs::write(&prepared, minimal_video_output(target)).unwrap();
            let mut env = EnvVars::new();
            env.set("STUB_LOG", &log)
                .set("STUB_OUTPUT", &prepared)
                .remove("STUB_EXIT")
                .remove("STUB_EMPTY");
            let converted = convert_bytes_with_video_config(
                "sample.mp4",
                &input,
                target,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap_or_else(|error| panic!("{target:?}: {error}"));
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("sample.{}", target.extension()))
            );
            let log_text = std::fs::read_to_string(&log).unwrap();
            let args: Vec<&str> = log_text.lines().collect();
            assert_args_in_order(&args, expected);
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
    #[test]
    fn new_ffmpeg_output_targets_pass_the_expected_muxer_and_codec_args() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory = std::env::temp_dir().join(format!(
            "convert2it-new-ffmpeg-output-args-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let prepared = directory.join("prepared.bin");
        let cases: [(&str, &[u8], OutputFormat, &[&str]); 16] = [
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Alp),
                &[
                    "-map", "0:a:0", "-vn", "-ar", "22050", "-ac", "1", "-f", "alp",
                ],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Daud),
                &[
                    "-map", "0:a:0", "-vn", "-ar", "96000", "-ac", "6", "-f", "daud",
                ],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Gsm),
                &[
                    "-map", "0:a:0", "-vn", "-c:a", "libgsm", "-ar", "8000", "-ac", "1", "-f",
                    "gsm",
                ],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Tco),
                &[
                    "-map", "0:a:0", "-vn", "-c:a", "g723_1", "-ar", "8000", "-ac", "1", "-f",
                    "g723_1",
                ],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Dts),
                &["-map", "0:a:0", "-vn", "-strict", "-2", "-f", "dts"],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Qta),
                &["-map", "0:a:0", "-vn", "-f", "mov"],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::S16le),
                &["-map", "0:a:0", "-vn", "-f", "s16le"],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Oga),
                &["-map", "0:a:0", "-vn", "-f", "oga"],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Spx),
                &["-map", "0:a:0", "-vn", "-f", "spx"],
            ),
            (
                "sample.wav",
                b"audio",
                OutputFormat::Ffmpeg(FfmpegFormat::Latm),
                &["-map", "0:a:0", "-vn", "-f", "latm"],
            ),
            (
                "sample.mp4",
                b"video",
                OutputFormat::Ffmpeg(FfmpegFormat::A64),
                &["-map", "0:v?", "-an", "-f", "a64"],
            ),
            (
                "sample.mp4",
                b"video",
                OutputFormat::Ffmpeg(FfmpegFormat::Filmstrip),
                &["-map", "0:v?", "-an", "-pix_fmt", "rgba", "-f", "filmstrip"],
            ),
            (
                "sample.mp4",
                b"video",
                OutputFormat::Ffmpeg(FfmpegFormat::Avm2),
                &[
                    "-map", "0:v?", "-map", "0:a?", "-pix_fmt", "yuv420p", "-f", "avm2",
                ],
            ),
            (
                "sample.mp4",
                b"video",
                OutputFormat::Ffmpeg(FfmpegFormat::Smjpeg),
                &[
                    "-map", "0:v?", "-map", "0:a?", "-pix_fmt", "yuvj420p", "-f", "smjpeg",
                ],
            ),
            (
                "sample.png",
                b"image",
                OutputFormat::Ffmpeg(FfmpegFormat::Fits),
                &["-map", "0:v:0", "-frames:v", "1", "-f", "fits"],
            ),
            (
                "sample.mkv",
                b"video",
                OutputFormat::Ffmpeg(FfmpegFormat::Lrc),
                &["-map", "0:s?", "-f", "lrc"],
            ),
        ];
        for (name, input, target, expected) in cases {
            std::fs::write(&prepared, minimal_video_output(target)).unwrap();
            let mut env = EnvVars::new();
            env.set("STUB_LOG", &log)
                .set("STUB_OUTPUT", &prepared)
                .remove("STUB_EXIT")
                .remove("STUB_EMPTY");
            let converted = convert_bytes_with_video_config(
                name,
                input,
                target,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap_or_else(|error| panic!("{target:?}: {error}"));
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("sample.{}", target.extension()))
            );
            let log_text = std::fs::read_to_string(&log).unwrap();
            let args: Vec<&str> = log_text.lines().collect();
            assert_args_in_order(&args, expected);
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_encodes_new_ffmpeg_output_targets() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("new FFmpeg output target test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-new-ffmpeg-outputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let sample_path = directory.join("sample.mp4");
        generate_25fps_sample(&ffmpeg, &sample_path);
        let sample = std::fs::read(&sample_path).unwrap();
        let audio = video_testdata("metadata-tone.flac");
        let image = video_testdata("metadata-photo.png");
        let srt = directory.join("sample.srt");
        std::fs::write(&srt, "1\n00:00:00,000 --> 00:00:01,000\nHello\n").unwrap();
        let subtitle_path = directory.join("sample-sub.mkv");
        let status = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&sample_path)
            .arg("-i")
            .arg(&srt)
            .args(["-map", "0", "-map", "1", "-c", "copy", "-c:s", "srt"])
            .arg(&subtitle_path)
            .status()
            .unwrap();
        assert!(status.success(), "could not build the subtitle fixture");
        let subtitle = std::fs::read(&subtitle_path).unwrap();
        let must_succeed: &[FfmpegFormat] = &[
            FfmpegFormat::A64,
            FfmpegFormat::Adx,
            FfmpegFormat::Alaw,
            FfmpegFormat::Alp,
            FfmpegFormat::Apm,
            FfmpegFormat::Aptx,
            FfmpegFormat::AptxHd,
            FfmpegFormat::ArgoAsf,
            FfmpegFormat::Ast,
            FfmpegFormat::Avm2,
            FfmpegFormat::Caf,
            FfmpegFormat::Codec2,
            FfmpegFormat::Codec2Raw,
            FfmpegFormat::Dfpwm,
            FfmpegFormat::Dts,
            FfmpegFormat::Eac3,
            FfmpegFormat::F32be,
            FfmpegFormat::F32le,
            FfmpegFormat::F64be,
            FfmpegFormat::F64le,
            FfmpegFormat::FilmCpk,
            FfmpegFormat::Filmstrip,
            FfmpegFormat::Fits,
            FfmpegFormat::G722,
            FfmpegFormat::G726,
            FfmpegFormat::G726le,
            FfmpegFormat::Gsm,
            FfmpegFormat::Ircam,
            FfmpegFormat::Ismv,
            FfmpegFormat::Ivf,
            FfmpegFormat::Kvag,
            FfmpegFormat::Latm,
            FfmpegFormat::Lrc,
            FfmpegFormat::Mlp,
            FfmpegFormat::Mmf,
            FfmpegFormat::Mp2,
            FfmpegFormat::Mulaw,
            FfmpegFormat::Obu,
            FfmpegFormat::Oga,
            FfmpegFormat::Psp,
            FfmpegFormat::Qta,
            FfmpegFormat::Rawvideo,
            FfmpegFormat::Rso,
            FfmpegFormat::S16be,
            FfmpegFormat::S16le,
            FfmpegFormat::S24be,
            FfmpegFormat::S24le,
            FfmpegFormat::S32be,
            FfmpegFormat::S32le,
            FfmpegFormat::S8,
            FfmpegFormat::Sbc,
            FfmpegFormat::Smjpeg,
            FfmpegFormat::Sox,
            FfmpegFormat::Spdif,
            FfmpegFormat::Spx,
            FfmpegFormat::Tco,
            FfmpegFormat::Truehd,
            FfmpegFormat::Tta,
            FfmpegFormat::U16be,
            FfmpegFormat::U16le,
            FfmpegFormat::U24be,
            FfmpegFormat::U24le,
            FfmpegFormat::U32be,
            FfmpegFormat::U32le,
            FfmpegFormat::U8,
            FfmpegFormat::Vidc,
            FfmpegFormat::Voc,
            FfmpegFormat::W64,
            FfmpegFormat::Wsaud,
            FfmpegFormat::Wv,
        ];
        for format in FfmpegFormat::ALL.iter().copied() {
            let target = OutputFormat::Ffmpeg(format);
            let (name, bytes) = match format.spec().kind {
                FfmpegKind::Audio => ("sample.flac", audio.as_slice()),
                FfmpegKind::Image => ("sample.png", image.as_slice()),
                FfmpegKind::Subtitle => ("sample-sub.mkv", subtitle.as_slice()),
                FfmpegKind::Video => ("sample.mp4", sample.as_slice()),
            };
            let result = convert_bytes_with_video_config(
                name,
                bytes,
                target,
                ConversionOptions::default(),
                &config,
            );
            if must_succeed.contains(&format) {
                let converted = result.unwrap_or_else(|error| panic!("{target:?} failed: {error}"));
                let stem = Path::new(name).file_stem().unwrap().to_string_lossy();
                assert_eq!(
                    converted[0].name,
                    PathBuf::from(format!("{stem}.{}", target.extension()))
                );
                assert!(!converted[0].bytes.is_empty(), "{target:?}");
            } else if let Err(error) = result {
                let message = error.to_string();
                assert!(
                    message.contains("ffmpeg")
                        || message.contains("encoder")
                        || message.contains("Invalid argument")
                        || message.contains("Output file")
                        || message.contains("not a suitable")
                        || message.contains("Packet size"),
                    "{target:?} failed without an ffmpeg diagnostic: {message}"
                );
            }
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn module_inputs_force_the_libopenmpt_demuxer() {
        for extension in crate::input_extensions::MODULE_INPUT_EXTENSIONS {
            assert_eq!(
                input_format_args(extension),
                vec!["-f", "libopenmpt"],
                "{extension}"
            );
        }
        assert_eq!(input_format_args("wav"), Vec::<&str>::new());
        assert_eq!(input_format_args("s16le"), vec!["-f", "s16le"]);
    }

    #[test]
    fn module_inputs_route_through_the_ffmpeg_audio_path() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-module-inputs-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let prepared = directory.join("prepared.wav");
        let wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x44\xac\x00\x00\x88\x58\x01\x00\x02\x00\x10\x00data\x00\x00\x00\x00";
        std::fs::write(&prepared, wav).unwrap();
        for extension in crate::input_extensions::MODULE_INPUT_EXTENSIONS {
            let mut env = EnvVars::new();
            env.set("STUB_LOG", &log)
                .set("STUB_OUTPUT", &prepared)
                .remove("STUB_EXIT")
                .remove("STUB_EMPTY");
            let name = format!("song.{extension}");
            let converted = convert_bytes_with_video_config(
                &name,
                b"not-a-real-module",
                OutputFormat::Wav,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(converted[0].bytes, wav, "{name}");
            let log_text = std::fs::read_to_string(&log).unwrap();
            let args: Vec<&str> = log_text.lines().collect();
            assert_args_in_order(&args, &["-f", "libopenmpt"]);
            let input_index = args.iter().position(|arg| *arg == "-i").unwrap();
            assert!(
                args[input_index + 1].ends_with(&format!(".{extension}")),
                "{name}: {args:?}"
            );
            assert_args_in_order(&args, &["-map", "0:a:0", "-vn"]);
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_decodes_module_music_to_audio_targets() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_with_libopenmpt_for_real_test("module music test") else {
            return;
        };
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let module = video_testdata("sample.mod");
        for target in [
            OutputFormat::Wav,
            OutputFormat::Mp3,
            OutputFormat::Flac,
            OutputFormat::Ogg,
            OutputFormat::Opus,
        ] {
            let converted = convert_bytes_with_video_config(
                "sample.mod",
                &module,
                target,
                ConversionOptions::default(),
                &config,
            )
            .unwrap_or_else(|error| panic!("sample.mod -> {target:?}: {error}"));
            let bytes = &converted[0].bytes;
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("sample.{}", target.extension())),
                "{target:?}"
            );
            assert!(bytes.len() > 100, "{target:?} output was empty");
            match target {
                OutputFormat::Wav => assert!(bytes.starts_with(b"RIFF")),
                OutputFormat::Mp3 => {
                    assert!(bytes.starts_with(b"ID3") || bytes[0] == 0xFF, "mp3")
                }
                OutputFormat::Flac => assert!(bytes.starts_with(b"fLaC")),
                OutputFormat::Ogg | OutputFormat::Opus => assert!(bytes.starts_with(b"OggS")),
                _ => unreachable!(),
            }
        }
        let wav = convert_bytes_with_video_config(
            "sample.mod",
            &module,
            OutputFormat::Wav,
            ConversionOptions::default(),
            &config,
        )
        .unwrap();
        let audio = crate::audio::decode_audio(&wav[0].bytes, "wav", None).unwrap();
        assert_eq!(audio.sample_rate, 48_000);
        assert_eq!(audio.channels, 2);
        assert!(
            audio.samples.iter().any(|sample| sample.abs() > 0.01),
            "the rendered module was silent"
        );

        // Every module extension is forced through the libopenmpt demuxer,
        // including ones the probe would not know by extension alone.
        for extension in ["xm", "s3m", "it", "mdl", "mus", "xpk"] {
            let converted = convert_bytes_with_video_config(
                &format!("song.{extension}"),
                &module,
                OutputFormat::Wav,
                ConversionOptions::default(),
                &config,
            )
            .unwrap_or_else(|error| panic!("song.{extension} -> wav: {error}"));
            assert!(converted[0].bytes.starts_with(b"RIFF"), "{extension}");
        }

        // The GUI directory conversion streams audio through
        // `convert_audio_file_to_writer`, which delegates modules to ffmpeg.
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-module-stream-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("sample.mod");
        std::fs::write(&path, &module).unwrap();
        let mut output = std::io::Cursor::new(Vec::new());
        crate::streaming::convert_audio_file_to_writer(
            &path,
            "sample.mod",
            OutputFormat::Wav,
            ConversionOptions::default(),
            &mut output,
        )
        .unwrap();
        let streamed = output.into_inner();
        assert!(streamed.starts_with(b"RIFF"));
        let audio = crate::audio::decode_audio(&streamed, "wav", None).unwrap();
        assert!(audio.samples.iter().any(|sample| sample.abs() > 0.01));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_reads_new_ffmpeg_inputs() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("new FFmpeg input test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-real-new-ffmpeg-inputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let config = VideoToolConfig::with_ffmpeg(&ffmpeg);
        let audio_source = directory.join("source.wav");
        let status = std::process::Command::new(&ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=1",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&audio_source)
            .status()
            .unwrap();
        assert!(status.success(), "could not build the audio source");
        let video_source = directory.join("source.mp4");
        generate_25fps_sample(&ffmpeg, &video_source);
        let audio_cases: [(&str, &[&str]); 24] = [
            ("s16le", &["-c:a", "pcm_s16le", "-f", "s16le"]),
            ("s16be", &["-c:a", "pcm_s16be", "-f", "s16be"]),
            ("s24le", &["-c:a", "pcm_s24le", "-f", "s24le"]),
            ("f32le", &["-c:a", "pcm_f32le", "-f", "f32le"]),
            ("alaw", &["-c:a", "pcm_alaw", "-f", "alaw"]),
            ("mulaw", &["-c:a", "pcm_mulaw", "-f", "mulaw"]),
            ("adx", &["-f", "adx"]),
            ("au", &["-f", "au"]),
            ("w64", &["-f", "w64"]),
            ("caf", &["-f", "caf"]),
            ("g722", &["-f", "g722"]),
            ("g726", &["-ar", "8000", "-ac", "1", "-f", "g726"]),
            (
                "gsm",
                &["-c:a", "libgsm", "-ar", "8000", "-ac", "1", "-f", "gsm"],
            ),
            (
                "tco",
                &["-c:a", "g723_1", "-ar", "8000", "-ac", "1", "-f", "g723_1"],
            ),
            ("alp", &["-ar", "22050", "-ac", "1", "-f", "alp"]),
            ("apm", &["-f", "apm"]),
            ("aptx", &["-f", "aptx"]),
            ("codec2", &["-f", "codec2"]),
            ("dfpwm", &["-f", "dfpwm"]),
            ("sbc", &["-f", "sbc"]),
            ("vidc", &["-f", "vidc"]),
            ("rso", &["-f", "rso"]),
            ("kvag", &["-f", "kvag"]),
            ("mmf", &["-f", "mmf"]),
        ];
        for (extension, args) in audio_cases {
            let path = directory.join(format!("sample.{extension}"));
            let status = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&audio_source)
                .args(["-vn", "-map", "0:a:0"])
                .args(args)
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success(), "could not build {extension} fixture");
            let bytes = std::fs::read(&path).unwrap();
            let converted = convert_bytes_with_video_config(
                &format!("sample.{extension}"),
                &bytes,
                OutputFormat::Wav,
                ConversionOptions::default(),
                &config,
            )
            .unwrap_or_else(|error| panic!("{extension} -> wav failed: {error}"));
            assert_eq!(converted[0].name, PathBuf::from("sample.wav"));
            assert!(!converted[0].bytes.is_empty(), "{extension}");
        }
        let video_cases: [(&str, &[&str]); 6] = [
            ("ivf", &["-c:v", "libvpx", "-an", "-f", "ivf"]),
            (
                "obu",
                &["-c:v", "libaom-av1", "-cpu-used", "8", "-an", "-f", "obu"],
            ),
            ("film_cpk", &["-c:v", "cinepak", "-f", "film_cpk"]),
            (
                "filmstrip",
                &[
                    "-c:v",
                    "rawvideo",
                    "-pix_fmt",
                    "rgba",
                    "-an",
                    "-f",
                    "filmstrip",
                ],
            ),
            (
                "smjpeg",
                &["-c:v", "mjpeg", "-c:a", "pcm_s16le", "-f", "smjpeg"],
            ),
            ("fits", &["-map", "0:v:0", "-frames:v", "1", "-f", "fits"]),
        ];
        for (extension, args) in video_cases {
            let path = directory.join(format!("sample.{extension}"));
            let status = std::process::Command::new(&ffmpeg)
                .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&video_source)
                .args(args)
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success(), "could not build {extension} fixture");
            let bytes = std::fs::read(&path).unwrap();
            let target = if extension == "fits" {
                OutputFormat::Png
            } else {
                OutputFormat::Mp4
            };
            let converted = convert_bytes_with_video_config(
                &format!("sample.{extension}"),
                &bytes,
                target,
                ConversionOptions::default(),
                &config,
            )
            .unwrap_or_else(|error| panic!("{extension} -> {target:?} failed: {error}"));
            assert!(!converted[0].bytes.is_empty(), "{extension}");
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn new_ffmpeg_inputs_route_through_the_ffmpeg_path() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory = std::env::temp_dir().join(format!(
            "convert2it-new-ffmpeg-inputs-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let log = directory.join("args.log");
        let prepared = directory.join("prepared.bin");
        let png = directory.join("thumb.png");
        std::fs::write(&png, png_fixture()).unwrap();
        let cases: [(&str, OutputFormat, &[&str]); 4] = [
            ("clip.s16le", OutputFormat::Wav, &["-f", "s16le"]),
            ("clip.adx", OutputFormat::Wav, &["-f", "adx"]),
            ("clip.film_cpk", OutputFormat::Mp4, &["-f", "film_cpk"]),
            ("clip.fits", OutputFormat::Png, &["-f", "fits"]),
        ];
        for (name, target, expected) in cases {
            let output = match target {
                OutputFormat::Wav => b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x44\xac\x00\x00\x88\x58\x01\x00\x02\x00\x10\x00data\x00\x00\x00\x00".to_vec(),
                OutputFormat::Mp4 => b"\0\0\0\x18ftypstub".to_vec(),
                _ => minimal_video_output(target),
            };
            std::fs::write(&prepared, output).unwrap();
            let mut env = EnvVars::new();
            env.set("STUB_LOG", &log)
                .set("STUB_OUTPUT", &prepared)
                .set("STUB_PNG", &png)
                .remove("STUB_EXIT")
                .remove("STUB_EMPTY");
            let converted = convert_bytes_with_video_config(
                name,
                b"not-a-real-media-file",
                target,
                ConversionOptions::default(),
                &VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            )
            .unwrap_or_else(|error| panic!("{name}: {error}"));
            assert!(!converted[0].bytes.is_empty());
            let log_text = std::fs::read_to_string(&log).unwrap();
            let args: Vec<&str> = log_text.lines().collect();
            assert_args_in_order(&args, expected);
            let input_index = args.iter().position(|arg| *arg == "-i").unwrap();
            assert!(
                args[input_index + 1].ends_with(&format!(".{}", name.rsplit('.').next().unwrap())),
                "{name}: {args:?}"
            );
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }
}

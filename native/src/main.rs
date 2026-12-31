// SPDX-License-Identifier: GPL-2.0-or-later

mod cli;
#[cfg(windows)]
mod windows_console;

use std::{
    cell::RefCell,
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
    time::Duration,
};

use convert_to_it_native::{
    audio_container_path, audio_container_setting_applies, audio_output_name,
    audio_tracks_from_path, convert_audio_file_to_writer_with_cancel, convert_batch_with_options,
    convert_bytes_with_video_control,
    icons::{self, FormatIcon},
    input_format,
    input_format::InputFormat,
    planned_output_count, supported_input_extensions, AudioBitDepth, AudioChannels,
    AudioContainerCodec, AudioContainerPath, AudioTrackInfo, ConversionOptions, ConvertError,
    FfmpegFormat, FfmpegKind, Mp3Bitrate, OutputFormat, PdfImageFit, PdfOrientation, PdfPageSize,
    TracePreset, VideoControl, VideoProgress, VideoToolConfig,
};
use eframe::egui::{self, Align, Color32, FontId, Layout, RichText, Stroke, Vec2};
use input_format::{common_format, detect};
use rfd::FileDialog;
use serde::{Deserialize, Serialize};

const BG: Color32 = Color32::from_rgb(25, 25, 25);
const CARD: Color32 = Color32::from_rgb(32, 32, 32);
const SOFT: Color32 = Color32::from_rgb(37, 37, 37);
const BORDER: Color32 = Color32::from_rgb(55, 55, 55);
const PRIMARY: Color32 = Color32::from_rgb(35, 131, 226);
const TEXT: Color32 = Color32::from_rgb(209, 209, 209);
// Secondary text. 154 keeps body-size text at 5.45:1 on `SOFT` and 5.79:1 on
// `CARD`; 128 was 3.88:1, under the 4.5:1 that small text needs.
const MUTED: Color32 = Color32::from_rgb(154, 154, 154);
const FOOTER_TEXT: Color32 = Color32::from_rgb(94, 94, 94);
const GREEN: Color32 = Color32::from_rgb(83, 190, 132);
const RED: Color32 = Color32::from_rgb(235, 93, 93);
// One hover treatment for every control: the same background, border and text
// change the theme gives a standard button. `BORDER_HOVER` is the website's
// `--border-secondary` for the non-clickable file chip, and `PRIMARY_HOVER` is
// the site's primary button at 90% opacity over the page background.
const HOVER_BG: Color32 = Color32::from_rgb(49, 49, 49);
const BORDER_HOVER: Color32 = Color32::from_rgb(77, 77, 77);
const PRIMARY_HOVER: Color32 = Color32::from_rgb(34, 120, 206);
const ACTION_BAR_HEIGHT: f32 = 70.0;
const FORMAT_LIST_SCROLLBAR_GUTTER: f32 = 15.0;
const FORMAT_CARD_MIN_WIDTH: f32 = 200.0;
const FORMAT_GRID_GAP: f32 = 8.0;
const FORMAT_GRID_HEADING_GAP: f32 = 10.0;
const DEFAULT_WINDOW_SIZE: [f32; 2] = [767.0, 675.0];
const MIN_WINDOW_SIZE: [f32; 2] = [600.0, 600.0];
const HOME_CARD_HEIGHT: f32 = 354.36;
const HOME_FOOTER_HEIGHT: f32 = 27.78;
const APP_ID: &str = "Convert to it!";
const SETTINGS_KEY: &str = "convert-to-it/settings";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct PersistedSettings {
    output_directory: Option<PathBuf>,
    target: Option<OutputFormat>,
    conversion_options: ConversionOptions,
}

fn main() -> std::process::ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if dispatch_is_cli(&args) {
        return cli::main();
    }
    #[cfg(windows)]
    if !windows_console::prepare_gui() {
        return std::process::ExitCode::SUCCESS;
    }
    run_gui()
}

fn dispatch_is_cli(args: &[std::ffi::OsString]) -> bool {
    !args.is_empty()
}

fn run_gui() -> std::process::ExitCode {
    let options = native_options(persistence_path());
    let result = eframe::run_native(
        APP_ID,
        options,
        Box::new(|creation_context| {
            apply_theme(&creation_context.egui_ctx);
            Ok(Box::new(ConvertApp::from_storage(creation_context.storage)))
        }),
    );
    if let Err(error) = &result {
        rfd::MessageDialog::new()
            .set_title("Convert to it! couldn't start")
            .set_description(error.to_string())
            .set_level(rfd::MessageLevel::Error)
            .show();
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn native_options(persistence_path: Option<PathBuf>) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(DEFAULT_WINDOW_SIZE)
            .with_min_inner_size(MIN_WINDOW_SIZE),
        persistence_path,
        persist_window: false,
        window_builder: Some(Box::new(|mut viewport| {
            viewport.position = None;
            viewport
                .with_inner_size(DEFAULT_WINDOW_SIZE)
                .with_min_inner_size(MIN_WINDOW_SIZE)
                .with_maximized(false)
                .with_fullscreen(false)
        })),
        ..Default::default()
    }
}

fn persistence_path() -> Option<PathBuf> {
    persistence_path_in(&eframe::storage_dir(APP_ID)?)
}

fn persistence_path_in(directory: &Path) -> Option<PathBuf> {
    fs::create_dir_all(directory).ok()?;
    Some(directory.join("app.ron"))
}

fn default_output_directory() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    if let Some(home) = home {
        let downloads = PathBuf::from(home).join("Downloads");
        if downloads.is_dir() {
            return Some(downloads);
        }
    }
    std::env::current_dir().ok()
}

fn apply_theme(context: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = SOFT;
    visuals.faint_bg_color = SOFT;
    visuals.selection.bg_fill = Color32::from_rgb(35, 83, 131);
    visuals.selection.stroke = Stroke::new(1.0_f32, PRIMARY);
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.bg_fill = SOFT;
    visuals.widgets.inactive.weak_bg_fill = SOFT;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.hovered.bg_fill = HOVER_BG;
    visuals.widgets.hovered.weak_bg_fill = HOVER_BG;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    visuals.widgets.hovered.corner_radius = visuals.widgets.inactive.corner_radius;
    visuals.widgets.hovered.expansion = 0.0;
    visuals.widgets.active.bg_fill = Color32::from_rgb(41, 98, 157);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(41, 98, 157);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
    visuals.widgets.active.expansion = 0.0;
    visuals.widgets.open.bg_fill = SOFT;
    visuals.widgets.open.weak_bg_fill = SOFT;
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    visuals.hyperlink_color = PRIMARY;
    visuals.override_text_color = Some(TEXT);
    context.set_visuals(visuals);

    let mut style = (*context.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(14.0, 9.0);
    style.visuals.window_corner_radius = egui::CornerRadius::same(12);
    context.set_style(style);

    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "Inter Variable".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../assets/InterVariable.ttf"
        ))),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter Variable".to_owned());
    fonts.families.insert(
        egui::FontFamily::Name("Inter Variable".into()),
        vec!["Inter Variable".to_owned()],
    );
    context.set_fonts(fonts);
}

fn paint_dashed_border(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    paint_dashed_border_with_radius(painter, rect, color, 12.0);
}

fn paint_dashed_border_with_radius(
    painter: &egui::Painter,
    rect: egui::Rect,
    color: Color32,
    radius: f32,
) {
    let points = rounded_rect_outline(rect, radius);
    let perimeter: f32 = points
        .windows(2)
        .map(|pair| pair[0].distance(pair[1]))
        .sum();
    let dash_count = (perimeter / 10.0).round().max(1.0);
    let dash_length = perimeter / dash_count * 0.6;
    let dash_gap = perimeter / dash_count * 0.4;
    let stroke = Stroke::new(2.0_f32, color);
    let mut drawing_dash = true;
    let mut remaining = dash_length;

    for pair in points.windows(2) {
        let start = pair[0];
        let direction = pair[1] - start;
        let length = direction.length();
        if length == 0.0 {
            continue;
        }

        let direction = direction / length;
        let mut offset = 0.0;
        while offset < length {
            let segment_length = remaining.min(length - offset);
            if drawing_dash {
                painter.line_segment(
                    [
                        start + direction * offset,
                        start + direction * (offset + segment_length),
                    ],
                    stroke,
                );
            }
            offset += segment_length;
            remaining -= segment_length;

            if remaining <= f32::EPSILON {
                drawing_dash = !drawing_dash;
                remaining = if drawing_dash { dash_length } else { dash_gap };
            }
        }
    }
}

fn rounded_rect_outline(rect: egui::Rect, radius: f32) -> Vec<egui::Pos2> {
    let radius = radius.min(rect.width() * 0.5).min(rect.height() * 0.5);
    let corners = [
        (
            egui::pos2(rect.right() - radius, rect.top() + radius),
            -90.0,
            0.0,
        ),
        (
            egui::pos2(rect.right() - radius, rect.bottom() - radius),
            0.0,
            90.0,
        ),
        (
            egui::pos2(rect.left() + radius, rect.bottom() - radius),
            90.0,
            180.0,
        ),
        (
            egui::pos2(rect.left() + radius, rect.top() + radius),
            180.0,
            270.0,
        ),
    ];
    let mut points = vec![egui::pos2(rect.left() + radius, rect.top())];

    for (center, start, end) in corners {
        match (start, end) {
            (-90.0, 0.0) => points.push(egui::pos2(rect.right() - radius, rect.top())),
            (0.0, 90.0) => points.push(egui::pos2(rect.right(), rect.bottom() - radius)),
            (90.0, 180.0) => points.push(egui::pos2(rect.left() + radius, rect.bottom())),
            (180.0, 270.0) => points.push(egui::pos2(rect.left(), rect.top() + radius)),
            _ => {}
        }

        for step in 1..=12 {
            let angle = (start + (end - start) * step as f32 / 12.0).to_radians();
            points.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
        }
    }

    points.push(points[0]);
    points
}

type AudioTrackResponse = (u64, Result<Vec<AudioTrackInfo>, String>);

#[derive(Default)]
struct ConvertApp {
    inputs: Vec<PathBuf>,
    input_formats: Vec<InputFormat>,
    input_format_override: Option<InputFormat>,
    input_format_override_entry: Option<&'static InputFormatEntry>,
    show_input_format_picker: bool,
    input_format_search: String,
    input_format_show_all: bool,
    page: AppPage,
    file_scroll_offset: f32,
    output_directory: Option<PathBuf>,
    target: Option<OutputFormat>,
    conversion_options: ConversionOptions,
    audio_track_choices: Vec<AudioTrackInfo>,
    audio_track_error: Option<String>,
    audio_track_source: Option<PathBuf>,
    audio_track_request: Option<Receiver<AudioTrackResponse>>,
    audio_track_generation: u64,
    audio_tracks_loading: bool,
    search_filter: String,
    selected_category: Option<FormatCategory>,
    status: Option<(String, bool)>,
    conversion_job: Option<ConversionJob>,
    conversion_notice: Option<(String, String, bool)>,
    show_settings: bool,
    show_conversion_settings: bool,
    show_help: bool,
    format_icons: FormatIconTextures,
}

/// Rasterised format icons, kept per pixel size so a frame only pays for an
/// icon once. egui owns the textures; dropping a handle releases one.
#[derive(Default)]
struct FormatIconTextures {
    textures: RefCell<HashMap<(FormatIcon, u32), egui::TextureHandle>>,
}

impl FormatIconTextures {
    fn paint(
        &self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        rect: egui::Rect,
        icon: FormatIcon,
    ) {
        let side = (rect.width() * ctx.pixels_per_point())
            .round()
            .clamp(8.0, 128.0) as u32;
        let mut textures = self.textures.borrow_mut();
        if let Some(texture) = textures.get(&(icon, side)) {
            paint_format_icon_texture(painter, rect, texture);
            return;
        }
        let Some(pixels) = icon.render(side) else {
            return;
        };
        let image =
            egui::ColorImage::from_rgba_premultiplied([side as usize, side as usize], &pixels);
        let texture = ctx.load_texture(
            format!("format-icon/{}/{side}", icon.site_name()),
            image,
            egui::TextureOptions::LINEAR,
        );
        paint_format_icon_texture(painter, rect, &texture);
        textures.insert((icon, side), texture);
    }
}

fn paint_format_icon_texture(
    painter: &egui::Painter,
    rect: egui::Rect,
    texture: &egui::TextureHandle,
) {
    // The website draws these at 94% opacity: `.file-icon svg` in
    // src/ui/components/FileIcon/index.css.
    painter.image(
        texture.id(),
        rect,
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::from_white_alpha(240),
    );
}

enum ConversionEvent {
    Progress {
        completed: usize,
        total: usize,
        message: String,
    },
    Finished(Result<String, String>),
    Cancelled,
}

struct ConversionJob {
    receiver: Receiver<ConversionEvent>,
    cancel: Arc<AtomicBool>,
    completed: usize,
    total: usize,
    message: String,
    source_label: String,
    target_label: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum AppPage {
    #[default]
    Upload,
    Conversion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FormatCategory {
    Image,
    Vector,
    Video,
    Audio,
    Text,
    Data,
    Code,
    Document,
    Spreadsheet,
    Presentation,
    Archive,
    Font,
    Model,
    Database,
}

impl FormatCategory {
    const ALL: [Self; 14] = [
        Self::Image,
        Self::Vector,
        Self::Video,
        Self::Audio,
        Self::Text,
        Self::Data,
        Self::Code,
        Self::Document,
        Self::Spreadsheet,
        Self::Presentation,
        Self::Archive,
        Self::Font,
        Self::Model,
        Self::Database,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Image => "Image",
            Self::Vector => "Vector",
            Self::Video => "Video",
            Self::Audio => "Audio",
            Self::Text => "Text",
            Self::Data => "Data",
            Self::Code => "Code",
            Self::Document => "Document",
            Self::Spreadsheet => "Spreadsheet",
            Self::Presentation => "Presentation",
            Self::Archive => "Archive",
            Self::Font => "Font",
            Self::Model => "3D Model",
            Self::Database => "Database",
        }
    }
}

const CAT_NONE: &[FormatCategory] = &[];
const CAT_IMAGE: &[FormatCategory] = &[FormatCategory::Image];
const CAT_IMAGE_VECTOR: &[FormatCategory] = &[FormatCategory::Image, FormatCategory::Vector];
const CAT_IMAGE_VIDEO: &[FormatCategory] = &[FormatCategory::Image, FormatCategory::Video];
const CAT_VIDEO: &[FormatCategory] = &[FormatCategory::Video];
const CAT_AUDIO: &[FormatCategory] = &[FormatCategory::Audio];
const CAT_IMAGE_AUDIO: &[FormatCategory] = &[FormatCategory::Image, FormatCategory::Audio];
const CAT_TEXT: &[FormatCategory] = &[FormatCategory::Text];
const CAT_DATA: &[FormatCategory] = &[FormatCategory::Data];
const CAT_DATA_DOCUMENT: &[FormatCategory] = &[FormatCategory::Data, FormatCategory::Document];
const CAT_CODE: &[FormatCategory] = &[FormatCategory::Code];
const CAT_DOCUMENT: &[FormatCategory] = &[FormatCategory::Document];
const CAT_IMAGE_DOCUMENT: &[FormatCategory] = &[FormatCategory::Image, FormatCategory::Document];
const CAT_IMAGE_VECTOR_DOCUMENT: &[FormatCategory] = &[
    FormatCategory::Image,
    FormatCategory::Vector,
    FormatCategory::Document,
];
const CAT_TEXT_DOCUMENT: &[FormatCategory] = &[FormatCategory::Text, FormatCategory::Document];
const CAT_DOCUMENT_SPREADSHEET: &[FormatCategory] =
    &[FormatCategory::Document, FormatCategory::Spreadsheet];
const CAT_DOCUMENT_PRESENTATION: &[FormatCategory] =
    &[FormatCategory::Document, FormatCategory::Presentation];
const CAT_SPREADSHEET: &[FormatCategory] = &[FormatCategory::Spreadsheet];
const CAT_PRESENTATION: &[FormatCategory] = &[FormatCategory::Presentation];
const CAT_ARCHIVE: &[FormatCategory] = &[FormatCategory::Archive];
const CAT_VIDEO_ARCHIVE: &[FormatCategory] = &[FormatCategory::Video, FormatCategory::Archive];
const CAT_AUDIO_ARCHIVE: &[FormatCategory] = &[FormatCategory::Audio, FormatCategory::Archive];
const CAT_DATA_ARCHIVE: &[FormatCategory] = &[FormatCategory::Data, FormatCategory::Archive];
const CAT_FONT: &[FormatCategory] = &[FormatCategory::Font];
const CAT_MODEL: &[FormatCategory] = &[FormatCategory::Model];
const CAT_DATABASE: &[FormatCategory] = &[FormatCategory::Database];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InputFormatEntry {
    format: InputFormat,
    format_name: &'static str,
    extension: &'static str,
    description: &'static str,
}

impl InputFormatEntry {
    fn categories(self) -> &'static [FormatCategory] {
        site_format_categories(self.format_name)
    }

    fn matches_search(self, term: &str) -> bool {
        term.is_empty()
            || self.description.to_ascii_lowercase().contains(term)
            || self.extension.to_ascii_lowercase().contains(term)
            || self.format_name.to_ascii_lowercase().contains(term)
    }
}

const INPUT_FORMATS: &[InputFormatEntry] = &[
    InputFormatEntry {
        format: InputFormat::Png,
        format_name: "png",
        extension: "PNG",
        description: "Portable Network Graphics",
    },
    InputFormatEntry {
        format: InputFormat::Png,
        format_name: "cgbi-png",
        extension: "PNG",
        description: "iPhone optimized CgBI PNG",
    },
    InputFormatEntry {
        format: InputFormat::Jpeg,
        format_name: "jpeg",
        extension: "JPG",
        description: "Joint Photographic Experts Group JFIF",
    },
    InputFormatEntry {
        format: InputFormat::Webp,
        format_name: "webp",
        extension: "WEBP",
        description: "WebP",
    },
    InputFormatEntry {
        format: InputFormat::Webp,
        format_name: "webp_anim",
        extension: "WEBP_ANIM",
        description: "Animated WebP",
    },
    InputFormatEntry {
        format: InputFormat::Gif,
        format_name: "gif",
        extension: "GIF",
        description: "CompuServe Graphics Interchange Format (GIF)",
    },
    InputFormatEntry {
        format: InputFormat::Gif,
        format_name: "gif87",
        extension: "GIF87",
        description: "CompuServe Graphics Interchange Format (GIF)",
    },
    InputFormatEntry {
        format: InputFormat::Bmp,
        format_name: "bmp",
        extension: "BMP",
        description: "Microsoft Windows bitmap image",
    },
    InputFormatEntry {
        format: InputFormat::Tiff,
        format_name: "tiff",
        extension: "TIFF",
        description: "Tagged Image File Format",
    },
    InputFormatEntry {
        format: InputFormat::Ico,
        format_name: "ico",
        extension: "ICO",
        description: "Microsoft Windows ICO",
    },
    InputFormatEntry {
        format: InputFormat::Pnm,
        format_name: "pam",
        extension: "PAM",
        description: "Common 2-dimensional bitmap format",
    },
    InputFormatEntry {
        format: InputFormat::Pnm,
        format_name: "pbm",
        extension: "PBM",
        description: "Portable bitmap format (black and white)",
    },
    InputFormatEntry {
        format: InputFormat::Pnm,
        format_name: "pgm",
        extension: "PGM",
        description: "Portable graymap format (gray scale)",
    },
    InputFormatEntry {
        format: InputFormat::Pnm,
        format_name: "pnm",
        extension: "PNM",
        description: "Portable anymap",
    },
    InputFormatEntry {
        format: InputFormat::Pnm,
        format_name: "ppm",
        extension: "PPM",
        description: "Portable pixmap format (color)",
    },
    InputFormatEntry {
        format: InputFormat::Pnm,
        format_name: "ppm",
        extension: "PPM",
        description: "Disorder Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Tga,
        format_name: "tga",
        extension: "TGA",
        description: "Truevision Targa image",
    },
    InputFormatEntry {
        format: InputFormat::Qoi,
        format_name: "qoi",
        extension: "QOI",
        description: "Quite OK Image",
    },
    InputFormatEntry {
        format: InputFormat::Hdr,
        format_name: "hdr_unknown",
        extension: "HDR",
        description: "Radiance HDR image",
    },
    InputFormatEntry {
        format: InputFormat::Farbfeld,
        format_name: "ff_unknown",
        extension: "FF",
        description: "Farbfeld image",
    },
    InputFormatEntry {
        format: InputFormat::Dds,
        format_name: "dds",
        extension: "DDS",
        description: "Microsoft DirectDraw Surface",
    },
    InputFormatEntry {
        format: InputFormat::Svg,
        format_name: "svg",
        extension: "SVG",
        description: "Scalable Vector Graphics",
    },
    InputFormatEntry {
        format: InputFormat::Svg,
        format_name: "svgz",
        extension: "SVGZ",
        description: "Compressed Scalable Vector Graphics",
    },
    InputFormatEntry {
        format: InputFormat::Avif,
        format_name: "avif",
        extension: "AVIF",
        description: "AV1 Image File Format",
    },
    InputFormatEntry {
        format: InputFormat::Heic,
        format_name: "heic",
        extension: "HEIC",
        description: "High Efficiency Image Format",
    },
    InputFormatEntry {
        format: InputFormat::Heic,
        format_name: "heif",
        extension: "HEIF",
        description: "High Efficiency Image Format",
    },
    InputFormatEntry {
        format: InputFormat::Apng,
        format_name: "apng",
        extension: "APNG",
        description: "Animated Portable Network Graphics",
    },
    InputFormatEntry {
        format: InputFormat::Jxl,
        format_name: "jxl",
        extension: "JXL",
        description: "JPEG XL (ISO/IEC 18181)",
    },
    InputFormatEntry {
        format: InputFormat::Jng,
        format_name: "jng",
        extension: "JNG",
        description: "JPEG Network Graphics",
    },
    InputFormatEntry {
        format: InputFormat::Psd,
        format_name: "psd",
        extension: "PSD",
        description: "Adobe Photoshop bitmap",
    },
    InputFormatEntry {
        format: InputFormat::Rpgmvp,
        format_name: "rpgmvp",
        extension: "RPGMVP",
        description: "RPG Maker MV PNG (RPGMVP)",
    },
    InputFormatEntry {
        format: InputFormat::Text,
        format_name: "text",
        extension: "TXT",
        description: "Plain Text",
    },
    InputFormatEntry {
        format: InputFormat::Text,
        format_name: "UTF-16 LE",
        extension: "TXT",
        description: "Plain Text (UTF-16 LE)",
    },
    InputFormatEntry {
        format: InputFormat::Text,
        format_name: "UTF-16 BE",
        extension: "TXT",
        description: "Plain Text (UTF-16 BE)",
    },
    InputFormatEntry {
        format: InputFormat::Text,
        format_name: "UTF-32 LE",
        extension: "TXT",
        description: "Plain Text (UTF-32 LE)",
    },
    InputFormatEntry {
        format: InputFormat::Text,
        format_name: "UTF-32 BE",
        extension: "TXT",
        description: "Plain Text (UTF-32 BE)",
    },
    InputFormatEntry {
        format: InputFormat::Csv,
        format_name: "csv",
        extension: "CSV",
        description: "Comma Separated Values",
    },
    InputFormatEntry {
        format: InputFormat::Csv,
        format_name: "tsv",
        extension: "TSV",
        description: "TSV table",
    },
    InputFormatEntry {
        format: InputFormat::Json,
        format_name: "csljson",
        extension: "JSON",
        description: "CSL JSON bibliography",
    },
    InputFormatEntry {
        format: InputFormat::Json,
        format_name: "json",
        extension: "JSON",
        description: "JavaScript Object Notation",
    },
    InputFormatEntry {
        format: InputFormat::Xml,
        format_name: "docbook",
        extension: "XML",
        description: "DocBook v4",
    },
    InputFormatEntry {
        format: InputFormat::Xml,
        format_name: "jats",
        extension: "XML",
        description: "JATS XML",
    },
    InputFormatEntry {
        format: InputFormat::Xml,
        format_name: "vectordrawable",
        extension: "XML",
        description: "Android Vector Drawable",
    },
    InputFormatEntry {
        format: InputFormat::Xml,
        format_name: "xml",
        extension: "XML",
        description: "Extensible Markup Language",
    },
    InputFormatEntry {
        format: InputFormat::Yaml,
        format_name: "yaml",
        extension: "YML",
        description: "YAML Ain't Markup Language",
    },
    InputFormatEntry {
        format: InputFormat::Toml,
        format_name: "toml",
        extension: "TOML",
        description: "Tom's Obvious, Minimal Language",
    },
    InputFormatEntry {
        format: InputFormat::Pdf,
        format_name: "pdf",
        extension: "PDF",
        description: "Portable Document Format",
    },
    InputFormatEntry {
        format: InputFormat::Pdf,
        format_name: "pclm",
        extension: "PCLM",
        description: "PCLm raster",
    },
    InputFormatEntry {
        format: InputFormat::Wav,
        format_name: "wav",
        extension: "WAV",
        description: "Waveform Audio File Format",
    },
    InputFormatEntry {
        format: InputFormat::Mp3,
        format_name: "mp3",
        extension: "MP3",
        description: "MP3 Audio",
    },
    InputFormatEntry {
        format: InputFormat::Flac,
        format_name: "flac",
        extension: "FLAC",
        description: "Free Lossless Audio Codec",
    },
    InputFormatEntry {
        format: InputFormat::Ogg,
        format_name: "ogg",
        extension: "OGG",
        description: "Ogg Audio",
    },
    InputFormatEntry {
        format: InputFormat::Opus,
        format_name: "opus",
        extension: "OPUS",
        description: "Ogg Opus",
    },
    InputFormatEntry {
        format: InputFormat::M4a,
        format_name: "m4a",
        extension: "M4A",
        description: "MPEG-4 Audio",
    },
    InputFormatEntry {
        format: InputFormat::M4a,
        format_name: "m4b",
        extension: "M4B",
        description: "MPEG-4 Audiobook",
    },
    InputFormatEntry {
        format: InputFormat::Aac,
        format_name: "aac",
        extension: "AAC",
        description: "raw ADTS AAC (Advanced Audio Coding)",
    },
    InputFormatEntry {
        format: InputFormat::Aiff,
        format_name: "aiff",
        extension: "AIF",
        description: "Audio IFF",
    },
    InputFormatEntry {
        format: InputFormat::Ac3,
        format_name: "ac3",
        extension: "AC3",
        description: "raw AC-3",
    },
    InputFormatEntry {
        format: InputFormat::Ac3,
        format_name: "eac3",
        extension: "EAC3",
        description: "raw E-AC-3",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mpc",
        extension: "MPC",
        description: "Magick Pixel Cache image format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "aa",
        extension: "AA",
        description: "Audible AA format files",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "aax",
        extension: "AAX",
        description: "CRI AAX",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ac4",
        extension: "AC4",
        description: "raw AC-4",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ace",
        extension: "ACE",
        description: "tri-Ace Audio Container",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "acm",
        extension: "ACM",
        description: "Interplay ACM",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "act",
        extension: "ACT",
        description: "ACT Voice file format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "adp",
        extension: "ADP",
        description: "ADP",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "adx",
        extension: "ADX",
        description: "CRI ADX",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "aea",
        extension: "AEA",
        description: "MD STUDIO audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "afc",
        extension: "AFC",
        description: "AFC",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "aix",
        extension: "AIX",
        description: "CRI AIX",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "alaw",
        extension: "ALAW",
        description: "PCM A-law",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "alp",
        extension: "ALP",
        description: "LEGO Racers ALP",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "amr",
        extension: "AMR",
        description: "3GPP AMR",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "amrnb",
        extension: "AMRNB",
        description: "raw AMR-NB",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "amrwb",
        extension: "AMRWB",
        description: "raw AMR-WB",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ape",
        extension: "APE",
        description: "Monkey's Audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "apm",
        extension: "APM",
        description: "Ubisoft Rayman 2 APM",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "aptx",
        extension: "APTX",
        description: "raw aptX (Audio Processing Technology for Bluetooth)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "aptx_hd",
        extension: "APTX_HD",
        description: "raw aptX HD (Audio Processing Technology for Bluetooth)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "argo_asf",
        extension: "ARGO_ASF",
        description: "Argonaut Games ASF",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "argo_cvg",
        extension: "ARGO_CVG",
        description: "Argonaut Games CVG",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ast",
        extension: "AST",
        description: "AST (Audio Stream)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "au",
        extension: "AU",
        description: "Sun AU",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "avr",
        extension: "AVR",
        description: "AVR (Audio Visual Research)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "bfstm",
        extension: "BFSTM",
        description: "BFSTM (Binary Cafe Stream)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "binka",
        extension: "BINKA",
        description: "Bink Audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "bit",
        extension: "BIT",
        description: "G.729 BIT file format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "boa",
        extension: "BOA",
        description: "Black Ops Audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "bonk",
        extension: "BONK",
        description: "raw Bonk",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "brstm",
        extension: "BRSTM",
        description: "BRSTM (Binary Revolution Stream)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "c93",
        extension: "C93",
        description: "Interplay C93",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "caf",
        extension: "CAF",
        description: "Apple CAF (Core Audio Format)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "codec2",
        extension: "CODEC2",
        description: "codec2 .c2 muxer",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "codec2raw",
        extension: "CODEC2RAW",
        description: "raw codec2 muxer",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "daud",
        extension: "DAUD",
        description: "D-Cinema audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dfpwm",
        extension: "DFPWM",
        description: "raw DFPWM1a",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dsf",
        extension: "DSF",
        description: "DSD Stream File (DSF)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dss",
        extension: "DSS",
        description: "Digital Speech Standard (DSS)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dts",
        extension: "DTS",
        description: "raw DTS",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dtshd",
        extension: "DTSHD",
        description: "raw DTS-HD",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "epaf",
        extension: "EPAF",
        description: "Ensoniq Paris Audio File",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "f32be",
        extension: "F32BE",
        description: "PCM 32-bit floating-point big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "f32le",
        extension: "F32LE",
        description: "PCM 32-bit floating-point little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "f64be",
        extension: "F64BE",
        description: "PCM 64-bit floating-point big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "f64le",
        extension: "F64LE",
        description: "PCM 64-bit floating-point little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fsb",
        extension: "FSB",
        description: "FMOD Sample Bank",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fwse",
        extension: "FWSE",
        description: "Capcom's MT Framework sound",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "g722",
        extension: "G722",
        description: "raw G.722",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "g723_1",
        extension: "TCO",
        description: "raw G.723.1",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "g726",
        extension: "G726",
        description: "raw big-endian G.726 (\"left-justified\")",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "g726le",
        extension: "G726LE",
        description: "raw little-endian G.726 (\"right-justified\")",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "g728",
        extension: "G728",
        description: "raw G.728",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "g729",
        extension: "G729",
        description: "G.729 raw format demuxer",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "gsm",
        extension: "GSM",
        description: "raw GSM",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "hca",
        extension: "HCA",
        description: "CRI HCA",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "hcom",
        extension: "HCOM",
        description: "Macintosh HCOM",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "iamf",
        extension: "IAMF",
        description: "Raw Immersive Audio Model and Formats",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ilbc",
        extension: "LBC",
        description: "iLBC storage",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ircam",
        extension: "IRCAM",
        description: "Berkeley/IRCAM/CARL Sound Format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "kvag",
        extension: "KVAG",
        description: "Simon & Schuster Interactive VAG",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "laf",
        extension: "LAF",
        description: "LAF (Limitless Audio Format)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "lc3",
        extension: "LC3",
        description: "LC3 (Low Complexity Communication Codec)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "loas",
        extension: "LOAS",
        description: "LOAS AudioSyncStream",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mca",
        extension: "MCA",
        description: "MCA Audio Format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mlp",
        extension: "MLP",
        description: "raw MLP",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mmf",
        extension: "MMF",
        description: "Yamaha SMAF",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mpc8",
        extension: "MPC8",
        description: "Musepack SV8",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mulaw",
        extension: "MULAW",
        description: "PCM mu-law",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "nistsphere",
        extension: "NISTSPHERE",
        description: "NIST SPeech HEader REsources",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "nsp",
        extension: "NSP",
        description: "Computerized Speech Lab NSP",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "oma",
        extension: "OMA",
        description: "Sony OpenMG audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "pp_bnk",
        extension: "PP_BNK",
        description: "Pro Pinball Series Soundbank",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "pvf",
        extension: "PVF",
        description: "PVF (Portable Voice Format)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "qcp",
        extension: "QCP",
        description: "QCP",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "rka",
        extension: "RKA",
        description: "RKA (RK Audio)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "rso",
        extension: "RSO",
        description: "Lego Mindstorms RSO",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s16be",
        extension: "S16BE",
        description: "PCM signed 16-bit big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s16le",
        extension: "S16LE",
        description: "PCM signed 16-bit little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s24be",
        extension: "S24BE",
        description: "PCM signed 24-bit big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s24le",
        extension: "S24LE",
        description: "PCM signed 24-bit little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s32be",
        extension: "S32BE",
        description: "PCM signed 32-bit big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s32le",
        extension: "S32LE",
        description: "PCM signed 32-bit little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s337m",
        extension: "S337M",
        description: "SMPTE 337M",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s8",
        extension: "S8",
        description: "PCM signed 8-bit",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sbc",
        extension: "SBC",
        description: "raw SBC",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sbg",
        extension: "SBG",
        description: "SBaGen binaural beats script",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sds",
        extension: "SDS",
        description: "MIDI Sample Dump Standard",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sdx",
        extension: "SDX",
        description: "Sample Dump eXchange",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "shn",
        extension: "SHN",
        description: "raw Shorten",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sln",
        extension: "SLN",
        description: "Asterisk raw pcm",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sox",
        extension: "SOX",
        description: "SoX (Sound eXchange) native",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "spdif",
        extension: "SPDIF",
        description: "IEC 61937 (used on S/PDIF - IEC958)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "svag",
        extension: "SVAG",
        description: "Konami PS2 SVAG",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "tak",
        extension: "TAK",
        description: "raw TAK",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "truehd",
        extension: "TRUEHD",
        description: "raw TrueHD",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "tta",
        extension: "TTA",
        description: "TTA (True Audio)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u16be",
        extension: "U16BE",
        description: "PCM unsigned 16-bit big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u16le",
        extension: "U16LE",
        description: "PCM unsigned 16-bit little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u24be",
        extension: "U24BE",
        description: "PCM unsigned 24-bit big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u24le",
        extension: "U24LE",
        description: "PCM unsigned 24-bit little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u32be",
        extension: "U32BE",
        description: "PCM unsigned 32-bit big-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u32le",
        extension: "U32LE",
        description: "PCM unsigned 32-bit little-endian",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "u8",
        extension: "U8",
        description: "PCM unsigned 8-bit",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "vag",
        extension: "VAG",
        description: "Sony PS2 VAG",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "vidc",
        extension: "VIDC",
        description: "PCM Archimedes VIDC",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "voc",
        extension: "VOC",
        description: "Creative Voice",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "vqf",
        extension: "VQF",
        description: "Nippon Telegraph and Telephone Corporation (NTT) TwinVQ",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "w64",
        extension: "W64",
        description: "Sony Wave64",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "wady",
        extension: "WADY",
        description: "Marble WADY",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "wavarc",
        extension: "WAVARC",
        description: "Waveform Archiver",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "wsaud",
        extension: "WSAUD",
        description: "Westwood Studios audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "wv",
        extension: "WV",
        description: "raw WavPack",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "wve",
        extension: "WVE",
        description: "Psion 3 audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xa",
        extension: "XA",
        description: "Maxis XA",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xmd",
        extension: "XMD",
        description: "Konami XMD",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xvag",
        extension: "XVAG",
        description: "Sony PS3 XVAG",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xwma",
        extension: "XWMA",
        description: "Microsoft xWMA",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "qta",
        extension: "QTA",
        description: "QuickTime Audio",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "apm",
        extension: "APM",
        description: "APM archive",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mptm",
        extension: "MPTM",
        description: "OpenMPT Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "s3m",
        extension: "S3M",
        description: "Scream Tracker 3 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xm",
        extension: "XM",
        description: "FastTracker 2 Extended Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "it",
        extension: "IT",
        description: "Impulse Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "667",
        extension: "667",
        description: "UNIS 669 Composer Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "669",
        extension: "669",
        description: "UNIS 669 Composer Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "amf",
        extension: "AMF",
        description: "ASYLUM / DSMI Advanced Module Format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ams",
        extension: "AMS",
        description: "Extreme Tracker / Velvet Studio Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "c67",
        extension: "C67",
        description: "CDFM / Composer 670 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "cba",
        extension: "CBA",
        description: "Chuck Biscuits AmigaTracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dbm",
        extension: "DBM",
        description: "DigiBooster Pro Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "digi",
        extension: "DIGI",
        description: "Digital Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dmf",
        extension: "DMF",
        description: "X-Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dsm",
        extension: "DSM",
        description: "DSIK Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dsym",
        extension: "DSYM",
        description: "Digital Symphony Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "dtm",
        extension: "DTM",
        description: "Digital Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "etx",
        extension: "ETX",
        description: "Estrayk Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "far",
        extension: "FAR",
        description: "Farandole Composer Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fc",
        extension: "FC",
        description: "Future Composer Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fc13",
        extension: "FC13",
        description: "Future Composer 1.3 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fc14",
        extension: "FC14",
        description: "Future Composer 1.4 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fmt",
        extension: "FMT",
        description: "FM Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "fst",
        extension: "FST",
        description: "Future Composer BSI Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ftm",
        extension: "FTM",
        description: "Face The Music Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "gdm",
        extension: "GDM",
        description: "General Digital Music Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "gmc",
        extension: "GMC",
        description: "Game Music Creator Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "gtk",
        extension: "GTK",
        description: "Graoumf Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "gt2",
        extension: "GT2",
        description: "Graoumf Tracker 2 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ice",
        extension: "ICE",
        description: "Imago Orpheus Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "imf",
        extension: "IMF",
        description: "Imago Orpheus Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ims",
        extension: "IMS",
        description: "Images Music System Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "j2b",
        extension: "J2B",
        description: "GALAXY Music System / Jazz Jackrabbit 2 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "m15",
        extension: "M15",
        description: "Ultimate Soundtracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mdl",
        extension: "MDL",
        description: "DigiTrakker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "med",
        extension: "MED",
        description: "OctaMED Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mmcmp",
        extension: "MMCMP",
        description: "Memory Music Compression Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mms",
        extension: "MMS",
        description: "MultiMedia Sound Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mo3",
        extension: "MO3",
        description: "MO3 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mt2",
        extension: "MT2",
        description: "MadTracker 2 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mtm",
        extension: "MTM",
        description: "MultiTracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mus",
        extension: "MUS",
        description: "Doom / Heretic / Hexen MUS Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "nst",
        extension: "NST",
        description: "NoiseTracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "okt",
        extension: "OKT",
        description: "Oktalyzer Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "oxm",
        extension: "OXM",
        description: "OpenXM Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "plm",
        extension: "PLM",
        description: "Disorder Tracker 2 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "psm",
        extension: "PSM",
        description: "Protracker Studio Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "pt36",
        extension: "PT36",
        description: "Protracker 3.6 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ptm",
        extension: "PTM",
        description: "PolyTracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "puma",
        extension: "PUMA",
        description: "Puma Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "rtm",
        extension: "RTM",
        description: "Real Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sfx",
        extension: "SFX",
        description: "SoundFX Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "sfx2",
        extension: "SFX2",
        description: "SoundFX 2 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "smod",
        extension: "SMOD",
        description: "Soundtracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "st26",
        extension: "ST26",
        description: "Soundtracker 2.6 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "stk",
        extension: "STK",
        description: "Soundtracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "stm",
        extension: "STM",
        description: "Scream Tracker 2 Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "stx",
        extension: "STX",
        description: "Scream Tracker Music Interface Kit",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "stp",
        extension: "STP",
        description: "Soundtracker Pro II Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "symmod",
        extension: "SYMMOD",
        description: "Symphonie Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "tcb",
        extension: "TCB",
        description: "TC Browser Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "ult",
        extension: "ULT",
        description: "UltraTracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "umx",
        extension: "UMX",
        description: "Unreal Music Package",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "unic",
        extension: "UNIC",
        description: "UNIC Tracker Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "wow",
        extension: "WOW",
        description: "Grave Composer Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xmf",
        extension: "XMF",
        description: "Extensible Music Format",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "xpk",
        extension: "XPK",
        description: "XPKF/SQSH Compressed Module",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mp2",
        extension: "MP2",
        description: "MP2 (MPEG audio layer 2)",
    },
    InputFormatEntry {
        format: InputFormat::Audio,
        format_name: "mka",
        extension: "MKA",
        description: "Matroska Audio",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mp4",
        extension: "MP4",
        description: "MPEG-4 Part 14",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mov",
        extension: "MOV",
        description: "QuickTime / MOV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "matroska",
        extension: "MKV",
        description: "Matroska / WebM",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "webm",
        extension: "WEBM",
        description: "Matroska / WebM / webm",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mpegts",
        extension: "TS",
        description: "MPEG-TS (MPEG-2 Transport Stream)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "3dostr",
        extension: "3DOSTR",
        description: "3DO STR",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "4xm",
        extension: "4XM",
        description: "4X Technologies",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "adf",
        extension: "ADF",
        description: "Artworx Data Format",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ads",
        extension: "ADS",
        description: "Sony PS2 ADS",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "alias_pix",
        extension: "ALIAS_PIX",
        description: "Alias/Wavefront PIX image",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "anm",
        extension: "ANM",
        description: "Deluxe Paint Animation",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "apac",
        extension: "APAC",
        description: "raw APAC",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "apc",
        extension: "APC",
        description: "CRYO APC",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "apv",
        extension: "APV",
        description: "APV raw bitstream",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "argo_brp",
        extension: "ARGO_BRP",
        description: "Argonaut Games BRP",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "asf",
        extension: "ASF",
        description: "Windows Media Video (WMV)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "asf_o",
        extension: "ASF_O",
        description: "ASF (Advanced / Active Streaming Format)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "av1",
        extension: "AV1",
        description: "AV1 Annex B",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "avi",
        extension: "AVI",
        description: "AVI (Audio Video Interleaved)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "avs",
        extension: "AVS",
        description: "Argonaut Games Creature Shock",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "avs2",
        extension: "AVS2",
        description: "raw AVS2-P2/IEEE1857.4 video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "avs3",
        extension: "AVS3",
        description: "AVS3-P2/IEEE1857.10",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "bethsoftvid",
        extension: "BETHSOFTVID",
        description: "Bethesda Softworks VID",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "bfi",
        extension: "BFI",
        description: "Brute Force & Ignorance",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "bik",
        extension: "BIK",
        description: "Bink Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "bitpacked",
        extension: "BITPACKED",
        description: "Bitpacked",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "bmv",
        extension: "BMV",
        description: "Discworld II BMV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "brender_pix",
        extension: "BRENDER_PIX",
        description: "BRender PIX image",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "cavsvideo",
        extension: "CAVSVIDEO",
        description: "raw Chinese AVS (Audio Video Standard) video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "cdg",
        extension: "CDG",
        description: "CD Graphics",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "cdxl",
        extension: "CDXL",
        description: "Commodore CDXL video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "cine",
        extension: "CINE",
        description: "Phantom Cine",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dcstr",
        extension: "DCSTR",
        description: "Sega DC STR",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "derf",
        extension: "DERF",
        description: "Xilam DERF",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dfa",
        extension: "DFA",
        description: "Chronomaster DFA",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dhav",
        extension: "DHAV",
        description: "Video DAV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dirac",
        extension: "DIRAC",
        description: "raw Dirac",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dnxhd",
        extension: "DNXHD",
        description: "raw DNxHD (SMPTE VC-3)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dsicin",
        extension: "DSICIN",
        description: "Delphine Software International CIN",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dv",
        extension: "DV",
        description: "DV (Digital Video)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dvbsub",
        extension: "DVBSUB",
        description: "raw dvbsub",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dvbtxt",
        extension: "DVBTXT",
        description: "dvbtxt",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "dxa",
        extension: "DXA",
        description: "DXA",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ea",
        extension: "EA",
        description: "Electronic Arts Multimedia",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ea_cdata",
        extension: "EA_CDATA",
        description: "Electronic Arts cdata",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "evc",
        extension: "EVC",
        description: "raw EVC video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "film_cpk",
        extension: "FILM_CPK",
        description: "Sega FILM / CPK",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "filmstrip",
        extension: "FILMSTRIP",
        description: "Adobe Filmstrip",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "flic",
        extension: "FLIC",
        description: "FLI/FLC/FLX animation",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "flv",
        extension: "FLV",
        description: "FLV (Flash Video)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "frm",
        extension: "FRM",
        description: "Megalux Frame",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "gdv",
        extension: "GDV",
        description: "Gremlin Digital Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "genh",
        extension: "GENH",
        description: "GENeric Header",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "gxf",
        extension: "GXF",
        description: "GXF (General eXchange Format)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "h261",
        extension: "H261",
        description: "raw H.261",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "h263",
        extension: "H263",
        description: "raw H.263",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "h264",
        extension: "H264",
        description: "raw H.264 video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "hevc",
        extension: "HEVC",
        description: "raw HEVC video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "hnm",
        extension: "HNM",
        description: "Cryo HNM v4",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "hxvs",
        extension: "HXVS",
        description: "HXVF/HXVS IP camera format",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "idcin",
        extension: "IDCIN",
        description: "id Cinematic",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "idf",
        extension: "IDF",
        description: "iCE Draw File",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "iff",
        extension: "IFF",
        description: "IFF (Interchange File Format)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ifv",
        extension: "IFV",
        description: "IFV CCTV DVR",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ingenient",
        extension: "INGENIENT",
        description: "raw Ingenient MJPEG",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ipmovie",
        extension: "IPMOVIE",
        description: "Interplay MVE",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ipu",
        extension: "IPU",
        description: "raw IPU Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "iss",
        extension: "ISS",
        description: "Funcom ISS",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "iv8",
        extension: "IV8",
        description: "IndigoVision 8000 video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ivf",
        extension: "IVF",
        description: "On2 IVF",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ivr",
        extension: "IVR",
        description: "IVR (Internet Video Recording)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "jpegxl_anim",
        extension: "JPEGXL_ANIM",
        description: "Animated JPEG XL",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "jv",
        extension: "JV",
        description: "Bitmap Brothers JV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "kux",
        extension: "KUX",
        description: "KUX (YouKu)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "live_flv",
        extension: "LIVE_FLV",
        description: "live RTMP FLV (Flash Video)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "lmlm4",
        extension: "LMLM4",
        description: "raw lmlm4",
    },
    InputFormatEntry {
        format: InputFormat::Lrc,
        format_name: "lrc",
        extension: "LRC",
        description: "LRC lyrics",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "luodat",
        extension: "LUODAT",
        description: "Video CCTV DAT",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "lvf",
        extension: "LVF",
        description: "LVF",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "lxf",
        extension: "LXF",
        description: "VR native stream (LXF)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "m4v",
        extension: "M4V",
        description: "raw MPEG-4 video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mcc",
        extension: "MCC",
        description: "MacCaption",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mgsts",
        extension: "MGSTS",
        description: "Metal Gear Solid: The Twin Snakes",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mjpeg",
        extension: "MJPG",
        description: "raw MJPEG video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mjpeg_2000",
        extension: "MJPEG_2000",
        description: "raw MJPEG 2000 video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mlv",
        extension: "MLV",
        description: "Magic Lantern Video (MLV)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mm",
        extension: "MM",
        description: "American Laser Games MM",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mods",
        extension: "MODS",
        description: "MobiClip MODS",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "moflex",
        extension: "MOFLEX",
        description: "MobiClip MOFLEX",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "3gp",
        extension: "3GP",
        description: "3GPP Multimedia Container",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "3g2",
        extension: "3G2",
        description: "3GPP2 Multimedia Container",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mj2",
        extension: "MJ2",
        description: "QuickTime / MOV / mj2",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mpeg",
        extension: "MPG",
        description: "MPEG-1 Systems / MPEG program stream",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mpegtsraw",
        extension: "MPEGTSRAW",
        description: "raw MPEG-TS (MPEG-2 Transport Stream)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mpegvideo",
        extension: "MPEGVIDEO",
        description: "raw MPEG video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mpjpeg",
        extension: "MJPG",
        description: "MIME multipart JPEG",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "msf",
        extension: "MSF",
        description: "Sony PS3 MSF",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "msnwctcp",
        extension: "MSNWCTCP",
        description: "MSN TCP Webcam stream",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "msp",
        extension: "MSP",
        description: "Microsoft Paint (MSP))",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mtaf",
        extension: "MTAF",
        description: "Konami PS2 MTAF",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mtv",
        extension: "MTV",
        description: "MTV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "musx",
        extension: "MUSX",
        description: "Eurocom MUSX",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mv",
        extension: "MV",
        description: "Silicon Graphics Movie",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mvi",
        extension: "MVI",
        description: "Motion Pixels MVI",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mxf",
        extension: "MXF",
        description: "MXF (Material eXchange Format)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mxg",
        extension: "MXG",
        description: "MxPEG clip",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "nc",
        extension: "NC",
        description: "NC camera feed",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "nsv",
        extension: "NSV",
        description: "Nullsoft Streaming Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "nut",
        extension: "NUT",
        description: "NUT",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "nuv",
        extension: "NUV",
        description: "NuppelVideo",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "obu",
        extension: "OBU",
        description: "AV1 low overhead OBU",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "osq",
        extension: "OSQ",
        description: "raw OSQ",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "paf",
        extension: "PAF",
        description: "Amazing Studio Packed Animation File",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "pdv",
        extension: "PDV",
        description: "PlayDate Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "pmp",
        extension: "PMP",
        description: "Playstation Portable PMP",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "psxstr",
        extension: "PSXSTR",
        description: "Sony Playstation STR",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "pva",
        extension: "PVA",
        description: "TechnoTrend PVA",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "r3d",
        extension: "R3D",
        description: "REDCODE R3D",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "rawvideo",
        extension: "RAWVIDEO",
        description: "raw video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "rcwt",
        extension: "RCWT",
        description: "RCWT (Raw Captions With Time)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "redspark",
        extension: "REDSPARK",
        description: "RedSpark",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "rl2",
        extension: "RL2",
        description: "RL2",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "rm",
        extension: "RM",
        description: "RealMedia",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "roq",
        extension: "ROQ",
        description: "raw id RoQ",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "rpl",
        extension: "RPL",
        description: "RPL / ARMovie",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "rsd",
        extension: "RSD",
        description: "GameCube RSD",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "scc",
        extension: "SCC",
        description: "Scenarist Closed Captions",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "scd",
        extension: "SCD",
        description: "Square Enix SCD",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "sdns",
        extension: "SDNS",
        description: "Xbox SDNS",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "sdr2",
        extension: "SDR2",
        description: "SDR2",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ser",
        extension: "SER",
        description: "SER (Simple uncompressed video format for astronomical capturing)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "sga",
        extension: "SGA",
        description: "Digital Pictures SGA",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "siff",
        extension: "SIFF",
        description: "Beam Software SIFF",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "simbiosis_imx",
        extension: "SIMBIOSIS_IMX",
        description: "Simbiosis Interactive IMX",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "smjpeg",
        extension: "SMJPEG",
        description: "Loki SDL MJPEG",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "smk",
        extension: "SMK",
        description: "Smacker",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "smush",
        extension: "SMUSH",
        description: "LucasArts Smush",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "sol",
        extension: "SOL",
        description: "Sierra SOL",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "svs",
        extension: "SVS",
        description: "Square SVS",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "swf",
        extension: "SWF",
        description: "SWF (ShockWave Flash)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "tedcaptions",
        extension: "TEDCAPTIONS",
        description: "TED Talks captions",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "thp",
        extension: "THP",
        description: "THP",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "tiertexseq",
        extension: "TIERTEXSEQ",
        description: "Tiertex Limited SEQ",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "tmv",
        extension: "TMV",
        description: "8088flex TMV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "txd",
        extension: "TXD",
        description: "Renderware TeXture Dictionary",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ty",
        extension: "TY",
        description: "TiVo TY Stream",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "usm",
        extension: "USM",
        description: "CRI USM",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "v210",
        extension: "V210",
        description: "Uncompressed 4:2:2 10-bit",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "v210x",
        extension: "V210X",
        description: "Uncompressed 4:2:2 10-bit",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vc1",
        extension: "VC1",
        description: "raw VC-1 video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vc1test",
        extension: "VC1TEST",
        description: "VC-1 test bitstream",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vividas",
        extension: "VIVIDAS",
        description: "Vividas VIV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vivo",
        extension: "VIVO",
        description: "Vivo",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vmd",
        extension: "VMD",
        description: "Sierra VMD",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vpk",
        extension: "VPK",
        description: "Sony PS2 VPK",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vvc",
        extension: "VVC",
        description: "raw H.266/VVC video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "wc3movie",
        extension: "WC3MOVIE",
        description: "Wing Commander III movie",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "wsd",
        extension: "WSD",
        description: "Wideband Single-bit Data (WSD)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "wsvqa",
        extension: "WSVQA",
        description: "Westwood Studios VQA",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "wtv",
        extension: "WTV",
        description: "Windows Television (WTV)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "xbin",
        extension: "XBIN",
        description: "eXtended BINary text (XBIN)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "xmv",
        extension: "XMV",
        description: "Microsoft XMV",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "yop",
        extension: "YOP",
        description: "Psygnosis YOP",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "yuv4mpegpipe",
        extension: "YUV4MPEGPIPE",
        description: "YUV4MPEG pipe",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "wmv",
        extension: "WMV",
        description: "Windows Media Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mts",
        extension: "MTS",
        description: "AVCHD Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "m2ts",
        extension: "M2TS",
        description: "Blu-ray BDMV Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "mod",
        extension: "MOD",
        description: "Amiga MOD",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "vob",
        extension: "VOB",
        description: "MPEG-2 PS (VOB)",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "ogv",
        extension: "OGV",
        description: "Ogg Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "f4v",
        extension: "F4V",
        description: "F4V Adobe Flash Video",
    },
    InputFormatEntry {
        format: InputFormat::Video,
        format_name: "m2v",
        extension: "M2V",
        description: "raw MPEG-2 video",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "cbz",
        extension: "CBZ",
        description: "Comic Book Archive (ZIP)",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "cbt",
        extension: "CBT",
        description: "Comic Book Archive (TAR)",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "tar",
        extension: "TAR",
        description: "tar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "zip",
        extension: "ZIP",
        description: "zip archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "apfs",
        extension: "APFS",
        description: "APFS archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "ar",
        extension: "AR",
        description: "Ar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "arj",
        extension: "ARJ",
        description: "Arj archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "b64",
        extension: "B64",
        description: "Base64 archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "cab",
        extension: "CAB",
        description: "Cab archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "chm",
        extension: "CHM",
        description: "Chm archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "msi",
        extension: "MSI",
        description: "Compound archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "cpio",
        extension: "CPIO",
        description: "Cpio archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "cramfs",
        extension: "CRAMFS",
        description: "CramFS archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "ext",
        extension: "EXT",
        description: "Ext archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "fat",
        extension: "FAT",
        description: "FAT archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "hfs",
        extension: "HFS",
        description: "HFS archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "ihex",
        extension: "IHEX",
        description: "IHex archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "iso",
        extension: "ISO",
        description: "Iso archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "lpimg",
        extension: "LPIMG",
        description: "LP archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "lzh",
        extension: "LZH",
        description: "Lzh archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "mslz",
        extension: "MSLZ",
        description: "MsLZ archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "mub",
        extension: "MUB",
        description: "Mub archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "ntfs",
        extension: "NTFS",
        description: "NTFS archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "nsis",
        extension: "NSIS",
        description: "Nsis archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "pmd",
        extension: "PMD",
        description: "Ppmd archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "rpm",
        extension: "RPM",
        description: "Rpm archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "simg",
        extension: "SIMG",
        description: "Sparse archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "squashfs",
        extension: "SQUASHFS",
        description: "SquashFS archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "udf",
        extension: "UDF",
        description: "Udf archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "xar",
        extension: "XAR",
        description: "Xar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "tar.z",
        extension: "Z",
        description: "Z compressed tar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "tar.bz2",
        extension: "BZ2",
        description: "bzip2 compressed tar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "tar.gz",
        extension: "GZ",
        description: "gzip compressed tar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "lzma",
        extension: "LZMA",
        description: "lzma archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "lzma86",
        extension: "LZMA86",
        description: "lzma86 archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "wim",
        extension: "WIM",
        description: "wim archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "tar.xz",
        extension: "XZ",
        description: "xz compressed tar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "tar.zst",
        extension: "ZST",
        description: "zstd compressed tar archive",
    },
    InputFormatEntry {
        format: InputFormat::Archive,
        format_name: "mrpack",
        extension: "MRPACK",
        description: "Modrinth Modpack",
    },
    InputFormatEntry {
        format: InputFormat::Rar,
        format_name: "cbr",
        extension: "CBR",
        description: "Comic Book Archive (RAR)",
    },
    InputFormatEntry {
        format: InputFormat::Rar,
        format_name: "rar",
        extension: "RAR",
        description: "Rar Archive",
    },
    InputFormatEntry {
        format: InputFormat::SevenZip,
        format_name: "cb7",
        extension: "CB7",
        description: "Comic Book Archive (7Z)",
    },
    InputFormatEntry {
        format: InputFormat::SevenZip,
        format_name: "7z",
        extension: "7Z",
        description: "7z archive",
    },
    InputFormatEntry {
        format: InputFormat::Ttf,
        format_name: "ttc",
        extension: "TTC",
        description: "TrueType font collection",
    },
    InputFormatEntry {
        format: InputFormat::Ttf,
        format_name: "ttf",
        extension: "TTF",
        description: "TrueType Font",
    },
    InputFormatEntry {
        format: InputFormat::Otf,
        format_name: "otf",
        extension: "OTF",
        description: "OpenType Font",
    },
    InputFormatEntry {
        format: InputFormat::Woff,
        format_name: "woff",
        extension: "WOFF",
        description: "Web Open Font Format",
    },
    InputFormatEntry {
        format: InputFormat::Woff2,
        format_name: "woff2",
        extension: "WOFF2",
        description: "Web Open Font Format 2.0",
    },
    InputFormatEntry {
        format: InputFormat::Docx,
        format_name: "docx",
        extension: "DOCX",
        description: "WordprocessingML Document",
    },
    InputFormatEntry {
        format: InputFormat::Xlsx,
        format_name: "xlsx",
        extension: "XLSX",
        description: "SpreadsheetML Workbook",
    },
    InputFormatEntry {
        format: InputFormat::Xls,
        format_name: "xls",
        extension: "XLS",
        description: "Binary Excel workbook (BIFF8)",
    },
    InputFormatEntry {
        format: InputFormat::Pptx,
        format_name: "pptx",
        extension: "PPTX",
        description: "PresentationML Presentation",
    },
    InputFormatEntry {
        format: InputFormat::Odt,
        format_name: "odt",
        extension: "ODT",
        description: "OpenDocument Text",
    },
    InputFormatEntry {
        format: InputFormat::Ods,
        format_name: "ods",
        extension: "ODS",
        description: "OpenDocument Spreadsheet",
    },
    InputFormatEntry {
        format: InputFormat::Epub,
        format_name: "epub",
        extension: "EPUB",
        description: "Electronic Publication",
    },
    InputFormatEntry {
        format: InputFormat::Rtf,
        format_name: "rtf",
        extension: "RTF",
        description: "Rich Text Format",
    },
    InputFormatEntry {
        format: InputFormat::Latex,
        format_name: "latex",
        extension: "TEX",
        description: "LaTeX",
    },
    InputFormatEntry {
        format: InputFormat::Html,
        format_name: "html",
        extension: "HTML",
        description: "Hypertext Markup Language",
    },
    InputFormatEntry {
        format: InputFormat::Html,
        format_name: "xhtml",
        extension: "XHTML",
        description: "Extensible Hypertext Markup Language",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "commonmark",
        extension: "MD",
        description: "CommonMark Markdown",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "commonmark_x",
        extension: "MD",
        description: "CommonMark with extensions",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "gfm",
        extension: "MD",
        description: "GitHub-Flavored Markdown",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "markdown",
        extension: "MD",
        description: "Pandoc's Markdown",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "markdown_github",
        extension: "MD",
        description: "GitHub-Flavored Markdown",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "markdown_mmd",
        extension: "MD",
        description: "MultiMarkdown",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "markdown_phpextra",
        extension: "MD",
        description: "PHP Markdown Extra",
    },
    InputFormatEntry {
        format: InputFormat::Markdown,
        format_name: "markdown_strict",
        extension: "MD",
        description: "original unextended Markdown",
    },
    InputFormatEntry {
        format: InputFormat::Json5,
        format_name: "json5",
        extension: "JSON5",
        description: "JSON5",
    },
    InputFormatEntry {
        format: InputFormat::Jsonc,
        format_name: "jsonc",
        extension: "JSONC",
        description: "JSON Comments",
    },
    InputFormatEntry {
        format: InputFormat::Ini,
        format_name: "ini",
        extension: "INI",
        description: "Initialization file",
    },
    InputFormatEntry {
        format: InputFormat::Jsonl,
        format_name: "jsonl",
        extension: "JSONL",
        description: "JSON Lines",
    },
    InputFormatEntry {
        format: InputFormat::Bson,
        format_name: "bson",
        extension: "BSON",
        description: "Binary JSON",
    },
    InputFormatEntry {
        format: InputFormat::Toon,
        format_name: "toon",
        extension: "TOON",
        description: "Token-Oriented Object Notation",
    },
    InputFormatEntry {
        format: InputFormat::Pbf,
        format_name: "pbf",
        extension: "PBF",
        description: "Protobuf Binary Format",
    },
    InputFormatEntry {
        format: InputFormat::Lang,
        format_name: "minecraft-lang",
        extension: "LANG",
        description: "Minecraft Language Localization File",
    },
    InputFormatEntry {
        format: InputFormat::Css,
        format_name: "css",
        extension: "CSS",
        description: "CSS Stylesheet",
    },
    InputFormatEntry {
        format: InputFormat::Css,
        format_name: "less",
        extension: "LESS",
        description: "LESS Stylesheet",
    },
    InputFormatEntry {
        format: InputFormat::Css,
        format_name: "scss",
        extension: "SCSS",
        description: "SCSS Stylesheet",
    },
    InputFormatEntry {
        format: InputFormat::Odp,
        format_name: "odp",
        extension: "ODP",
        description: "OpenDocument Presentation",
    },
    InputFormatEntry {
        format: InputFormat::Har,
        format_name: "har",
        extension: "HAR",
        description: "HTTP Archive",
    },
    InputFormatEntry {
        format: InputFormat::Sqlite,
        format_name: "sqlite3",
        extension: "DB",
        description: "SQLite3",
    },
    InputFormatEntry {
        format: InputFormat::Itdb,
        format_name: "itdb",
        extension: "ITDB",
        description: "iTunes Database",
    },
    InputFormatEntry {
        format: InputFormat::Ase,
        format_name: "ase",
        extension: "ASE",
        description: "Aseprite Sprite Format",
    },
    InputFormatEntry {
        format: InputFormat::Aseprite,
        format_name: "aseprite",
        extension: "ASEPRITE",
        description: "Aseprite Sprite Format",
    },
    InputFormatEntry {
        format: InputFormat::Dcm,
        format_name: "dcm",
        extension: "DCM",
        description: "Digital Imaging and Communications in Medicine image",
    },
    InputFormatEntry {
        format: InputFormat::Dcr,
        format_name: "dcr",
        extension: "DCR",
        description: "Kodak Digital Camera Raw Format",
    },
    InputFormatEntry {
        format: InputFormat::Dng,
        format_name: "dng",
        extension: "DNG",
        description: "Digital Negative Raw Format",
    },
    InputFormatEntry {
        format: InputFormat::Dpx,
        format_name: "dpx",
        extension: "DPX",
        description: "SMPTE 268M-2003 (DPX 2.0)",
    },
    InputFormatEntry {
        format: InputFormat::Exr,
        format_name: "exr",
        extension: "EXR",
        description: "High Dynamic-range (HDR)",
    },
    InputFormatEntry {
        format: InputFormat::Fits,
        format_name: "fits",
        extension: "FITS",
        description: "Flexible Image Transport System",
    },
    InputFormatEntry {
        format: InputFormat::G3,
        format_name: "g3",
        extension: "G3",
        description: "Group 3 FAX",
    },
    InputFormatEntry {
        format: InputFormat::Group4,
        format_name: "group4",
        extension: "GROUP4",
        description: "Raw CCITT Group4",
    },
    InputFormatEntry {
        format: InputFormat::J2c,
        format_name: "j2c",
        extension: "J2C",
        description: "JPEG-2000 Code Stream Syntax",
    },
    InputFormatEntry {
        format: InputFormat::J2k,
        format_name: "j2k",
        extension: "J2K",
        description: "JPEG-2000 Code Stream Syntax",
    },
    InputFormatEntry {
        format: InputFormat::Jp2,
        format_name: "jp2",
        extension: "JP2",
        description: "JPEG-2000 File Format Syntax",
    },
    InputFormatEntry {
        format: InputFormat::Jpc,
        format_name: "jpc",
        extension: "JPC",
        description: "JPEG-2000 Code Stream Syntax",
    },
    InputFormatEntry {
        format: InputFormat::Jpm,
        format_name: "jpm",
        extension: "JPM",
        description: "JPEG-2000 File Format Syntax",
    },
    InputFormatEntry {
        format: InputFormat::Jps,
        format_name: "jps",
        extension: "JPS",
        description: "Joint Photographic Experts Group JFIF",
    },
    InputFormatEntry {
        format: InputFormat::Jpt,
        format_name: "jpt",
        extension: "JPT",
        description: "JPEG-2000 File Format Syntax",
    },
    InputFormatEntry {
        format: InputFormat::Mpo,
        format_name: "mpo",
        extension: "MPO",
        description: "Multi-Picture Object",
    },
    InputFormatEntry {
        format: InputFormat::Pct,
        format_name: "pct",
        extension: "PCT",
        description: "Apple Macintosh QuickDraw/PICT",
    },
    InputFormatEntry {
        format: InputFormat::Pcx,
        format_name: "pcx",
        extension: "PCX",
        description: "ZSoft IBM PC Paintbrush",
    },
    InputFormatEntry {
        format: InputFormat::Pdb,
        format_name: "pdb",
        extension: "PDB",
        description: "Palm Database ImageViewer Format",
    },
    InputFormatEntry {
        format: InputFormat::Pfm,
        format_name: "pfm",
        extension: "PFM",
        description: "Portable float format",
    },
    InputFormatEntry {
        format: InputFormat::Psb,
        format_name: "psb",
        extension: "PSB",
        description: "Adobe Large Document Format",
    },
    InputFormatEntry {
        format: InputFormat::Ptif,
        format_name: "ptif",
        extension: "PTIF",
        description: "Pyramid encoded TIFF",
    },
    InputFormatEntry {
        format: InputFormat::Ras,
        format_name: "ras",
        extension: "RAS",
        description: "SUN Rasterfile",
    },
    InputFormatEntry {
        format: InputFormat::Rgb,
        format_name: "rgb",
        extension: "RGB",
        description: "Raw red, green, and blue samples",
    },
    InputFormatEntry {
        format: InputFormat::Sf3,
        format_name: "sf3",
        extension: "SF3",
        description: "Simple File Format Family Images",
    },
    InputFormatEntry {
        format: InputFormat::Sgi,
        format_name: "sgi",
        extension: "SGI",
        description: "Irix RGB image",
    },
    InputFormatEntry {
        format: InputFormat::Sti,
        format_name: "sti",
        extension: "STI",
        description: "Sinar CaptureShop Raw Format",
    },
    InputFormatEntry {
        format: InputFormat::Vst,
        format_name: "vst",
        extension: "VST",
        description: "Microsoft Visio Template",
    },
    InputFormatEntry {
        format: InputFormat::Wbmp,
        format_name: "wbmp",
        extension: "WBMP",
        description: "Wireless Bitmap (level 0) image",
    },
    InputFormatEntry {
        format: InputFormat::Xbm,
        format_name: "xbm",
        extension: "XBM",
        description: "X Windows system bitmap (black and white)",
    },
    InputFormatEntry {
        format: InputFormat::Xpm,
        format_name: "xpm",
        extension: "XPM",
        description: "X Windows system pixmap (color)",
    },
    InputFormatEntry {
        format: InputFormat::Ani,
        format_name: "ani",
        extension: "ANI",
        description: "Microsoft Windows ANI",
    },
    InputFormatEntry {
        format: InputFormat::Cur,
        format_name: "cur",
        extension: "CUR",
        description: "Microsoft Windows CUR",
    },
    InputFormatEntry {
        format: InputFormat::Icns,
        format_name: "icns",
        extension: "ICNS",
        description: "Apple Icon Image",
    },
    InputFormatEntry {
        format: InputFormat::Kra,
        format_name: "kra",
        extension: "KRA",
        description: "Krita Raster Archive (KRA)",
    },
    InputFormatEntry {
        format: InputFormat::Krz,
        format_name: "krz",
        extension: "KRZ",
        description: "Krita Raster Archive (krz)",
    },
    InputFormatEntry {
        format: InputFormat::Xcf,
        format_name: "xcf",
        extension: "XCF",
        description: "eXperimental Computing Facility (GIMP)",
    },
    InputFormatEntry {
        format: InputFormat::Eps,
        format_name: "eps",
        extension: "EPS",
        description: "Encapsulated PostScript",
    },
    InputFormatEntry {
        format: InputFormat::Ps,
        format_name: "ps",
        extension: "PS",
        description: "PostScript",
    },
    InputFormatEntry {
        format: InputFormat::Epi,
        format_name: "epi",
        extension: "EPI",
        description: "Encapsulated PostScript Interchange format",
    },
    InputFormatEntry {
        format: InputFormat::Ai,
        format_name: "ai",
        extension: "AI",
        description: "Adobe Illustrator CS2",
    },
    InputFormatEntry {
        format: InputFormat::Xps,
        format_name: "xps",
        extension: "XPS",
        description: "Microsoft XML Paper Specification",
    },
    InputFormatEntry {
        format: InputFormat::Pcl,
        format_name: "pcl",
        extension: "PCL",
        description: "Printer Control Language",
    },
    InputFormatEntry {
        format: InputFormat::Pfa,
        format_name: "pfa",
        extension: "PFA",
        description: "Postscript Type 1 font (ASCII)",
    },
    InputFormatEntry {
        format: InputFormat::Pfb,
        format_name: "pfb",
        extension: "PFB",
        description: "Postscript Type 1 font (binary)",
    },
    InputFormatEntry {
        format: InputFormat::Man,
        format_name: "man",
        extension: "1",
        description: "roff man",
    },
    InputFormatEntry {
        format: InputFormat::AsciiDoc,
        format_name: "asciidoc",
        extension: "ADOC",
        description: "modern AsciiDoc",
    },
    InputFormatEntry {
        format: InputFormat::Bibtex,
        format_name: "biblatex",
        extension: "BIB",
        description: "BibLaTeX bibliography",
    },
    InputFormatEntry {
        format: InputFormat::Bibtex,
        format_name: "bibtex",
        extension: "BIB",
        description: "BibTeX bibliography",
    },
    InputFormatEntry {
        format: InputFormat::Bits,
        format_name: "bits",
        extension: "BITS",
        description: "BITS XML, alias for jats",
    },
    InputFormatEntry {
        format: InputFormat::Creole,
        format_name: "creole",
        extension: "CREOLE",
        description: "Creole 1.0",
    },
    InputFormatEntry {
        format: InputFormat::Djot,
        format_name: "djot",
        extension: "DJ",
        description: "Djot markup",
    },
    InputFormatEntry {
        format: InputFormat::DokuWiki,
        format_name: "dokuwiki",
        extension: "DOKUWIKI",
        description: "DokuWiki markup",
    },
    InputFormatEntry {
        format: InputFormat::EndNoteXml,
        format_name: "endnotexml",
        extension: "ENDNOTEXML",
        description: "EndNote XML bibliography",
    },
    InputFormatEntry {
        format: InputFormat::Fb2,
        format_name: "fb2",
        extension: "FB2",
        description: "FictionBook2",
    },
    InputFormatEntry {
        format: InputFormat::Fodt,
        format_name: "fodt",
        extension: "FODT",
        description: "fodt",
    },
    InputFormatEntry {
        format: InputFormat::Haddock,
        format_name: "haddock",
        extension: "HADDOCK",
        description: "Haddock markup",
    },
    InputFormatEntry {
        format: InputFormat::Ipynb,
        format_name: "ipynb",
        extension: "IPYNB",
        description: "Jupyter notebook",
    },
    InputFormatEntry {
        format: InputFormat::Jira,
        format_name: "jira",
        extension: "JIRA",
        description: "Jira/Confluence wiki markup",
    },
    InputFormatEntry {
        format: InputFormat::Mdoc,
        format_name: "mdoc",
        extension: "MDOC",
        description: "mdoc manual page markup",
    },
    InputFormatEntry {
        format: InputFormat::Muse,
        format_name: "muse",
        extension: "MUSE",
        description: "Muse",
    },
    InputFormatEntry {
        format: InputFormat::Opml,
        format_name: "opml",
        extension: "OPML",
        description: "OPML",
    },
    InputFormatEntry {
        format: InputFormat::Org,
        format_name: "org",
        extension: "ORG",
        description: "Emacs Org mode",
    },
    InputFormatEntry {
        format: InputFormat::Pod,
        format_name: "pod",
        extension: "POD",
        description: "Perl POD",
    },
    InputFormatEntry {
        format: InputFormat::Ris,
        format_name: "ris",
        extension: "RIS",
        description: "RIS bibliography",
    },
    InputFormatEntry {
        format: InputFormat::Rst,
        format_name: "rst",
        extension: "RST",
        description: "reStructuredText",
    },
    InputFormatEntry {
        format: InputFormat::T2t,
        format_name: "t2t",
        extension: "T2T",
        description: "txt2tags",
    },
    InputFormatEntry {
        format: InputFormat::Textile,
        format_name: "textile",
        extension: "TEXTILE",
        description: "Textile",
    },
    InputFormatEntry {
        format: InputFormat::TikiWiki,
        format_name: "tikiwiki",
        extension: "TIKIWIKI",
        description: "TikiWiki markup",
    },
    InputFormatEntry {
        format: InputFormat::Twiki,
        format_name: "twiki",
        extension: "TWIKI",
        description: "TWiki markup",
    },
    InputFormatEntry {
        format: InputFormat::Vimwiki,
        format_name: "vimwiki",
        extension: "VIMWIKI",
        description: "Vimwiki",
    },
    InputFormatEntry {
        format: InputFormat::Wiki,
        format_name: "mediawiki",
        extension: "WIKI",
        description: "MediaWiki markup",
    },
    InputFormatEntry {
        format: InputFormat::Pkm,
        format_name: "pkm",
        extension: "PKM",
        description: "Portable arbitrary map (CMYK)",
    },
    InputFormatEntry {
        format: InputFormat::Piskel,
        format_name: "piskel",
        extension: "PISKEL",
        description: "Piskel Sprite Save File",
    },
    InputFormatEntry {
        format: InputFormat::Brarchive,
        format_name: "brarchive",
        extension: "BRARCHIVE",
        description: "Minecraft Bedrock Archive",
    },
    InputFormatEntry {
        format: InputFormat::Mobi,
        format_name: "mobi",
        extension: "MOBI",
        description: "Mobipocket e-book",
    },
    InputFormatEntry {
        format: InputFormat::Azw3,
        format_name: "azw3",
        extension: "AZW3",
        description: "Amazon Kindle Format 8",
    },
    InputFormatEntry {
        format: InputFormat::Jb2,
        format_name: "jbig2",
        extension: "JB2",
        description: "Joint Bi-level Image experts Group (JBIG2)",
    },
    InputFormatEntry {
        format: InputFormat::Vtf,
        format_name: "vtf",
        extension: "VTF",
        description: "Valve Texture Format",
    },
    InputFormatEntry {
        format: InputFormat::Rgba,
        format_name: "rgba",
        extension: "RGBA",
        description: "Raw red, green, blue, and alpha samples",
    },
    InputFormatEntry {
        format: InputFormat::Apf,
        format_name: "apf",
        extension: "APF",
        description: "Aperture Picture Format",
    },
    InputFormatEntry {
        format: InputFormat::Otb,
        format_name: "ota",
        extension: "OTB",
        description: "Over The Air bitmap",
    },
    InputFormatEntry {
        format: InputFormat::Nbt,
        format_name: "nbt",
        extension: "NBT",
        description: "Named Binary Tag",
    },
    InputFormatEntry {
        format: InputFormat::Snbt,
        format_name: "snbt",
        extension: "SNBT",
        description: "String Named Binary Tag",
    },
    InputFormatEntry {
        format: InputFormat::Schematic,
        format_name: "schematic",
        extension: "SCHEMATIC",
        description: "Minecraft Schematic",
    },
    InputFormatEntry {
        format: InputFormat::Schem,
        format_name: "schem",
        extension: "SCHEM",
        description: "Sponge Schematic",
    },
    InputFormatEntry {
        format: InputFormat::Litematic,
        format_name: "litematic",
        extension: "LITEMATIC",
        description: "Litematica Schematic",
    },
    InputFormatEntry {
        format: InputFormat::Mcmap,
        format_name: "mcmap",
        extension: "DAT",
        description: "Minecraft Map File",
    },
    InputFormatEntry {
        format: InputFormat::Mid,
        format_name: "mid",
        extension: "MID",
        description: "MIDI",
    },
    InputFormatEntry {
        format: InputFormat::Rtttl,
        format_name: "rtttl",
        extension: "RTTTL",
        description: "RTTTL",
    },
    InputFormatEntry {
        format: InputFormat::Grub,
        format_name: "grub",
        extension: "GRUB",
        description: "GRUB Init Tune",
    },
    InputFormatEntry {
        format: InputFormat::Musicxml,
        format_name: "musicxml",
        extension: "MUSICXML",
        description: "MusicXML",
    },
    InputFormatEntry {
        format: InputFormat::Mxl,
        format_name: "mxl",
        extension: "MXL",
        description: "MusicXML Compressed",
    },
    InputFormatEntry {
        format: InputFormat::Pgn,
        format_name: "pgn",
        extension: "PGN",
        description: "Portable Game Notation",
    },
    InputFormatEntry {
        format: InputFormat::Fen,
        format_name: "fen",
        extension: "FEN",
        description: "Forsyth–Edwards Notation",
    },
    InputFormatEntry {
        format: InputFormat::Wasm,
        format_name: "wasm",
        extension: "WASM",
        description: "WebAssembly Binary (Wasm)",
    },
    InputFormatEntry {
        format: InputFormat::Wat,
        format_name: "wat",
        extension: "WAT",
        description: "WebAssembly Text Format (WAT)",
    },
    InputFormatEntry {
        format: InputFormat::Gmd,
        format_name: "gmd",
        extension: "GMD",
        description: "GDShare Level",
    },
    InputFormatEntry {
        format: InputFormat::Gmd2,
        format_name: "gmd2",
        extension: "GMD2",
        description: "GDShare Level Archive",
    },
    InputFormatEntry {
        format: InputFormat::Gdlvl,
        format_name: "gdlvl",
        extension: "GDLVL",
        description: "Geometry Dash Level",
    },
    InputFormatEntry {
        format: InputFormat::Wad,
        format_name: "wad",
        extension: "WAD",
        description: "Doom WAD Archive",
    },
    InputFormatEntry {
        format: InputFormat::Qoa,
        format_name: "qoa",
        extension: "QOA",
        description: "QOA",
    },
    InputFormatEntry {
        format: InputFormat::Exe,
        format_name: "exe",
        extension: "EXE",
        description: "x86-64 Windows Portable Executable",
    },
    InputFormatEntry {
        format: InputFormat::Level,
        format_name: "bunlevel",
        extension: "LEVEL",
        description: "Pâquerette: Down the Bunburrows Level File",
    },
    InputFormatEntry {
        format: InputFormat::ThreeMf,
        format_name: "3mf",
        extension: "3MF",
        description: "3D Manufacturing Format",
    },
    InputFormatEntry {
        format: InputFormat::Stl,
        format_name: "stl",
        extension: "STL",
        description: "Stereolithography",
    },
    InputFormatEntry {
        format: InputFormat::Glb,
        format_name: "glb",
        extension: "GLB",
        description: "GL Transmission Format Binary",
    },
    InputFormatEntry {
        format: InputFormat::Obj,
        format_name: "obj",
        extension: "OBJ",
        description: "Wavefront OBJ",
    },
    InputFormatEntry {
        format: InputFormat::Fbx,
        format_name: "fbx",
        extension: "FBX",
        description: "Autodesk FBX",
    },
    InputFormatEntry {
        format: InputFormat::Gltf,
        format_name: "gltf",
        extension: "GLTF",
        description: "GL Transmission Format",
    },
    InputFormatEntry {
        format: InputFormat::Dae,
        format_name: "dae",
        extension: "DAE",
        description: "COLLADA",
    },
    InputFormatEntry {
        format: InputFormat::Ply,
        format_name: "ply",
        extension: "PLY",
        description: "Polygon File Format",
    },
    InputFormatEntry {
        format: InputFormat::Bbmodel,
        format_name: "bbmodel",
        extension: "BBMODEL",
        description: "Blockbench Project",
    },
    InputFormatEntry {
        format: InputFormat::Ecmap,
        format_name: "ecmap",
        extension: "ECMAP",
        description: "Editable Celaria Map",
    },
    InputFormatEntry {
        format: InputFormat::Cmap,
        format_name: "cmap",
        extension: "CMAP",
        description: "Celaria Map",
    },
    InputFormatEntry {
        format: InputFormat::Puzzle,
        format_name: "puzzle",
        extension: "PUZZLE",
        description: "Opus Magnum puzzle",
    },
    InputFormatEntry {
        format: InputFormat::Molecule,
        format_name: "molecule",
        extension: "MOLECULE",
        description: "Opus Magnum molecule",
    },
    InputFormatEntry {
        format: InputFormat::Flo,
        format_name: "flo",
        extension: "FLO",
        description: "Flo Audio",
    },
    InputFormatEntry {
        format: InputFormat::Wld,
        format_name: "wld",
        extension: "WLD",
        description: "Terraria World",
    },
    InputFormatEntry {
        format: InputFormat::Bsor,
        format_name: "bsor",
        extension: "BSOR",
        description: "Beat Saber Open Replay",
    },
    InputFormatEntry {
        format: InputFormat::Sb3,
        format_name: "sb3",
        extension: "SB3",
        description: "Scratch 3 Project",
    },
    InputFormatEntry {
        format: InputFormat::Hwpx,
        format_name: "hwpx",
        extension: "HWPX",
        description: "Hancom Office Hangul Document",
    },
    InputFormatEntry {
        format: InputFormat::Jxr,
        format_name: "jxr",
        extension: "JXR",
        description: "JPEG XR",
    },
    InputFormatEntry {
        format: InputFormat::Bat,
        format_name: "batch",
        extension: "BAT",
        description: "Windows Batch file",
    },
    InputFormatEntry {
        format: InputFormat::Sh,
        format_name: "sh",
        extension: "SH",
        description: "Shell Script",
    },
    InputFormatEntry {
        format: InputFormat::C,
        format_name: "c",
        extension: "C",
        description: "C Source File",
    },
    InputFormatEntry {
        format: InputFormat::Cpp,
        format_name: "cpp",
        extension: "CPP",
        description: "C++ Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-wasm",
        extension: "S",
        description: "WebAssembly Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-x86-64-linux",
        extension: "S",
        description: "x86-64 Linux Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-x86-linux",
        extension: "S",
        description: "x86 Linux Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-arm64-linux",
        extension: "S",
        description: "ARM64 Linux Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-arm-linux",
        extension: "S",
        description: "ARM Linux Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-riscv64-linux",
        extension: "S",
        description: "RISC-V 64-bit Linux Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-x86-64-windows",
        extension: "S",
        description: "x86-64 Windows Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-x86-windows",
        extension: "S",
        description: "x86 Windows Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-arm64-windows",
        extension: "S",
        description: "ARM64 Windows Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Asm,
        format_name: "asm-arm-windows",
        extension: "S",
        description: "ARM Windows Assembly Source File",
    },
    InputFormatEntry {
        format: InputFormat::Typst,
        format_name: "typst",
        extension: "TYP",
        description: "Typst",
    },
    InputFormatEntry {
        format: InputFormat::Dem,
        format_name: "dem",
        extension: "DEM",
        description: "Portal 2 Demo File",
    },
    InputFormatEntry {
        format: InputFormat::Mbr,
        format_name: "mbr",
        extension: "MBR",
        description: "MBR archive",
    },
    InputFormatEntry {
        format: InputFormat::Gpt,
        format_name: "gpt",
        extension: "GPT",
        description: "GPT archive",
    },
    InputFormatEntry {
        format: InputFormat::Vhd,
        format_name: "vhd",
        extension: "VHD",
        description: "VHD archive",
    },
    InputFormatEntry {
        format: InputFormat::Vhdx,
        format_name: "vhdx",
        extension: "VHDX",
        description: "VHDX archive",
    },
    InputFormatEntry {
        format: InputFormat::Vmdk,
        format_name: "vmdk",
        extension: "VMDK",
        description: "VMDK archive",
    },
    InputFormatEntry {
        format: InputFormat::Vdi,
        format_name: "vdi",
        extension: "VDI",
        description: "VDI archive",
    },
    InputFormatEntry {
        format: InputFormat::Qcow,
        format_name: "qcow",
        extension: "QCOW",
        description: "QCOW archive",
    },
    InputFormatEntry {
        format: InputFormat::Dmg,
        format_name: "dmg",
        extension: "DMG",
        description: "Dmg archive",
    },
    InputFormatEntry {
        format: InputFormat::Bruh,
        format_name: "bruh",
        extension: "BRUH",
        description: "BRUH Image",
    },
    InputFormatEntry {
        format: InputFormat::Xspf,
        format_name: "xspf",
        extension: "XSPF",
        description: "XML Shareable Playlist Format",
    },
    InputFormatEntry {
        format: InputFormat::OpenSshKey,
        format_name: "openssh-key",
        extension: "KEY",
        description: "OpenSSH private key",
    },
];

fn site_format_categories(format: &str) -> &'static [FormatCategory] {
    match format {
        "ANY" => CAT_NONE,
        "ani" | "apf" | "apng" | "ase" | "aseprite" | "avci" | "avif" | "bmp" | "bmp2" | "bmp3"
        | "cgbi-png" | "cur" | "dcm" | "dcr" | "dds" | "dng" | "dpx" | "epi" | "eps" | "eps2"
        | "eps3" | "epsf" | "epsi" | "exr" | "ff_unknown" | "fits" | "g3" | "gif87" | "group4"
        | "hdr_unknown" | "heic" | "heif" | "icns" | "ico" | "j2c" | "j2k" | "jbig2" | "jng"
        | "jp2" | "jpc" | "jpe" | "jpeg" | "jpm" | "jps" | "jpt" | "jxl" | "jxr" | "mpo"
        | "bruh" | "msl" | "ota" | "pam" | "pbm" | "pct" | "pcx" | "pdb" | "pfa" | "pfb"
        | "pfm" | "pgm" | "piskel" | "pjpeg" | "pkm" | "png" | "png00" | "png24" | "png32"
        | "png48" | "png64" | "png8" | "pnm" | "ps2" | "ps3" | "psb" | "psd" | "ptif" | "pwg"
        | "qoi" | "ras" | "rgb" | "rgba" | "rpgmvp" | "sf3" | "sgi" | "sti" | "svgz" | "tga"
        | "tiff" | "tiff64" | "vst" | "vtf" | "wbinfo" | "wbmp" | "webp" | "xbm" | "xcf"
        | "xcur" | "xpm" | "xps" => CAT_IMAGE,
        "vectordrawable" => CAT_IMAGE_VECTOR,
        "gif" | "mpc" => CAT_IMAGE_VIDEO,
        "3dostr" | "3g2" | "3gp" | "4xm" | "a64" | "aa" | "aax" | "acm" | "act" | "adf" | "ads"
        | "adx" | "aea" | "afc" | "aix" | "alias_pix" | "amrnb" | "amrwb" | "amv" | "anm"
        | "apac" | "apc" | "ape" | "apv" | "argo_asf" | "argo_brp" | "argo_cvg" | "asf"
        | "asf_o" | "asf_stream" | "ast" | "av1" | "avi" | "avm2" | "avr" | "avs" | "avs2"
        | "avs3" | "bethsoftvid" | "bfi" | "bfstm" | "bik" | "bin" | "bitpacked" | "bmv"
        | "boa" | "bonk" | "brender_pix" | "c93" | "cavsvideo" | "cdg" | "cdxl" | "cine"
        | "concat" | "dash" | "data" | "daud" | "dcstr" | "derf" | "dfa" | "dhav" | "dirac"
        | "dnxhd" | "dsf" | "dsicin" | "dss" | "dv" | "dvbsub" | "dvbtxt" | "dvd" | "dxa"
        | "ea" | "ea_cdata" | "epaf" | "evc" | "f4v" | "ffmetadata" | "fifo" | "film_cpk"
        | "filmstrip" | "flic" | "frm" | "fsb" | "fwse" | "g726" | "g726le" | "g728" | "g729"
        | "gdv" | "genh" | "gxf" | "h261" | "h263" | "h264" | "hca" | "hcom" | "hds" | "hevc"
        | "hls" | "hnm" | "hxvs" | "iamf" | "idcin" | "idf" | "iff" | "ifv" | "image2"
        | "ingenient" | "ipmovie" | "ipod" | "ipu" | "ircam" | "ismv" | "iss" | "iv8" | "ivf"
        | "ivr" | "jpegxl_anim" | "jv" | "kux" | "kvag" | "laf" | "lavfi" | "lc3" | "live_flv"
        | "lmlm4" | "loas" | "luodat" | "lvf" | "lxf" | "m2ts" | "m2v" | "m4v" | "matroska"
        | "mca" | "mcc" | "mgsts" | "mj2" | "mjpeg" | "mjpeg_2000" | "mkvtimestamp_v2" | "mlp"
        | "mlv" | "mm" | "mmf" | "mods" | "moflex" | "mov" | "mp4" | "mpc8" | "mpeg"
        | "mpeg1video" | "mpeg2video" | "mpegts" | "mpegtsraw" | "mpegvideo" | "mpjpeg" | "msf"
        | "msnwctcp" | "msp" | "mtaf" | "mts" | "mtv" | "musx" | "mv" | "mvi" | "mxf"
        | "mxf_d10" | "mxf_opatom" | "mxg" | "nc" | "nistsphere" | "nsp" | "nsv" | "null"
        | "nut" | "nuv" | "obu" | "ogv" | "osq" | "paf" | "pdv" | "pmp" | "pp_bnk" | "psp"
        | "psxstr" | "pva" | "pvf" | "qcp" | "r3d" | "rawvideo" | "rcwt" | "redspark" | "rka"
        | "rl2" | "rm" | "roq" | "rpl" | "rsd" | "rso" | "rtp" | "rtp_mpegts" | "s337m" | "sap"
        | "sbg" | "scc" | "scd" | "sdns" | "sdp" | "sdr2" | "sds" | "sdx" | "segment" | "ser"
        | "sga" | "shn" | "siff" | "simbiosis_imx" | "sln" | "smjpeg" | "smk"
        | "smoothstreaming" | "smush" | "sol" | "sox" | "spdif" | "ssegment" | "stream_segment"
        | "svag" | "svcd" | "svs" | "tak" | "tedcaptions" | "tee" | "thp" | "tiertexseq"
        | "tmv" | "truehd" | "tty" | "txd" | "ty" | "usm" | "v210" | "v210x" | "vag" | "vc1"
        | "vc1test" | "vcd" | "vividas" | "vivo" | "vmd" | "vob" | "vpk" | "vqf" | "vvc"
        | "w64" | "wady" | "wavarc" | "wc3movie" | "webm" | "webm_chunk" | "webp_anim" | "wmv"
        | "wsaud" | "wsd" | "wsvqa" | "wtv" | "wve" | "xa" | "xbin" | "xmd" | "xmv" | "xvag"
        | "xwma" | "yop" | "yuv4mpegpipe" => CAT_VIDEO,
        "667" | "669" | "aac" | "ac3" | "ac4" | "ace" | "adp" | "aiff" | "alaw" | "alp" | "amf"
        | "amr" | "ams" | "aptx" | "aptx_hd" | "au" | "binka" | "bit" | "brstm" | "c67" | "caf"
        | "cba" | "codec2" | "codec2raw" | "dbm" | "dfpwm" | "digi" | "dmf" | "dsm" | "dsym"
        | "dtm" | "dts" | "dtshd" | "eac3" | "etx" | "f32be" | "f32le" | "f64be" | "f64le"
        | "far" | "fc" | "fc13" | "fc14" | "flac" | "flo" | "fmt" | "fst" | "ftm" | "g722"
        | "g723_1" | "gdm" | "gmc" | "gsm" | "gt2" | "gtk" | "ice" | "ilbc" | "imf" | "ims"
        | "it" | "j2b" | "latm" | "m15" | "m4a" | "m4b" | "mdl" | "med" | "mid" | "mka"
        | "mmcmp" | "mms" | "mo3" | "mod" | "mp2" | "mp3" | "mptm" | "mt2" | "mtm" | "mulaw"
        | "mus" | "nst" | "oga" | "ogg" | "okt" | "oma" | "opus" | "oxm" | "plm" | "psm"
        | "pt36" | "ptm" | "puma" | "qoa" | "qta" | "rtm" | "s16be" | "s16le" | "s24be"
        | "s24le" | "s32be" | "s32le" | "s3m" | "s8" | "sbc" | "sfx" | "sfx2" | "smod" | "spx"
        | "st26" | "stk" | "stm" | "stp" | "stx" | "symmod" | "tcb" | "tta" | "u16be" | "u16le"
        | "u24be" | "u24le" | "u32be" | "u32le" | "u8" | "ult" | "umx" | "unic" | "vidc"
        | "voc" | "wav" | "wow" | "wv" | "xm" | "xmf" | "xpk" => CAT_AUDIO,
        "ppm" => CAT_IMAGE_AUDIO,
        "UTF-16 BE" | "UTF-16 LE" | "UTF-32 BE" | "UTF-32 LE" | "UTF-8 with BOM"
        | "UTF-8 without BOM" | "batch" | "context" | "fen" | "grub" | "html5" | "lrc"
        | "minecraft-lang" | "pgn" | "rst" | "rtf" | "rtttl" | "sh" | "text" | "textile"
        | "vimdoc" => CAT_TEXT,
        "bson" | "bsor" | "bunlevel" | "cgp" | "cmap" | "dem" | "ecmap" | "gdlvl" | "gmd"
        | "ics" | "ini" | "json" | "json5" | "jsonc" | "jsonl" | "litematic" | "mcmap"
        | "mcmap_grid" | "molecule" | "nbt" | "pbf" | "puzzle" | "schem" | "schematic" | "snbt"
        | "openssh-key" | "toml" | "toon" | "wld" | "xml" | "xspf" | "yaml" => CAT_DATA,
        "csv" => CAT_DATA_DOCUMENT,
        "asm-arm-linux" | "asm-arm-windows" | "asm-arm64-linux" | "asm-arm64-windows"
        | "asm-riscv64-linux" | "asm-wasm" | "asm-x86-64-linux" | "asm-x86-64-windows"
        | "asm-x86-linux" | "asm-x86-windows" | "c" | "cpp" | "cs" | "css" | "elf" | "elf-arm"
        | "elf-arm64" | "elf-riscv64" | "elf-x86" | "exe" | "exe-arm" | "exe-arm64" | "exe-x86"
        | "go" | "js" | "less" | "py" | "rs" | "scss" | "wasm" | "wat" => CAT_CODE,
        "ai"
        | "ansi"
        | "asciidoc"
        | "asciidoc_legacy"
        | "asciidoctor"
        | "azw3"
        | "bbcode"
        | "bbcode_fluxbb"
        | "bbcode_hubzilla"
        | "bbcode_phpbb"
        | "bbcode_steam"
        | "bbcode_xenforo"
        | "beamer"
        | "biblatex"
        | "bibtex"
        | "bits"
        | "chunkedhtml"
        | "commonmark"
        | "commonmark_x"
        | "creole"
        | "csljson"
        | "djot"
        | "docbook"
        | "docbook4"
        | "docbook5"
        | "docx"
        | "dokuwiki"
        | "dzslides"
        | "endnotexml"
        | "epdf"
        | "epub"
        | "epub2"
        | "epub3"
        | "fb2"
        | "fodt"
        | "gfm"
        | "haddock"
        | "html4"
        | "hwpx"
        | "icml"
        | "ipynb"
        | "jats"
        | "jats_archiving"
        | "jats_articleauthoring"
        | "jats_publishing"
        | "jira"
        | "latex"
        | "man"
        | "markdown_github"
        | "markdown_mmd"
        | "markdown_phpextra"
        | "markdown_strict"
        | "markua"
        | "mathml"
        | "mdoc"
        | "mediawiki"
        | "mobi"
        | "ms"
        | "muse"
        | "musicxml"
        | "mxl"
        | "opendocument"
        | "opml"
        | "org"
        | "pclm"
        | "pdf"
        | "pdfa"
        | "pocketmod"
        | "pod"
        | "ris"
        | "s5"
        | "slideous"
        | "slidy"
        | "t2t"
        | "tei"
        | "texinfo"
        | "tikiwiki"
        | "tsv"
        | "twiki"
        | "vimwiki"
        | "xwiki"
        | "zimwiki" => CAT_DOCUMENT,
        "pcl" | "ps" => CAT_IMAGE_DOCUMENT,
        "svg" => CAT_IMAGE_VECTOR_DOCUMENT,
        "html" | "markdown" | "odt" | "typst" | "xhtml" => CAT_TEXT_DOCUMENT,
        "xls" | "xlsx" => CAT_DOCUMENT_SPREADSHEET,
        "pptx" => CAT_DOCUMENT_PRESENTATION,
        "ods" => CAT_SPREADSHEET,
        "odp" => CAT_PRESENTATION,
        "001" | "7z" | "apfs" | "ar" | "arj" | "b64" | "brarchive" | "cab" | "cb7" | "cbr"
        | "cbt" | "cbz" | "chm" | "cpio" | "cramfs" | "dmg" | "ext" | "fat" | "gpt" | "har"
        | "hfs" | "hxs" | "ic" | "ihex" | "iso" | "kra" | "krz" | "lpimg" | "lzh" | "lzma"
        | "lzma86" | "mbr" | "mrpack" | "msi" | "mslz" | "mub" | "nsis" | "ntfs" | "pmd"
        | "qcow" | "rar" | "rpm" | "sb3" | "scap" | "simg" | "squashfs" | "tar" | "tar.bz2"
        | "tar.gz" | "tar.xz" | "tar.z" | "tar.zst" | "udf" | "vdi" | "vhd" | "vhdx" | "vmdk"
        | "wad" | "wim" | "xar" | "zip" => CAT_ARCHIVE,
        "flv" | "swf" => CAT_VIDEO_ARCHIVE,
        "apm" => CAT_AUDIO_ARCHIVE,
        "gmd2" => CAT_DATA_ARCHIVE,
        "otf" | "ttc" | "ttf" | "woff" | "woff2" => CAT_FONT,
        "3mf" | "bbmodel" | "dae" | "fbx" | "glb" | "gltf" | "obj" | "ply" | "stl" => CAT_MODEL,
        "itdb" | "sqlite3" => CAT_DATABASE,
        _ => &[],
    }
}

fn format_categories(format: OutputFormat) -> &'static [FormatCategory] {
    match format {
        OutputFormat::Ani
        | OutputFormat::Apf
        | OutputFormat::Apng
        | OutputFormat::Ase
        | OutputFormat::Aseprite
        | OutputFormat::Avif
        | OutputFormat::Bmp
        | OutputFormat::Cur
        | OutputFormat::Dds
        | OutputFormat::Dpx
        | OutputFormat::Epi
        | OutputFormat::Eps
        | OutputFormat::Exr
        | OutputFormat::Farbfeld
        | OutputFormat::Fits
        | OutputFormat::G3
        | OutputFormat::Gif87
        | OutputFormat::Group4
        | OutputFormat::Hdr
        | OutputFormat::Icns
        | OutputFormat::Ico
        | OutputFormat::J2c
        | OutputFormat::J2k
        | OutputFormat::Jng
        | OutputFormat::Jp2
        | OutputFormat::Jpc
        | OutputFormat::Jpeg
        | OutputFormat::Jpm
        | OutputFormat::Jps
        | OutputFormat::Jpt
        | OutputFormat::Jxl
        | OutputFormat::Otb
        | OutputFormat::Pam
        | OutputFormat::Pbm
        | OutputFormat::Pct
        | OutputFormat::Pcx
        | OutputFormat::Pdb
        | OutputFormat::Pfm
        | OutputFormat::Pgm
        | OutputFormat::Pkm
        | OutputFormat::Png
        | OutputFormat::Pnm
        | OutputFormat::Psb
        | OutputFormat::Psd
        | OutputFormat::Ptif
        | OutputFormat::Pwg
        | OutputFormat::Qoi
        | OutputFormat::Ras
        | OutputFormat::Rgb
        | OutputFormat::Rgba
        | OutputFormat::Sf3
        | OutputFormat::Sgi
        | OutputFormat::Svgz
        | OutputFormat::Tga
        | OutputFormat::Tiff
        | OutputFormat::Vst
        | OutputFormat::Wbmp
        | OutputFormat::Webp
        | OutputFormat::Xbm
        | OutputFormat::Xpm
        | OutputFormat::Bruh
        | OutputFormat::GoldSrcBmp => CAT_IMAGE,
        OutputFormat::Gif | OutputFormat::Mpc => CAT_IMAGE_VIDEO,
        OutputFormat::Amv
        | OutputFormat::Asf
        | OutputFormat::Avi
        | OutputFormat::Avs2
        | OutputFormat::Avs3
        | OutputFormat::CavsVideo
        | OutputFormat::Dirac
        | OutputFormat::Dnxhd
        | OutputFormat::Dv
        | OutputFormat::Evc
        | OutputFormat::F4v
        | OutputFormat::Gxf
        | OutputFormat::H261
        | OutputFormat::H263
        | OutputFormat::H264
        | OutputFormat::Hevc
        | OutputFormat::M4v
        | OutputFormat::Mjpg
        | OutputFormat::Mkv
        | OutputFormat::Mov
        | OutputFormat::Mp4
        | OutputFormat::Mpeg2Video
        | OutputFormat::Mpg
        | OutputFormat::Mxf
        | OutputFormat::MxfD10
        | OutputFormat::Nut
        | OutputFormat::Ogv
        | OutputFormat::Rm
        | OutputFormat::Roq
        | OutputFormat::ThreeG2
        | OutputFormat::ThreeGp
        | OutputFormat::Ts
        | OutputFormat::Vc1
        | OutputFormat::Vob
        | OutputFormat::Vvc
        | OutputFormat::Webm
        | OutputFormat::Wmv
        | OutputFormat::Wtv
        | OutputFormat::Yuv4MpegPipe => CAT_VIDEO,
        OutputFormat::Aac
        | OutputFormat::Ac3
        | OutputFormat::Aiff
        | OutputFormat::Au
        | OutputFormat::Flac
        | OutputFormat::Flo
        | OutputFormat::M4a
        | OutputFormat::Mid
        | OutputFormat::Mp3
        | OutputFormat::Ogg
        | OutputFormat::Opus
        | OutputFormat::Qoa
        | OutputFormat::Wav => CAT_AUDIO,
        OutputFormat::Ppm => CAT_IMAGE_AUDIO,
        OutputFormat::Bat
        | OutputFormat::Fen
        | OutputFormat::Grub
        | OutputFormat::Lang
        | OutputFormat::Pgn
        | OutputFormat::Rst
        | OutputFormat::Rtf
        | OutputFormat::Rtttl
        | OutputFormat::Sh
        | OutputFormat::Text
        | OutputFormat::TextUtf16Be
        | OutputFormat::TextUtf16Le
        | OutputFormat::TextUtf32Be
        | OutputFormat::TextUtf32Le
        | OutputFormat::TextUtf1
        | OutputFormat::TextUtf7
        | OutputFormat::TextUtf8Bom
        | OutputFormat::TextUtf8Mod
        | OutputFormat::TextUtf8NoBom
        | OutputFormat::TextUtfEBCDIC
        | OutputFormat::Textile => CAT_TEXT,
        OutputFormat::Bson
        | OutputFormat::Cgp
        | OutputFormat::Ecmap
        | OutputFormat::Gdlvl
        | OutputFormat::Gmd
        | OutputFormat::Ics
        | OutputFormat::Ini
        | OutputFormat::Json
        | OutputFormat::Json5
        | OutputFormat::Jsonc
        | OutputFormat::Jsonl
        | OutputFormat::Jspf
        | OutputFormat::Litematic
        | OutputFormat::Mcmap
        | OutputFormat::Molecule
        | OutputFormat::Nbt
        | OutputFormat::Pbf
        | OutputFormat::Ppk
        | OutputFormat::Puzzle
        | OutputFormat::Schem
        | OutputFormat::Schematic
        | OutputFormat::Snbt
        | OutputFormat::Toml
        | OutputFormat::Toon
        | OutputFormat::Xml
        | OutputFormat::Yaml => CAT_DATA,
        OutputFormat::Csv => CAT_DATA_DOCUMENT,
        OutputFormat::Asm
        | OutputFormat::C
        | OutputFormat::Cpp
        | OutputFormat::Cs
        | OutputFormat::Css
        | OutputFormat::Elf
        | OutputFormat::Exe
        | OutputFormat::Go
        | OutputFormat::Js
        | OutputFormat::Py
        | OutputFormat::Rs
        | OutputFormat::Wasm
        | OutputFormat::Wat => CAT_CODE,
        OutputFormat::Ai
        | OutputFormat::Ansi
        | OutputFormat::AsciiDoc
        | OutputFormat::Azw3
        | OutputFormat::Bbcode
        | OutputFormat::Bibtex
        | OutputFormat::Djot
        | OutputFormat::Docx
        | OutputFormat::DokuWiki
        | OutputFormat::Epub
        | OutputFormat::Fb2
        | OutputFormat::Fodt
        | OutputFormat::Haddock
        | OutputFormat::Icml
        | OutputFormat::Ipynb
        | OutputFormat::Jira
        | OutputFormat::Latex
        | OutputFormat::Man
        | OutputFormat::Markua
        | OutputFormat::Mathml
        | OutputFormat::Mobi
        | OutputFormat::Ms
        | OutputFormat::Muse
        | OutputFormat::Opml
        | OutputFormat::Org
        | OutputFormat::Pclm
        | OutputFormat::Pdf
        | OutputFormat::T2t
        | OutputFormat::Texi
        | OutputFormat::Wiki
        | OutputFormat::Xwiki
        | OutputFormat::Zimwiki => CAT_DOCUMENT,
        OutputFormat::Pcl | OutputFormat::Ps => CAT_IMAGE_DOCUMENT,
        OutputFormat::Svg => CAT_IMAGE_VECTOR_DOCUMENT,
        OutputFormat::Html | OutputFormat::Markdown | OutputFormat::Odt | OutputFormat::Typst => {
            CAT_TEXT_DOCUMENT
        }
        OutputFormat::Xlsx => CAT_DOCUMENT_SPREADSHEET,
        OutputFormat::Pptx => CAT_DOCUMENT_PRESENTATION,
        OutputFormat::Brarchive
        | OutputFormat::Bz2
        | OutputFormat::Cb7
        | OutputFormat::Cbt
        | OutputFormat::Cbz
        | OutputFormat::Dmg
        | OutputFormat::Gpt
        | OutputFormat::Gzip
        | OutputFormat::Ic
        | OutputFormat::Lzh
        | OutputFormat::Mbr
        | OutputFormat::Qcow
        | OutputFormat::Sb3
        | OutputFormat::SevenZip
        | OutputFormat::Tar
        | OutputFormat::TarGz
        | OutputFormat::Vdi
        | OutputFormat::Vhd
        | OutputFormat::Vhdx
        | OutputFormat::Vmdk
        | OutputFormat::Wad
        | OutputFormat::Wim
        | OutputFormat::Xz
        | OutputFormat::Zip => CAT_ARCHIVE,
        OutputFormat::Flv | OutputFormat::Swf => CAT_VIDEO_ARCHIVE,
        OutputFormat::Gmd2 => CAT_DATA_ARCHIVE,
        OutputFormat::Otf | OutputFormat::Ttf | OutputFormat::Woff | OutputFormat::Woff2 => {
            CAT_FONT
        }
        OutputFormat::Glb | OutputFormat::Obj | OutputFormat::Ply | OutputFormat::Stl => CAT_MODEL,
        OutputFormat::Sqlite => CAT_DATABASE,
        OutputFormat::Ffmpeg(format) => match format {
            FfmpegFormat::Adx
            | FfmpegFormat::Aea
            | FfmpegFormat::ArgoAsf
            | FfmpegFormat::ArgoCvg
            | FfmpegFormat::Ast
            | FfmpegFormat::Daud
            | FfmpegFormat::Iamf
            | FfmpegFormat::Ircam
            | FfmpegFormat::Kvag
            | FfmpegFormat::Lc3
            | FfmpegFormat::Mlp
            | FfmpegFormat::Mmf
            | FfmpegFormat::Rso
            | FfmpegFormat::Sox
            | FfmpegFormat::Spdif
            | FfmpegFormat::Truehd
            | FfmpegFormat::W64
            | FfmpegFormat::Wsaud => CAT_VIDEO,
            FfmpegFormat::Apm => CAT_AUDIO_ARCHIVE,
            _ => match format.spec().kind {
                FfmpegKind::Image => CAT_IMAGE,
                FfmpegKind::Audio => CAT_AUDIO,
                FfmpegKind::Video | FfmpegKind::Subtitle => CAT_VIDEO,
            },
        },
    }
}

#[derive(Clone, Copy)]
enum FormatCell {
    Input(&'static InputFormatEntry),
    Output(OutputFormat),
}

impl FormatCell {
    fn icon(self) -> FormatIcon {
        match self {
            Self::Input(entry) => icons::for_input(entry.format),
            Self::Output(format) => icons::for_output(format),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Input(entry) => entry.extension,
            Self::Output(format) => format_extension(format),
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Input(entry) => entry.description,
            Self::Output(format) => format_description(format),
        }
    }

    fn accessible_label(self) -> String {
        format!(".{}, {}", self.extension(), self.description())
    }
}

fn format_extension(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Png => "PNG",
        OutputFormat::Jpeg => "JPG",
        OutputFormat::Webp => "WEBP",
        OutputFormat::Gif => "GIF",
        OutputFormat::Apng => "APNG",
        OutputFormat::Jxl => "JXL",
        OutputFormat::Avif => "AVIF",
        OutputFormat::Gif87 => "GIF87",
        OutputFormat::Jng => "JNG",
        OutputFormat::Dds => "DDS",
        OutputFormat::Psd => "PSD",
        OutputFormat::Icns => "ICNS",
        OutputFormat::Cur => "CUR",
        OutputFormat::Bmp => "BMP",
        OutputFormat::Tiff => "TIFF",
        OutputFormat::Ico => "ICO",
        OutputFormat::Ppm => "PPM",
        OutputFormat::Pbm => "PBM",
        OutputFormat::Pgm => "PGM",
        OutputFormat::Pam => "PAM",
        OutputFormat::Tga => "TGA",
        OutputFormat::Qoi => "QOI",
        OutputFormat::Hdr => "HDR",
        OutputFormat::Farbfeld => "FF",
        OutputFormat::Exr => "EXR",
        OutputFormat::Jp2 => "JP2",
        OutputFormat::J2k => "J2K",
        OutputFormat::J2c => "J2C",
        OutputFormat::Jpc => "JPC",
        OutputFormat::Jpm => "JPM",
        OutputFormat::Jpt => "JPT",
        OutputFormat::Jps => "JPS",
        OutputFormat::Pcx => "PCX",
        OutputFormat::Xpm => "XPM",
        OutputFormat::Xbm => "XBM",
        OutputFormat::Wbmp => "WBMP",
        OutputFormat::Vst => "VST",
        OutputFormat::Sgi => "SGI",
        OutputFormat::Sf3 => "SF3",
        OutputFormat::Rgb => "RGB",
        OutputFormat::Ras => "RAS",
        OutputFormat::Ptif => "PTIF",
        OutputFormat::Psb => "PSB",
        OutputFormat::Pfm => "PFM",
        OutputFormat::Pdb => "PDB",
        OutputFormat::Pct => "PCT",
        OutputFormat::G3 => "G3",
        OutputFormat::Group4 => "GROUP4",
        OutputFormat::Dpx => "DPX",
        OutputFormat::Aseprite => "ASEPRITE",
        OutputFormat::Ase => "ASE",
        OutputFormat::Fits => "FITS",
        OutputFormat::Ani => "ANI",
        OutputFormat::Pnm => "PNM",
        OutputFormat::Pkm => "PKM",
        OutputFormat::Pdf => "PDF",
        OutputFormat::Pclm => "PCLM",
        OutputFormat::Pwg => "PWG",
        OutputFormat::Ai => "AI",
        OutputFormat::Latex => "TEX",
        OutputFormat::Rtf => "RTF",
        OutputFormat::Bbcode => "BBCODE",
        OutputFormat::Text => "TXT",
        OutputFormat::TextUtf8NoBom => "UTF8",
        OutputFormat::TextUtf8Bom => "UTF8 BOM",
        OutputFormat::TextUtf16Le => "UTF16LE",
        OutputFormat::TextUtf16Be => "UTF16BE",
        OutputFormat::TextUtf32Le => "UTF32LE",
        OutputFormat::TextUtf32Be => "UTF32BE",
        OutputFormat::TextUtf1 => "UTF-1",
        OutputFormat::TextUtf7 => "UTF-7",
        OutputFormat::TextUtf8Mod => "UTF8MOD",
        OutputFormat::TextUtfEBCDIC => "UTFEBCDIC",
        OutputFormat::Csv => "CSV",
        OutputFormat::Json => "JSON",
        OutputFormat::Xml => "XML",
        OutputFormat::Yaml => "YAML",
        OutputFormat::Toml => "TOML",
        OutputFormat::Json5 => "JSON5",
        OutputFormat::Jsonc => "JSONC",
        OutputFormat::Ini => "INI",
        OutputFormat::Jsonl => "JSONL",
        OutputFormat::Bson => "BSON",
        OutputFormat::Toon => "TOON",
        OutputFormat::Pbf => "PBF",
        OutputFormat::Lang => "LANG",
        OutputFormat::Css => "CSS",
        OutputFormat::Sqlite => "DB",
        OutputFormat::Bat => "BAT",
        OutputFormat::C => "C",
        OutputFormat::Cpp => "CPP",
        OutputFormat::Cs => "CS",
        OutputFormat::Go => "GO",
        OutputFormat::Js => "JS",
        OutputFormat::Py => "PY",
        OutputFormat::Rs => "RS",
        OutputFormat::Sh => "SH",
        OutputFormat::Asm => "S",
        OutputFormat::Wav => "WAV",
        OutputFormat::Flac => "FLAC",
        OutputFormat::Aiff => "AIFF",
        OutputFormat::Au => "AU",
        OutputFormat::Opus => "OPUS",
        OutputFormat::Mp3 => "MP3",
        OutputFormat::Ogg => "OGG",
        OutputFormat::M4a => "M4A",
        OutputFormat::Aac => "AAC",
        OutputFormat::Ac3 => "AC3",
        OutputFormat::Zip => "ZIP",
        OutputFormat::Tar => "TAR",
        OutputFormat::TarGz => "TAR.GZ",
        OutputFormat::Gzip => "GZ",
        OutputFormat::Cbz => "CBZ",
        OutputFormat::Brarchive => "BRARCHIVE",
        OutputFormat::Cbt => "CBT",
        OutputFormat::Cb7 => "CB7",
        OutputFormat::Wim => "WIM",
        OutputFormat::SevenZip => "7Z",
        OutputFormat::Bz2 => "BZ2",
        OutputFormat::Xz => "XZ",
        OutputFormat::Mp4 => "MP4",
        OutputFormat::Webm => "WEBM",
        OutputFormat::Mov => "MOV",
        OutputFormat::Avi => "AVI",
        OutputFormat::Mkv => "MKV",
        OutputFormat::Wmv => "WMV",
        OutputFormat::Flv => "FLV",
        OutputFormat::Mpg => "MPG",
        OutputFormat::Ts => "TS",
        OutputFormat::Ogv => "OGV",
        OutputFormat::ThreeGp => "3GP",
        OutputFormat::ThreeG2 => "3G2",
        OutputFormat::Hevc => "HEVC",
        OutputFormat::H264 => "H264",
        OutputFormat::M4v => "M4V",
        OutputFormat::Vob => "VOB",
        OutputFormat::Mxf => "MXF",
        OutputFormat::Asf => "ASF",
        OutputFormat::Wtv => "WTV",
        OutputFormat::F4v => "F4V",
        OutputFormat::Dv => "DV",
        OutputFormat::Mjpg => "MJPG",
        OutputFormat::Mpeg2Video => "MPEG2VIDEO",
        OutputFormat::Vc1 => "VC1",
        OutputFormat::Vvc => "VVC",
        OutputFormat::Avs2 => "AVS2",
        OutputFormat::Avs3 => "AVS3",
        OutputFormat::CavsVideo => "CAVSVIDEO",
        OutputFormat::Dirac => "DIRAC",
        OutputFormat::Dnxhd => "DNXHD",
        OutputFormat::Evc => "EVC",
        OutputFormat::H261 => "H261",
        OutputFormat::H263 => "H263",
        OutputFormat::Nut => "NUT",
        OutputFormat::Rm => "RM",
        OutputFormat::Roq => "ROQ",
        OutputFormat::Swf => "SWF",
        OutputFormat::Yuv4MpegPipe => "YUV4MPEGPIPE",
        OutputFormat::Gxf => "GXF",
        OutputFormat::MxfD10 => "MXF_D10",
        OutputFormat::Amv => "AMV",
        OutputFormat::Ttf => "TTF",
        OutputFormat::Otf => "OTF",
        OutputFormat::Woff => "WOFF",
        OutputFormat::Woff2 => "WOFF2",
        OutputFormat::Svg => "SVG",
        OutputFormat::Svgz => "SVGZ",
        OutputFormat::Eps => "EPS",
        OutputFormat::Ps => "PS",
        OutputFormat::Epi => "EPI",
        OutputFormat::Pcl => "PCL",
        OutputFormat::Mpc => "MPC",
        OutputFormat::Epub => "EPUB",
        OutputFormat::Mobi => "MOBI",
        OutputFormat::Azw3 => "AZW3",
        OutputFormat::Html => "HTML",
        OutputFormat::Markdown => "MD",
        OutputFormat::Docx => "DOCX",
        OutputFormat::Pptx => "PPTX",
        OutputFormat::Xlsx => "XLSX",
        OutputFormat::Man => "1",
        OutputFormat::AsciiDoc => "ADOC",
        OutputFormat::Ansi => "ANSI",
        OutputFormat::Bibtex => "BIB",
        OutputFormat::Djot => "DJ",
        OutputFormat::DokuWiki => "DOKUWIKI",
        OutputFormat::Fb2 => "FB2",
        OutputFormat::Fodt => "FODT",
        OutputFormat::Haddock => "HADDOCK",
        OutputFormat::Icml => "ICML",
        OutputFormat::Ipynb => "IPYNB",
        OutputFormat::Jira => "JIRA",
        OutputFormat::Markua => "MARKUA",
        OutputFormat::Mathml => "MML",
        OutputFormat::Ms => "MS",
        OutputFormat::Muse => "MUSE",
        OutputFormat::Odt => "ODT",
        OutputFormat::Opml => "OPML",
        OutputFormat::Org => "ORG",
        OutputFormat::Rst => "RST",
        OutputFormat::T2t => "T2T",
        OutputFormat::Texi => "TEXI",
        OutputFormat::Textile => "TEXTILE",
        OutputFormat::Typst => "TYP",
        OutputFormat::Wiki => "WIKI",
        OutputFormat::Xwiki => "XWIKI",
        OutputFormat::Zimwiki => "ZIMWIKI",
        OutputFormat::Rgba => "RGBA",
        OutputFormat::Apf => "APF",
        OutputFormat::Otb => "OTB",
        OutputFormat::Nbt => "NBT",
        OutputFormat::Snbt => "SNBT",
        OutputFormat::Schematic => "SCHEMATIC",
        OutputFormat::Schem => "SCHEM",
        OutputFormat::Litematic => "LITEMATIC",
        OutputFormat::Mcmap => "DAT",
        OutputFormat::Mid => "MID",
        OutputFormat::Rtttl => "RTTTL",
        OutputFormat::Grub => "GRUB",
        OutputFormat::Pgn => "PGN",
        OutputFormat::Fen => "FEN",
        OutputFormat::Wasm => "WASM",
        OutputFormat::Wat => "WAT",
        OutputFormat::Gmd => "GMD",
        OutputFormat::Gmd2 => "GMD2",
        OutputFormat::Gdlvl => "GDLVL",
        OutputFormat::Wad => "WAD",
        OutputFormat::Ic => "IC",
        OutputFormat::Cgp => "CGP",
        OutputFormat::Ics => "ICS",
        OutputFormat::Qoa => "QOA",
        OutputFormat::Stl => "STL",
        OutputFormat::Obj => "OBJ",
        OutputFormat::Glb => "GLB",
        OutputFormat::Ply => "PLY",
        OutputFormat::Ecmap => "ECMAP",
        OutputFormat::Puzzle => "PUZZLE",
        OutputFormat::Molecule => "MOLECULE",
        OutputFormat::Flo => "FLO",
        OutputFormat::Sb3 => "SB3",
        OutputFormat::Exe => "EXE",
        OutputFormat::Elf => "ELF",
        OutputFormat::Lzh => "LZH",
        OutputFormat::Mbr => "MBR",
        OutputFormat::Gpt => "GPT",
        OutputFormat::Vhd => "VHD",
        OutputFormat::Vhdx => "VHDX",
        OutputFormat::Vmdk => "VMDK",
        OutputFormat::Vdi => "VDI",
        OutputFormat::Qcow => "QCOW",
        OutputFormat::Dmg => "DMG",
        OutputFormat::Bruh => "BRUH",
        OutputFormat::GoldSrcBmp => "BMP",
        OutputFormat::Jspf => "JSPF",
        OutputFormat::Ppk => "PPK",
        OutputFormat::Ffmpeg(format) => format.spec().extension_upper,
    }
}

fn format_description(format: OutputFormat) -> &'static str {
    match format {
        OutputFormat::Png => "Portable Network Graphics",
        OutputFormat::Jpeg => "Joint Photographic Experts Group JFIF",
        OutputFormat::Webp => "WebP",
        OutputFormat::Gif => "CompuServe Graphics Interchange Format (GIF)",
        OutputFormat::Apng => "Animated Portable Network Graphics",
        OutputFormat::Jxl => "JPEG XL (ISO/IEC 18181)",
        OutputFormat::Avif => "AV1 Image File Format",
        OutputFormat::Gif87 => "CompuServe Graphics Interchange Format (GIF)",
        OutputFormat::Jng => "JPEG Network Graphics",
        OutputFormat::Dds => "Microsoft DirectDraw Surface",
        OutputFormat::Psd => "Adobe Photoshop bitmap",
        OutputFormat::Icns => "Apple Icon Image",
        OutputFormat::Cur => "Microsoft Windows CUR",
        OutputFormat::Bmp => "Microsoft Windows bitmap image",
        OutputFormat::Tiff => "Tagged Image File Format",
        OutputFormat::Ico => "Microsoft Windows ICO",
        OutputFormat::Ppm => "Portable pixmap format (color)",
        OutputFormat::Pbm => "Portable bitmap format (black and white)",
        OutputFormat::Pgm => "Portable graymap format (gray scale)",
        OutputFormat::Pam => "Common 2-dimensional bitmap format",
        OutputFormat::Tga => "Truevision Targa image",
        OutputFormat::Qoi => "Quite OK Image",
        OutputFormat::Hdr => "Radiance HDR image",
        OutputFormat::Farbfeld => "Farbfeld image",
        OutputFormat::Exr => "High Dynamic-range (HDR)",
        OutputFormat::Jp2 => "JPEG-2000 File Format Syntax",
        OutputFormat::J2k => "JPEG-2000 Code Stream Syntax",
        OutputFormat::J2c => "JPEG-2000 Code Stream Syntax",
        OutputFormat::Jpc => "JPEG-2000 Code Stream Syntax",
        OutputFormat::Jpm => "JPEG-2000 File Format Syntax",
        OutputFormat::Jpt => "JPEG-2000 File Format Syntax",
        OutputFormat::Jps => "Joint Photographic Experts Group JFIF",
        OutputFormat::Pcx => "ZSoft IBM PC Paintbrush",
        OutputFormat::Xpm => "X Windows system pixmap (color)",
        OutputFormat::Xbm => "X Windows system bitmap (black and white)",
        OutputFormat::Wbmp => "Wireless Bitmap (level 0) image",
        OutputFormat::Vst => "Microsoft Visio Template",
        OutputFormat::Sgi => "Irix RGB image",
        OutputFormat::Sf3 => "Simple File Format Family Images",
        OutputFormat::Rgb => "Raw red, green, and blue samples",
        OutputFormat::Ras => "SUN Rasterfile",
        OutputFormat::Ptif => "Pyramid encoded TIFF",
        OutputFormat::Psb => "Adobe Large Document Format",
        OutputFormat::Pfm => "Portable float format",
        OutputFormat::Pdb => "Palm Database ImageViewer Format",
        OutputFormat::Pct => "Apple Macintosh QuickDraw/PICT",
        OutputFormat::G3 => "Group 3 FAX",
        OutputFormat::Group4 => "Raw CCITT Group4",
        OutputFormat::Dpx => "SMPTE 268M-2003 (DPX 2.0)",
        OutputFormat::Aseprite => "Aseprite Sprite Format",
        OutputFormat::Ase => "Aseprite Sprite Format",
        OutputFormat::Fits => "Flexible Image Transport System",
        OutputFormat::Ani => "Microsoft Windows ANI",
        OutputFormat::Pnm => "Portable anymap",
        OutputFormat::Pkm => "Portable arbitrary map (CMYK)",
        OutputFormat::Pdf => "Portable Document Format",
        OutputFormat::Pclm => "PCLm printer raster document",
        OutputFormat::Pwg => "PWG printer raster document",
        OutputFormat::Ai => "Adobe Illustrator CS2",
        OutputFormat::Latex => "LaTeX",
        OutputFormat::Rtf => "Rich Text Format",
        OutputFormat::Bbcode => "BBCode",
        OutputFormat::Text => "Plain Text",
        OutputFormat::TextUtf8NoBom => "Plain Text (UTF-8 without BOM)",
        OutputFormat::TextUtf8Bom => "Plain Text (UTF-8 with BOM)",
        OutputFormat::TextUtf16Le => "Plain Text (UTF-16 LE)",
        OutputFormat::TextUtf16Be => "Plain Text (UTF-16 BE)",
        OutputFormat::TextUtf32Le => "Plain Text (UTF-32 LE)",
        OutputFormat::TextUtf32Be => "Plain Text (UTF-32 BE)",
        OutputFormat::TextUtf1 => "Plain Text (UTF-1)",
        OutputFormat::TextUtf7 => "Plain Text (UTF-7)",
        OutputFormat::TextUtf8Mod => "Plain Text (UTF-8-Mod)",
        OutputFormat::TextUtfEBCDIC => "Plain Text (UTF-EBCDIC)",
        OutputFormat::Csv => "Comma Separated Values",
        OutputFormat::Json => "JavaScript Object Notation",
        OutputFormat::Xml => "Extensible Markup Language",
        OutputFormat::Yaml => "YAML Ain't Markup Language",
        OutputFormat::Toml => "Tom's Obvious, Minimal Language",
        OutputFormat::Json5 => "JSON5",
        OutputFormat::Jsonc => "JSON Comments",
        OutputFormat::Ini => "Initialization file",
        OutputFormat::Jsonl => "JSON Lines",
        OutputFormat::Bson => "Binary JSON",
        OutputFormat::Toon => "Token-Oriented Object Notation",
        OutputFormat::Pbf => "Protobuf Binary Format",
        OutputFormat::Lang => "Minecraft Language Localization File",
        OutputFormat::Css => "CSS Stylesheet",
        OutputFormat::Sqlite => "SQLite3",
        OutputFormat::Bat => "Windows Batch file",
        OutputFormat::C => "C Source File",
        OutputFormat::Cpp => "C++ Source File",
        OutputFormat::Cs => "C# Source File",
        OutputFormat::Go => "Go Source File",
        OutputFormat::Js => "Javascript Source File",
        OutputFormat::Py => "Python Script",
        OutputFormat::Rs => "Rust Source File",
        OutputFormat::Sh => "Shell Script",
        OutputFormat::Asm => "Assembly Source File",
        OutputFormat::Wav => "Waveform Audio File Format",
        OutputFormat::Flac => "Free Lossless Audio Codec",
        OutputFormat::Aiff => "Audio IFF",
        OutputFormat::Au => "Sun AU",
        OutputFormat::Opus => "Ogg Opus",
        OutputFormat::Mp3 => "MP3 Audio",
        OutputFormat::Ogg => "Ogg Audio",
        OutputFormat::M4a => "MPEG-4 Audio",
        OutputFormat::Aac => "raw ADTS AAC (Advanced Audio Coding)",
        OutputFormat::Ac3 => "raw AC-3",
        OutputFormat::Zip => "ZIP Archive",
        OutputFormat::Tar => "Tape Archive",
        OutputFormat::TarGz => "gzip compressed tar archive",
        OutputFormat::Gzip => "GZIP compressed file",
        OutputFormat::Cbz => "Comic Book Archive (ZIP)",
        OutputFormat::Brarchive => "Minecraft Bedrock archive",
        OutputFormat::Cbt => "Comic book archive (CBT)",
        OutputFormat::Cb7 => "Comic book archive (CB7)",
        OutputFormat::Wim => "Windows Imaging Format archive",
        OutputFormat::Mp4 => "MPEG-4 Part 14",
        OutputFormat::Webm => "Matroska / WebM / webm",
        OutputFormat::Mov => "QuickTime / MOV",
        OutputFormat::Avi => "AVI (Audio Video Interleaved)",
        OutputFormat::Mkv => "Matroska / WebM",
        OutputFormat::Wmv => "Windows Media Video",
        OutputFormat::Flv => "FLV (Flash Video)",
        OutputFormat::Mpg => "MPEG-1 Systems / MPEG program stream",
        OutputFormat::Ts => "MPEG-TS (MPEG-2 Transport Stream)",
        OutputFormat::Ogv => "Ogg Video",
        OutputFormat::ThreeGp => "3GPP Multimedia Container",
        OutputFormat::ThreeG2 => "3GPP2 Multimedia Container",
        OutputFormat::Hevc => "raw HEVC video",
        OutputFormat::H264 => "raw H.264 video",
        OutputFormat::M4v => "raw MPEG-4 video",
        OutputFormat::Vob => "MPEG-2 PS (VOB)",
        OutputFormat::Mxf => "MXF (Material eXchange Format)",
        OutputFormat::Asf => "Windows Media Video (WMV)",
        OutputFormat::Wtv => "Windows Television (WTV)",
        OutputFormat::F4v => "F4V Adobe Flash Video",
        OutputFormat::Dv => "DV (Digital Video)",
        OutputFormat::Mjpg => "raw MJPEG video",
        OutputFormat::Mpeg2Video => "raw MPEG-2 video",
        OutputFormat::Vc1 => "raw VC-1 video",
        OutputFormat::Vvc => "raw H.266/VVC video",
        OutputFormat::Avs2 => "raw AVS2-P2/IEEE1857.4 video",
        OutputFormat::Avs3 => "AVS3-P2/IEEE1857.10",
        OutputFormat::CavsVideo => "raw Chinese AVS (Audio Video Standard) video",
        OutputFormat::Dirac => "raw Dirac",
        OutputFormat::Dnxhd => "raw DNxHD (SMPTE VC-3)",
        OutputFormat::Evc => "raw EVC video",
        OutputFormat::H261 => "raw H.261",
        OutputFormat::H263 => "raw H.263",
        OutputFormat::Nut => "NUT",
        OutputFormat::Rm => "RealMedia",
        OutputFormat::Roq => "raw id RoQ",
        OutputFormat::Swf => "SWF (ShockWave Flash)",
        OutputFormat::Yuv4MpegPipe => "YUV4MPEG pipe",
        OutputFormat::Gxf => "GXF (General eXchange Format)",
        OutputFormat::MxfD10 => "MXF (Material eXchange Format) D-10 Mapping",
        OutputFormat::Amv => "AMV",
        OutputFormat::Ttf => "TrueType Font",
        OutputFormat::Otf => "OpenType Font",
        OutputFormat::Woff => "Web Open Font Format",
        OutputFormat::Woff2 => "Web Open Font Format 2.0",
        OutputFormat::SevenZip => "7z archive",
        OutputFormat::Bz2 => "Bzip2-compressed TAR archive",
        OutputFormat::Xz => "XZ-compressed TAR archive",
        OutputFormat::Svg => "Scalable Vector Graphics",
        OutputFormat::Svgz => "Compressed Scalable Vector Graphics",
        OutputFormat::Eps => "Encapsulated PostScript",
        OutputFormat::Ps => "PostScript",
        OutputFormat::Epi => "Encapsulated PostScript Interchange format",
        OutputFormat::Pcl => "Printer Control Language",
        OutputFormat::Mpc => "Magick Pixel Cache image format",
        OutputFormat::Epub => "Electronic Publication",
        OutputFormat::Mobi => "Mobipocket e-book",
        OutputFormat::Azw3 => "Amazon Kindle Format 8",
        OutputFormat::Html => "Hypertext Markup Language",
        OutputFormat::Markdown => "Markdown Document",
        OutputFormat::Docx => "WordprocessingML Document",
        OutputFormat::Pptx => "PresentationML Presentation",
        OutputFormat::Xlsx => "SpreadsheetML Workbook",
        OutputFormat::Man
        | OutputFormat::AsciiDoc
        | OutputFormat::Ansi
        | OutputFormat::Bibtex
        | OutputFormat::Djot
        | OutputFormat::DokuWiki
        | OutputFormat::Fb2
        | OutputFormat::Fodt
        | OutputFormat::Haddock
        | OutputFormat::Icml
        | OutputFormat::Ipynb
        | OutputFormat::Jira
        | OutputFormat::Markua
        | OutputFormat::Mathml
        | OutputFormat::Ms
        | OutputFormat::Muse
        | OutputFormat::Odt
        | OutputFormat::Opml
        | OutputFormat::Org
        | OutputFormat::Rst
        | OutputFormat::T2t
        | OutputFormat::Texi
        | OutputFormat::Textile
        | OutputFormat::Typst
        | OutputFormat::Wiki
        | OutputFormat::Xwiki
        | OutputFormat::Zimwiki => format.label(),
        OutputFormat::Rgba => "Raw RGBA image",
        OutputFormat::Apf => "Aperture Picture Format image",
        OutputFormat::Otb => "Over The Air bitmap image",
        OutputFormat::Nbt => "Minecraft NBT data",
        OutputFormat::Snbt => "Minecraft SNBT data",
        OutputFormat::Schematic => "Minecraft schematic",
        OutputFormat::Schem => "Sponge schematic",
        OutputFormat::Litematic => "Litematica schematic",
        OutputFormat::Mcmap => "Minecraft map file",
        OutputFormat::Mid => "MIDI audio",
        OutputFormat::Rtttl => "RTTTL ringtone",
        OutputFormat::Grub => "GRUB init tune",
        OutputFormat::Pgn => "Portable Game Notation",
        OutputFormat::Fen => "Forsyth-Edwards Notation",
        OutputFormat::Wasm => "WebAssembly binary",
        OutputFormat::Wat => "WebAssembly text",
        OutputFormat::Gmd => "Geometry Dash level",
        OutputFormat::Gmd2 => "Geometry Dash level archive",
        OutputFormat::Gdlvl => "Geometry Dash compressed level",
        OutputFormat::Wad => "Doom WAD archive",
        OutputFormat::Ic => "Infinite Craft save",
        OutputFormat::Cgp => "ULTRAKILL CyberGrind pattern",
        OutputFormat::Ics => "iCalendar file",
        OutputFormat::Qoa => "Quite OK Audio",
        OutputFormat::Stl => "Stereolithography",
        OutputFormat::Obj => "Wavefront OBJ",
        OutputFormat::Glb => "GL Transmission Format Binary",
        OutputFormat::Ply => "Polygon File Format",
        OutputFormat::Ecmap => "Editable Celaria Map",
        OutputFormat::Puzzle => "Opus Magnum puzzle",
        OutputFormat::Molecule => "Opus Magnum molecule",
        OutputFormat::Flo => "Flo Audio",
        OutputFormat::Sb3 => "Scratch 3 Project",
        OutputFormat::Exe => "x86-64 Windows Portable Executable",
        OutputFormat::Elf => "x86-64 Linux Executable and Linkable Format",
        OutputFormat::Lzh => "LZH/LHA Archive",
        OutputFormat::Mbr => "Master Boot Record",
        OutputFormat::Gpt => "GUID Partition Table",
        OutputFormat::Vhd => "Virtual Hard Disk",
        OutputFormat::Vhdx => "Hyper-V Virtual Hard Disk v2",
        OutputFormat::Vmdk => "VMware Virtual Machine Disk",
        OutputFormat::Vdi => "VirtualBox Virtual Disk Image",
        OutputFormat::Qcow => "QEMU QCOW2 Disk Image",
        OutputFormat::Dmg => "Apple Disk Image",
        OutputFormat::Bruh => "BRUH Image",
        OutputFormat::GoldSrcBmp => "GoldSrc texture (Half-Life, Counter-Strike 1.6)",
        OutputFormat::Jspf => "JSON Shareable Playlist Format",
        OutputFormat::Ppk => "PuTTY private key",
        OutputFormat::Ffmpeg(format) => format.spec().label,
    }
}

const ARCHIVE_TARGETS: [OutputFormat; 9] = [
    OutputFormat::Zip,
    OutputFormat::Tar,
    OutputFormat::TarGz,
    OutputFormat::Gzip,
    OutputFormat::SevenZip,
    OutputFormat::Bz2,
    OutputFormat::Xz,
    OutputFormat::Lzh,
    OutputFormat::Wim,
];

fn available_targets(input_format: Option<InputFormat>) -> Vec<OutputFormat> {
    let Some(input_format) = input_format else {
        return OutputFormat::ALL.to_vec();
    };
    let Some(extension) = input_format.canonical_extension() else {
        return ARCHIVE_TARGETS.to_vec();
    };

    let sample = format!("sample.{extension}");
    OutputFormat::ALL
        .into_iter()
        .filter(|target| target.supports_input(&sample))
        .collect()
}

fn format_grid_columns(viewport_width: f32, available_width: f32) -> usize {
    if viewport_width <= 560.0 {
        1
    } else if viewport_width <= 600.0 {
        2
    } else {
        let available = (available_width - 40.0 - FORMAT_LIST_SCROLLBAR_GUTTER).max(0.0);
        (((available + FORMAT_GRID_GAP) / (FORMAT_CARD_MIN_WIDTH + FORMAT_GRID_GAP)).floor()
            as usize)
            .max(1)
    }
}

fn pointing(response: egui::Response) -> egui::Response {
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn selectable_label(
    ui: &mut egui::Ui,
    selected: bool,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    pointing(ui.selectable_label(selected, text))
}

fn checkbox(
    ui: &mut egui::Ui,
    checked: &mut bool,
    text: impl Into<egui::WidgetText>,
) -> egui::Response {
    pointing(ui.checkbox(checked, text))
}

fn input_format_count() -> usize {
    INPUT_FORMATS.len()
}

fn canonical_input_entry(format: InputFormat) -> Option<&'static InputFormatEntry> {
    INPUT_FORMATS.iter().find(|entry| entry.format == format)
}

fn normalize_format_search(term: &str) -> String {
    let trimmed = term.trim();
    trimmed
        .strip_prefix('.')
        .unwrap_or(trimmed)
        .to_ascii_lowercase()
}

fn input_format_cells(category: Option<FormatCategory>, search: &str) -> Vec<FormatCell> {
    INPUT_FORMATS
        .iter()
        .filter(|entry| {
            category
                .map(|category| entry.categories().contains(&category))
                .unwrap_or(true)
                && entry.matches_search(search)
        })
        .map(FormatCell::Input)
        .collect()
}

fn output_format_cells(
    targets: Vec<OutputFormat>,
    category: Option<FormatCategory>,
    search: &str,
) -> Vec<FormatCell> {
    targets
        .into_iter()
        .filter(|format| {
            category
                .map(|category| format_categories(*format).contains(&category))
                .unwrap_or(true)
                && (search.is_empty()
                    || format_extension(*format)
                        .to_ascii_lowercase()
                        .contains(search)
                    || format_description(*format)
                        .to_ascii_lowercase()
                        .contains(search))
        })
        .map(FormatCell::Output)
        .collect()
}

fn close_icon_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close"));
    let hovered = response.hovered();
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(7),
        if hovered { HOVER_BG } else { CARD },
    );
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(7),
        Stroke::new(1.0_f32, if hovered { PRIMARY } else { BORDER }),
        egui::StrokeKind::Inside,
    );
    let color = if hovered { Color32::WHITE } else { MUTED };
    let center = rect.center();
    let arm = 5.5;
    let stroke = Stroke::new(1.5_f32, color);
    ui.painter().line_segment(
        [
            egui::pos2(center.x - arm, center.y - arm),
            egui::pos2(center.x + arm, center.y + arm),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            egui::pos2(center.x + arm, center.y - arm),
            egui::pos2(center.x - arm, center.y + arm),
        ],
        stroke,
    );
    pointing(response)
}

fn secondary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let text_width = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.8), TEXT)
        .size()
        .x;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(text_width + 28.0, 34.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let hovered = response.hovered();
    ui.painter().rect_filled(
        rect,
        egui::CornerRadius::same(8),
        if hovered { HOVER_BG } else { CARD },
    );
    ui.painter().rect_stroke(
        rect,
        egui::CornerRadius::same(8),
        Stroke::new(1.0_f32, if hovered { PRIMARY } else { BORDER }),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(12.8),
        if hovered { Color32::WHITE } else { TEXT },
    );
    pointing(response)
}

fn primary_button(ui: &mut egui::Ui, label: &str, width: f32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 36.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let fill = if response.hovered() {
        PRIMARY_HOVER
    } else {
        PRIMARY
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(8), fill);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        bold_font(13.0),
        Color32::WHITE,
    );
    pointing(response)
}

fn target_has_applied_setting(target: OutputFormat, options: &ConversionOptions) -> bool {
    let image_changed = (target.uses_image_background()
        && options.image_background != ConversionOptions::DEFAULT_IMAGE_BACKGROUND)
        || !options.image_apply_exif_orientation;
    match target {
        OutputFormat::Jpeg => {
            options.jpeg_quality.is_some()
                || image_changed
                || options.video_frame_time_ms > 0
                || options.video_thumbnail_width > 0
        }
        OutputFormat::Png => {
            options.png_compression.is_some()
                || image_changed
                || options.video_frame_time_ms > 0
                || options.video_thumbnail_width > 0
        }
        OutputFormat::Webp => {
            options.webp_quality.is_some()
                || options.webp_lossless
                || image_changed
                || options.video_frame_time_ms > 0
                || options.video_thumbnail_width > 0
        }
        OutputFormat::Zip
        | OutputFormat::Cbz
        | OutputFormat::Cb7
        | OutputFormat::TarGz
        | OutputFormat::Gzip
        | OutputFormat::SevenZip
        | OutputFormat::Bz2
        | OutputFormat::Xz => options.archive_compression.is_some(),
        OutputFormat::Mp4 => options.audio_container_codec != AudioContainerCodec::Auto,
        OutputFormat::Webm
        | OutputFormat::Mov
        | OutputFormat::Avi
        | OutputFormat::Mkv
        | OutputFormat::Wmv
        | OutputFormat::Flv
        | OutputFormat::Mpg
        | OutputFormat::Ts
        | OutputFormat::Ogv
        | OutputFormat::ThreeGp
        | OutputFormat::ThreeG2
        | OutputFormat::Hevc
        | OutputFormat::H264
        | OutputFormat::M4v
        | OutputFormat::Vob
        | OutputFormat::Mxf
        | OutputFormat::Asf
        | OutputFormat::Wtv
        | OutputFormat::F4v
        | OutputFormat::Dv
        | OutputFormat::Mjpg
        | OutputFormat::Mpeg2Video
        | OutputFormat::Vc1
        | OutputFormat::Vvc
        | OutputFormat::Avs2
        | OutputFormat::Avs3
        | OutputFormat::CavsVideo
        | OutputFormat::Dirac
        | OutputFormat::Dnxhd
        | OutputFormat::Evc
        | OutputFormat::H261
        | OutputFormat::H263
        | OutputFormat::Nut
        | OutputFormat::Rm
        | OutputFormat::Roq
        | OutputFormat::Swf
        | OutputFormat::Yuv4MpegPipe
        | OutputFormat::Gxf
        | OutputFormat::MxfD10
        | OutputFormat::Amv => false,
        OutputFormat::Wav | OutputFormat::Flac => {
            options.audio_sample_rate.is_some()
                || options.audio_channels.is_some()
                || options.audio_track.is_some()
                || options.audio_bit_depth != AudioBitDepth::Bit16
        }
        OutputFormat::Aiff
        | OutputFormat::Au
        | OutputFormat::Opus
        | OutputFormat::Ogg
        | OutputFormat::M4a
        | OutputFormat::Aac => {
            options.audio_sample_rate.is_some()
                || options.audio_channels.is_some()
                || options.audio_track.is_some()
        }
        OutputFormat::Mp3 => {
            options.audio_sample_rate.is_some()
                || options.audio_channels.is_some()
                || options.audio_track.is_some()
                || options.mp3_bitrate != ConversionOptions::DEFAULT_MP3_BITRATE
        }
        OutputFormat::Pdf | OutputFormat::Pclm | OutputFormat::Pwg => {
            options.pdf_page_size != ConversionOptions::DEFAULT_PDF_PAGE_SIZE
                || options.pdf_orientation != ConversionOptions::DEFAULT_PDF_ORIENTATION
                || options.pdf_image_fit != ConversionOptions::DEFAULT_PDF_IMAGE_FIT
                || options.pdf_font_size != ConversionOptions::DEFAULT_PDF_FONT_SIZE
                || options.pdf_margin != ConversionOptions::DEFAULT_PDF_MARGIN
                || image_changed
        }
        OutputFormat::Epub | OutputFormat::Mobi | OutputFormat::Azw3 => options.epub_toc,
        OutputFormat::Svg | OutputFormat::Svgz => {
            options.trace_preset != TracePreset::Default || options.trace_colors.is_some()
        }
        target if format_categories(target).contains(&FormatCategory::Image) => {
            image_changed || options.video_frame_time_ms > 0 || options.video_thumbnail_width > 0
        }
        _ => false,
    }
}

fn settings_section_heading(ui: &mut egui::Ui, title: &str, note: Option<&str>) {
    ui.label(
        RichText::new(title.to_uppercase())
            .size(11.2)
            .strong()
            .color(MUTED),
    );
    if let Some(note) = note {
        ui.label(RichText::new(note).size(12.0).color(MUTED));
    }
}

fn settings_input_frame(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(SOFT)
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

fn optional_setting(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut Option<u8>,
    range: std::ops::RangeInclusive<u8>,
    default: u8,
) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(label).size(12.8).strong().color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut automatic = value.is_none();
                if checkbox(
                    ui,
                    &mut automatic,
                    RichText::new("Auto").size(11.5).color(MUTED),
                )
                .changed()
                {
                    *value = if automatic { None } else { Some(default) };
                }
            });
        });
        settings_input_frame(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(value) = value.as_mut() {
                    ui.add(egui::DragValue::new(value).range(range).speed(1.0));
                } else {
                    ui.label(RichText::new("Auto").size(13.0).color(MUTED));
                }
            });
        });
    });
}

fn optional_trace_colors(ui: &mut egui::Ui, value: &mut Option<u16>) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Colors").size(12.8).strong().color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut automatic = value.is_none();
                if checkbox(
                    ui,
                    &mut automatic,
                    RichText::new("Auto").size(11.5).color(MUTED),
                )
                .changed()
                {
                    *value = if automatic { None } else { Some(16) };
                }
            });
        });
        settings_input_frame(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(colors) = value.as_mut() {
                    ui.add(
                        egui::DragValue::new(colors)
                            .range(
                                ConversionOptions::MIN_TRACE_COLORS
                                    ..=ConversionOptions::MAX_TRACE_COLORS,
                            )
                            .speed(1.0),
                    );
                } else {
                    ui.label(RichText::new("Auto").size(13.0).color(MUTED));
                }
            });
        });
    });
}

fn optional_sample_rate(ui: &mut egui::Ui, sample_rate: &mut Option<u32>) {
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Sample rate").size(12.8).strong().color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut automatic = sample_rate.is_none();
                if checkbox(
                    ui,
                    &mut automatic,
                    RichText::new("Auto").size(11.5).color(MUTED),
                )
                .changed()
                {
                    *sample_rate = if automatic {
                        None
                    } else {
                        Some(ConversionOptions::DEFAULT_AUDIO_SAMPLE_RATE)
                    };
                }
            });
        });
        settings_input_frame(ui, |ui| {
            ui.horizontal(|ui| {
                if let Some(rate) = sample_rate.as_mut() {
                    ui.add(
                        egui::DragValue::new(rate)
                            .range(
                                ConversionOptions::MIN_AUDIO_SAMPLE_RATE
                                    ..=ConversionOptions::MAX_AUDIO_SAMPLE_RATE,
                            )
                            .speed(100.0),
                    );
                } else {
                    ui.label(RichText::new("Auto").size(13.0).color(MUTED));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new("Hz").size(11.0).color(MUTED));
                });
            });
        });
    });
}

fn optional_channels(ui: &mut egui::Ui, channels: &mut Option<AudioChannels>) {
    ui.vertical(|ui| {
        ui.label(RichText::new("Channels").size(12.8).strong().color(TEXT));
        settings_input_frame(ui, |ui| {
            let _ = egui::ComboBox::from_id_salt("audio-channels")
                .selected_text((*channels).map(AudioChannels::label).unwrap_or("Auto"))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    if selectable_label(ui, channels.is_none(), "Auto").clicked() {
                        *channels = None;
                    }
                    for option in [AudioChannels::Mono, AudioChannels::Stereo] {
                        if selectable_label(ui, *channels == Some(option), option.label()).clicked()
                        {
                            *channels = Some(option);
                        }
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
        });
    });
}

fn mp3_bitrate_setting(ui: &mut egui::Ui, bitrate: &mut Mp3Bitrate) {
    ui.vertical(|ui| {
        ui.label(RichText::new("Bitrate").size(12.8).strong().color(TEXT));
        ui.label(
            RichText::new("MP3 is lossy; bit depth does not apply.")
                .size(11.5)
                .color(MUTED),
        );
        settings_input_frame(ui, |ui| {
            let _ = egui::ComboBox::from_id_salt("mp3-bitrate")
                .selected_text(bitrate.label())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for option in Mp3Bitrate::ALL {
                        if selectable_label(ui, *bitrate == option, option.label()).clicked() {
                            *bitrate = option;
                        }
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
        });
    });
}

const FLAC_AUDIO_BIT_DEPTHS: [AudioBitDepth; 2] = [AudioBitDepth::Bit16, AudioBitDepth::Bit24];

fn audio_bit_depth_choices(target: OutputFormat) -> &'static [AudioBitDepth] {
    if target == OutputFormat::Flac {
        &FLAC_AUDIO_BIT_DEPTHS
    } else {
        &AudioBitDepth::ALL
    }
}

/// A depth chosen for WAV may not be valid after switching the target to FLAC.
/// Fall back to the default instead of leaving an unsupported value selected
/// but hidden from the combo box.
fn normalize_audio_bit_depth(depth: &mut AudioBitDepth, target: OutputFormat) {
    if !audio_bit_depth_choices(target).contains(depth) {
        *depth = AudioBitDepth::Bit16;
    }
}

fn audio_bit_depth_setting(ui: &mut egui::Ui, depth: &mut AudioBitDepth, target: OutputFormat) {
    normalize_audio_bit_depth(depth, target);
    let choices = audio_bit_depth_choices(target);
    ui.vertical(|ui| {
        ui.label(RichText::new("Bit depth").size(12.8).strong().color(TEXT));
        settings_input_frame(ui, |ui| {
            let _ = egui::ComboBox::from_id_salt("audio-bit-depth")
                .selected_text(depth.label())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for option in choices {
                        if selectable_label(ui, *depth == *option, option.label()).clicked() {
                            *depth = *option;
                        }
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
        });
    });
}

fn image_settings(ui: &mut egui::Ui, options: &mut ConversionOptions, show_background: bool) {
    if show_background {
        ui.vertical(|ui| {
            ui.label(RichText::new("Background").size(12.8).strong().color(TEXT));
            ui.label(
                RichText::new("Used when transparency is saved to a format without alpha.")
                    .size(11.5)
                    .color(MUTED),
            );
            settings_input_frame(ui, |ui| {
                ui.horizontal(|ui| {
                    pointing(egui::color_picker::color_edit_button_srgb(
                        ui,
                        &mut options.image_background,
                    ));
                    ui.label(
                        RichText::new(format!(
                            "#{:02X}{:02X}{:02X}",
                            options.image_background[0],
                            options.image_background[1],
                            options.image_background[2]
                        ))
                        .size(12.0)
                        .color(MUTED),
                    );
                });
            });
        });
        ui.add_space(14.0);
    }
    checkbox(
        ui,
        &mut options.image_apply_exif_orientation,
        RichText::new("Apply EXIF orientation")
            .size(12.8)
            .color(TEXT),
    );
}

fn pdf_choice_setting<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    id: &str,
    selected: &mut T,
    options: &[T],
    option_label: impl Fn(T) -> &'static str,
) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(12.8).strong().color(TEXT));
        settings_input_frame(ui, |ui| {
            let _ = egui::ComboBox::from_id_salt(id)
                .selected_text(option_label(*selected))
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for option in options {
                        if selectable_label(ui, *selected == *option, option_label(*option))
                            .clicked()
                        {
                            *selected = *option;
                        }
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
        });
    });
}

fn number_setting(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    unit: &str,
) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).size(12.8).strong().color(TEXT));
        settings_input_frame(ui, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(value).range(range).speed(1.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(unit).size(11.0).color(MUTED));
                });
            });
        });
    });
}

fn video_settings(
    ui: &mut egui::Ui,
    options: &mut ConversionOptions,
    target: OutputFormat,
    audio_container: bool,
) {
    settings_section_heading(ui, "Video", None);
    ui.add_space(10.0);
    if target == OutputFormat::Webm {
        ui.label(
            RichText::new(
                "Compatible codecs are stream-copied without re-encoding; anything else is re-encoded to VP9 and Opus.",
            )
            .size(11.5)
            .color(MUTED),
        );
    } else if target == OutputFormat::Mp4 {
        ui.label(
            RichText::new(
                "Streams that fit MP4 are copied without re-encoding; anything else is re-encoded to H.264 and AAC.",
            )
            .size(11.5)
            .color(MUTED),
        );
    } else if target == OutputFormat::Mov {
        ui.label(
            RichText::new(
                "Streams that fit MOV are copied without re-encoding; anything else is re-encoded to H.264 and AAC.",
            )
            .size(11.5)
            .color(MUTED),
        );
    } else if target == OutputFormat::Avi {
        ui.label(
            RichText::new(
                "Re-encoded to MPEG-4 Part 2 video and MP3 audio, matching the website's AVI output.",
            )
            .size(11.5)
            .color(MUTED),
        );
    } else if target == OutputFormat::Gif {
        ui.label(
            RichText::new(
                "An animated GIF: 12 frames a second, 480 px wide at most, small sources are not upscaled.",
            )
            .size(11.5)
            .color(MUTED),
        );
    } else if target.is_video_target() {
        ui.label(
            RichText::new(format_description(target))
                .size(11.5)
                .color(MUTED),
        );
    } else {
        number_setting(
            ui,
            "Frame time",
            &mut options.video_frame_time_ms,
            0..=ConversionOptions::MAX_VIDEO_FRAME_TIME_MS,
            "ms",
        );
        ui.add_space(14.0);
        number_setting(
            ui,
            "Thumbnail width",
            &mut options.video_thumbnail_width,
            0..=ConversionOptions::MAX_VIDEO_THUMBNAIL_WIDTH,
            "px (0 = source)",
        );
    }
    if audio_container {
        ui.add_space(14.0);
        audio_container_setting(ui, &mut options.audio_container_codec);
    }
    ui.add_space(10.0);
    ui.label(
        RichText::new("Requires ffmpeg on PATH or CONVERT2IT_FFMPEG.")
            .size(11.0)
            .color(MUTED),
    );
}

/// The audio path for a source whose codec the container does not play
/// everywhere. Offered only on the routes where the choice exists, so it cannot
/// clutter a conversion that has no alternative.
fn audio_container_setting(ui: &mut egui::Ui, codec: &mut AudioContainerCodec) {
    ui.vertical(|ui| {
        ui.label(
            RichText::new("Source audio")
                .size(12.8)
                .strong()
                .color(TEXT),
        );
        ui.label(
            RichText::new("MP4 plays AAC everywhere; MP3 audio in it is not universal.")
                .size(11.5)
                .color(MUTED),
        );
        settings_input_frame(ui, |ui| {
            let _ = egui::ComboBox::from_id_salt("audio-container-codec")
                .selected_text(codec.label())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for option in AudioContainerCodec::ALL {
                        if selectable_label(ui, *codec == option, option.label()).clicked() {
                            *codec = option;
                        }
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
        });
    });
}

fn audio_track_selection_label(options: &ConversionOptions, choices: &[AudioTrackInfo]) -> String {
    options
        .audio_track
        .and_then(|index| choices.get(index))
        .map(AudioTrackInfo::label)
        .unwrap_or_else(|| "Auto (first track)".to_owned())
}

fn audio_track_picker_is_visible(choices: &[AudioTrackInfo]) -> bool {
    choices.len() > 1
}

impl eframe::App for ConvertApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_conversion();
        self.poll_audio_tracks();
        if !self.is_converting() {
            self.collect_dropped_files(context);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::ZERO))
            .show(context, |ui| match self.page {
                AppPage::Upload => self.show_upload_page(ui),
                AppPage::Conversion => self.show_conversion_page(ui),
            });

        self.show_home_dialogs(context);
        if !self.is_converting() && context.input(|input| !input.raw.hovered_files.is_empty()) {
            self.show_drop_overlay(context);
        }

        context.request_repaint_after(Duration::from_millis(100));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let settings = PersistedSettings {
            output_directory: self.output_directory.clone(),
            target: self.target,
            conversion_options: self.conversion_options,
        };
        eframe::set_value(storage, SETTINGS_KEY, &settings);
        storage.flush();
    }
}

impl ConvertApp {
    fn from_storage(storage: Option<&dyn eframe::Storage>) -> Self {
        let mut app = Self::default();
        if let Some(settings) = storage
            .and_then(|storage| eframe::get_value::<PersistedSettings>(storage, SETTINGS_KEY))
        {
            app.output_directory = settings.output_directory.filter(|path| path.is_dir());
            app.conversion_options = settings.conversion_options;
            app.target = settings.target;
        }
        if app.output_directory.is_none() {
            app.output_directory = default_output_directory();
        }
        app
    }

    fn show_upload_page(&mut self, ui: &mut egui::Ui) {
        let viewport = ui.max_rect();
        let body_height = (viewport.height() - HOME_FOOTER_HEIGHT).max(0.0);
        let card_width = (viewport.width() * 0.7)
            .clamp(380.0, 520.0)
            .min(viewport.width() - 32.0);
        let top_space = ((body_height - HOME_CARD_HEIGHT) / 2.0).max(0.0);
        let item_spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing.y = 0.0;

        ui.add_space(top_space);
        ui.vertical_centered(|ui| {
            let (card_rect, _) = ui.allocate_exact_size(
                Vec2::new(card_width, HOME_CARD_HEIGHT),
                egui::Sense::hover(),
            );
            self.paint_upload_card(ui, card_rect);
        });
        ui.add_space((body_height - top_space - HOME_CARD_HEIGHT).max(0.0));
        self.show_home_footer(ui, viewport.width());
        ui.spacing_mut().item_spacing = item_spacing;
    }

    fn paint_upload_card(&mut self, ui: &mut egui::Ui, card: egui::Rect) {
        let painter = ui.painter();
        painter.rect_filled(card, egui::CornerRadius::same(16), CARD);
        painter.rect_stroke(
            card,
            egui::CornerRadius::same(16),
            Stroke::new(1.0_f32, BORDER),
            egui::StrokeKind::Inside,
        );

        let logo_icon = egui::Rect::from_min_size(
            egui::pos2(card.center().x - 82.06, card.top() + 24.33),
            Vec2::splat(36.0),
        );
        paint_refresh_icon(painter, logo_icon, PRIMARY);
        painter.text(
            egui::pos2(logo_icon.right() + 9.6, logo_icon.center().y),
            egui::Align2::LEFT_CENTER,
            "Convert to it!",
            bold_font(19.2),
            TEXT,
        );

        self.paint_home_dropzone(ui, card);
        self.paint_home_actions(ui, card);
    }

    fn paint_home_dropzone(&mut self, ui: &mut egui::Ui, card: egui::Rect) {
        let dropzone = egui::Rect::from_min_size(
            egui::pos2(card.left() + 21.0, card.top() + 77.0),
            Vec2::new(card.width() - 42.0, 204.36),
        );
        let response = pointing(ui.interact(
            dropzone,
            ui.make_persistent_id("upload-dropzone"),
            egui::Sense::click(),
        ));
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Click to select a file")
        });
        let hovering_files = ui.input(|input| {
            !input.raw.hovered_files.is_empty()
                && input
                    .pointer
                    .hover_pos()
                    .map(|position| dropzone.contains(position))
                    .unwrap_or(false)
        });
        let hovered = response.hovered() || hovering_files;
        let background = if hovered { HOVER_BG } else { SOFT };
        ui.painter()
            .rect_filled(dropzone, egui::CornerRadius::same(12), background);
        paint_dashed_border(
            ui.painter(),
            dropzone,
            if hovered { PRIMARY } else { BORDER },
        );

        let icon_center = egui::pos2(dropzone.center().x, dropzone.top() + 73.6);
        ui.painter().circle_filled(icon_center, 33.5, CARD);
        paint_upload_icon(
            ui.painter(),
            egui::Rect::from_center_size(icon_center, Vec2::splat(36.0)),
            PRIMARY,
        );
        ui.painter().text(
            egui::pos2(dropzone.center().x, dropzone.top() + 132.3),
            egui::Align2::CENTER_CENTER,
            "Click to select a file",
            FontId::proportional(15.0),
            PRIMARY,
        );
        ui.painter().text(
            egui::pos2(dropzone.center().x, dropzone.top() + 155.2),
            egui::Align2::CENTER_CENTER,
            "or drag and drop",
            FontId::proportional(13.0),
            MUTED,
        );

        if response.clicked() {
            self.pick_files();
        }
    }

    fn paint_home_actions(&mut self, ui: &mut egui::Ui, card: egui::Rect) {
        let first_x = card.center().x - 66.0;
        let top = card.top() + 298.0;
        let ids = ["settings", "help", "formats"];
        for (index, id) in ids.iter().enumerate() {
            let button = egui::Rect::from_min_size(
                egui::pos2(first_x + index as f32 * 48.0, top),
                Vec2::splat(36.0),
            );
            let tooltip = match *id {
                "settings" => "App settings",
                "help" => "Help & Info",
                _ => "View supported formats",
            };
            let response = pointing(ui.interact(
                button,
                ui.make_persistent_id(("upload-action", id)),
                egui::Sense::click(),
            ));
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tooltip));
            let hovered = response.hovered();
            let fill = if hovered { HOVER_BG } else { CARD };
            ui.painter()
                .rect_filled(button, egui::CornerRadius::same(10), fill);
            ui.painter().rect_stroke(
                button,
                egui::CornerRadius::same(10),
                Stroke::new(1.0_f32, if hovered { PRIMARY } else { BORDER }),
                egui::StrokeKind::Inside,
            );
            let icon_color = if hovered { Color32::WHITE } else { FOOTER_TEXT };
            match *id {
                "settings" => paint_settings_icon(ui.painter(), button.shrink(9.0), icon_color),
                "help" => paint_help_icon(ui.painter(), button.shrink(9.0), icon_color),
                "formats" => paint_formats_icon(ui.painter(), button.shrink(9.0), icon_color),
                _ => {}
            }

            if response.clicked() {
                match *id {
                    "settings" => self.show_settings = true,
                    "help" => self.show_help = true,
                    "formats" => {
                        self.page = AppPage::Conversion;
                        self.search_filter.clear();
                        self.selected_category = None;
                    }
                    _ => {}
                }
            }
            response.on_hover_text(tooltip);
        }
    }

    fn show_home_footer(&mut self, ui: &mut egui::Ui, width: f32) {
        let (footer, _) =
            ui.allocate_exact_size(Vec2::new(width, HOME_FOOTER_HEIGHT), egui::Sense::hover());
        ui.painter().rect_filled(footer, 0.0, SOFT);
        ui.painter().text(
            egui::pos2(footer.left() + 16.0, footer.center().y),
            egui::Align2::LEFT_CENTER,
            "© 2026, p2r3",
            FontId::proportional(12.0),
            FOOTER_TEXT,
        );

        let painter = ui.painter().clone();
        let source_font = FontId::proportional(12.0);
        let source_text_width = painter
            .layout_no_wrap("Source".to_owned(), source_font.clone(), FOOTER_TEXT)
            .size()
            .x;
        let source_width = 12.0 + 4.8 + source_text_width;
        let source = egui::Rect::from_min_size(
            egui::pos2(footer.right() - 16.0 - source_width, footer.top()),
            Vec2::new(source_width, footer.height()),
        );
        let response = pointing(ui.interact(
            source,
            ui.make_persistent_id("source-link"),
            egui::Sense::click(),
        ));
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, "Source"));
        let color = if response.hovered() {
            MUTED
        } else {
            FOOTER_TEXT
        };
        paint_github_icon(
            &painter,
            egui::Rect::from_min_size(
                egui::pos2(source.left(), source.center().y - 6.0),
                Vec2::splat(12.0),
            ),
            color,
        );
        painter.text(
            egui::pos2(source.left() + 16.8, source.center().y),
            egui::Align2::LEFT_CENTER,
            "Source",
            source_font,
            color,
        );
        if response.clicked() {
            if let Err(error) = webbrowser::open("https://github.com/p2r3/convert") {
                self.status = Some((format!("Couldn't open source link: {error}"), true));
            }
        }
    }

    fn show_home_dialogs(&mut self, context: &egui::Context) {
        self.show_app_settings(context);
        self.show_input_format_dialog(context);
        self.show_help_modal(context);
        self.show_conversion_notice(context);
        self.show_conversion_progress(context);
    }

    fn show_app_settings(&mut self, context: &egui::Context) {
        if !self.show_settings {
            return;
        }

        let screen = context.screen_rect();
        let modal_width = (screen.width() - 96.0).clamp(320.0, 640.0);
        let modal_height = (screen.height() - 96.0).clamp(360.0, 536.0);
        let current_folder = self.output_directory.clone();
        let mut choose_folder = false;
        let mut dismiss = false;

        let modal = egui::Modal::new(egui::Id::new("app-settings-modal"))
            .frame(
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(28)),
            )
            .show(context, |ui| {
                ui.set_width(modal_width);
                ui.set_min_height(modal_height);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("App settings")
                            .size(19.2)
                            .strong()
                            .color(TEXT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if close_icon_button(ui).clicked() {
                            dismiss = true;
                        }
                    });
                });
                ui.add_space(16.0);
                ui.label(RichText::new("GENERAL").size(11.2).strong().color(MUTED));
                ui.add_space(6.0);

                egui::Frame::new()
                    .fill(SOFT)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(egui::CornerRadius::same(10))
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new("Output folder")
                                        .size(14.4)
                                        .strong()
                                        .color(TEXT),
                                );
                                ui.label(
                                    RichText::new("Where converted files are saved.")
                                        .size(12.8)
                                        .color(MUTED),
                                );
                                ui.label(
                                    RichText::new(
                                        current_folder
                                            .as_deref()
                                            .map(|path| path.display().to_string())
                                            .unwrap_or_else(|| "No folder selected".to_owned()),
                                    )
                                    .size(12.0)
                                    .color(MUTED),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if secondary_button(ui, "Choose folder").clicked() {
                                        choose_folder = true;
                                    }
                                },
                            );
                        });
                    });

                let used = ui.min_rect().height();
                ui.add_space((modal_height - used - 44.0).max(0.0));
                ui.vertical_centered(|ui| {
                    if primary_button(ui, "Done", 180.0).clicked() {
                        dismiss = true;
                    }
                });
            });

        if choose_folder {
            let mut dialog = FileDialog::new();
            if let Some(directory) = self.output_directory.as_deref() {
                dialog = dialog.set_directory(directory);
            }
            if let Some(directory) = dialog.pick_folder() {
                self.output_directory = Some(directory);
            }
        }

        if dismiss || modal.should_close() {
            self.show_settings = false;
        }
    }

    fn show_conversion_settings_panel(&mut self, ui: &mut egui::Ui, width: f32, height: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
        ui.painter().rect_filled(rect, 0.0, CARD);
        ui.painter().line_segment(
            [rect.left_top(), rect.left_bottom()],
            Stroke::new(1.0_f32, BORDER),
        );

        let mut panel = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        panel.set_clip_rect(rect);
        panel.spacing_mut().item_spacing = Vec2::ZERO;

        panel.add_space(12.0);
        panel.horizontal(|ui| {
            ui.add_space(20.0);
            ui.label(
                RichText::new("Conversion settings")
                    .size(15.2)
                    .strong()
                    .color(TEXT),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                if close_icon_button(ui).clicked() {
                    self.show_conversion_settings = false;
                }
                if self.target.is_some_and(|target| {
                    target_has_applied_setting(target, &self.conversion_options)
                }) {
                    ui.add_space(2.0);
                    let reset = ui
                        .scope(|ui| {
                            ui.style_mut().visuals.widgets.inactive.fg_stroke =
                                Stroke::new(1.0_f32, PRIMARY);
                            ui.add(
                                egui::Button::new(RichText::new("Reset").size(12.8))
                                    .corner_radius(egui::CornerRadius::same(8))
                                    .min_size(Vec2::new(0.0, 30.0)),
                            )
                        })
                        .inner;
                    if reset.clicked() {
                        self.conversion_options = ConversionOptions::default();
                    }
                }
            });
        });
        panel.add_space(10.0);

        egui::ScrollArea::vertical()
            .id_salt("conversion-settings-scroll")
            .max_height((height - 56.0).max(0.0))
            .auto_shrink([false, true])
            .show(&mut panel, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    ui.vertical(|ui| {
                        ui.set_width((width - 40.0).max(0.0));
                        self.conversion_settings_body(ui);
                    });
                });
                ui.add_space(20.0);
            });

        if panel
            .ctx()
            .input(|input| input.key_pressed(egui::Key::Escape))
        {
            self.show_conversion_settings = false;
        }
    }

    fn conversion_settings_body(&mut self, ui: &mut egui::Ui) {
        let Some(target) = self.target else {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Pick an output format to see its settings.")
                        .size(12.8)
                        .color(MUTED),
                );
            });
            return;
        };

        match target {
            OutputFormat::Jpeg => {
                if self.effective_input_format() == Some(InputFormat::Video) {
                    video_settings(ui, &mut self.conversion_options, OutputFormat::Jpeg, false);
                    ui.add_space(18.0);
                }
                settings_section_heading(
                    ui,
                    "Quality",
                    Some("1 is the smallest file, 100 the best quality."),
                );
                ui.add_space(10.0);
                optional_setting(
                    ui,
                    "Quality",
                    &mut self.conversion_options.jpeg_quality,
                    1..=100,
                    ConversionOptions::DEFAULT_JPEG_QUALITY,
                );
                ui.add_space(18.0);
                settings_section_heading(ui, "Image", None);
                ui.add_space(10.0);
                image_settings(ui, &mut self.conversion_options, true);
            }
            OutputFormat::Png => {
                if self.effective_input_format() == Some(InputFormat::Video) {
                    video_settings(ui, &mut self.conversion_options, OutputFormat::Png, false);
                    ui.add_space(18.0);
                }
                settings_section_heading(ui, "Other", None);
                ui.add_space(10.0);
                optional_setting(
                    ui,
                    "Compression level",
                    &mut self.conversion_options.png_compression,
                    1..=9,
                    ConversionOptions::DEFAULT_COMPRESSION_LEVEL,
                );
                ui.add_space(18.0);
                settings_section_heading(ui, "Image", None);
                ui.add_space(10.0);
                image_settings(ui, &mut self.conversion_options, false);
            }
            OutputFormat::Webp => {
                if self.effective_input_format() == Some(InputFormat::Video) {
                    video_settings(ui, &mut self.conversion_options, OutputFormat::Webp, false);
                    ui.add_space(18.0);
                }
                settings_section_heading(
                    ui,
                    "Quality",
                    Some("Lossy by default; 1 is the smallest file, 100 the best quality."),
                );
                ui.add_space(10.0);
                checkbox(
                    ui,
                    &mut self.conversion_options.webp_lossless,
                    RichText::new("Lossless").size(12.8).color(TEXT),
                );
                if self.conversion_options.webp_lossless {
                    ui.label(
                        RichText::new("Lossless keeps every pixel exact and ignores the quality.")
                            .size(11.5)
                            .color(MUTED),
                    );
                } else {
                    ui.add_space(10.0);
                    optional_setting(
                        ui,
                        "Quality",
                        &mut self.conversion_options.webp_quality,
                        1..=100,
                        ConversionOptions::DEFAULT_WEBP_QUALITY,
                    );
                }
                ui.add_space(18.0);
                settings_section_heading(ui, "Image", None);
                ui.add_space(10.0);
                image_settings(ui, &mut self.conversion_options, false);
            }
            OutputFormat::Svg | OutputFormat::Svgz => {
                let input_format = self.effective_input_format();
                if input_format
                    .is_some_and(|format| format.is_image() && format != InputFormat::Svg)
                {
                    settings_section_heading(
                        ui,
                        "Tracing",
                        Some("Raster images are traced into vector paths."),
                    );
                    ui.add_space(10.0);
                    pdf_choice_setting(
                        ui,
                        "Preset",
                        "trace-preset",
                        &mut self.conversion_options.trace_preset,
                        &TracePreset::ALL,
                        TracePreset::label,
                    );
                    ui.add_space(14.0);
                    optional_trace_colors(ui, &mut self.conversion_options.trace_colors);
                } else {
                    ui.label(
                        RichText::new("This format has no settings for this input.")
                            .size(12.8)
                            .color(MUTED),
                    );
                }
            }
            OutputFormat::Zip
            | OutputFormat::Cbz
            | OutputFormat::Cb7
            | OutputFormat::TarGz
            | OutputFormat::Gzip
            | OutputFormat::SevenZip
            | OutputFormat::Bz2
            | OutputFormat::Xz => {
                settings_section_heading(ui, "Other", None);
                ui.add_space(10.0);
                optional_setting(
                    ui,
                    "Compression level",
                    &mut self.conversion_options.archive_compression,
                    1..=9,
                    ConversionOptions::DEFAULT_COMPRESSION_LEVEL,
                );
            }
            OutputFormat::Wav
            | OutputFormat::Flac
            | OutputFormat::Aiff
            | OutputFormat::Au
            | OutputFormat::Opus
            | OutputFormat::Mp3
            | OutputFormat::Ogg
            | OutputFormat::M4a
            | OutputFormat::Aac => {
                settings_section_heading(ui, "Audio", None);
                ui.add_space(10.0);
                self.audio_track_setting(ui);
                ui.add_space(14.0);
                optional_sample_rate(ui, &mut self.conversion_options.audio_sample_rate);
                ui.add_space(14.0);
                optional_channels(ui, &mut self.conversion_options.audio_channels);
                if target == OutputFormat::Mp3 {
                    ui.add_space(14.0);
                    mp3_bitrate_setting(ui, &mut self.conversion_options.mp3_bitrate);
                }
                if matches!(target, OutputFormat::Wav | OutputFormat::Flac) {
                    ui.add_space(14.0);
                    audio_bit_depth_setting(
                        ui,
                        &mut self.conversion_options.audio_bit_depth,
                        target,
                    );
                }
            }
            target if target.is_video_target() => {
                let audio_container = self
                    .effective_input_format()
                    .and_then(InputFormat::canonical_extension)
                    .is_some_and(|extension| audio_container_setting_applies(target, extension));
                video_settings(ui, &mut self.conversion_options, target, audio_container);
            }
            OutputFormat::Pdf | OutputFormat::Pclm | OutputFormat::Pwg => {
                let input_format = self.effective_input_format();
                if matches!(input_format, Some(InputFormat::Pptx)) {
                    settings_section_heading(ui, "Page", Some("Slides keep their own page size."));
                } else {
                    settings_section_heading(ui, "Page", None);
                    ui.add_space(10.0);
                    pdf_choice_setting(
                        ui,
                        "Page size",
                        "pdf-page-size",
                        &mut self.conversion_options.pdf_page_size,
                        &PdfPageSize::ALL,
                        PdfPageSize::label,
                    );
                    if input_format.is_some_and(InputFormat::is_image) {
                        ui.add_space(14.0);
                        pdf_choice_setting(
                            ui,
                            "Orientation",
                            "pdf-orientation",
                            &mut self.conversion_options.pdf_orientation,
                            &PdfOrientation::ALL,
                            PdfOrientation::label,
                        );
                        ui.add_space(14.0);
                        pdf_choice_setting(
                            ui,
                            "Image fit",
                            "pdf-image-fit",
                            &mut self.conversion_options.pdf_image_fit,
                            &PdfImageFit::ALL,
                            PdfImageFit::label,
                        );
                    } else if input_format == Some(InputFormat::Epub) {
                        ui.add_space(14.0);
                        pdf_choice_setting(
                            ui,
                            "Orientation",
                            "pdf-orientation",
                            &mut self.conversion_options.pdf_orientation,
                            &PdfOrientation::ALL,
                            PdfOrientation::label,
                        );
                        ui.add_space(14.0);
                        number_setting(
                            ui,
                            "Margin",
                            &mut self.conversion_options.pdf_margin,
                            ConversionOptions::MIN_PDF_MARGIN..=ConversionOptions::MAX_PDF_MARGIN,
                            "pt",
                        );
                    } else if matches!(input_format, Some(InputFormat::Docx | InputFormat::Xlsx)) {
                        ui.add_space(14.0);
                        number_setting(
                            ui,
                            "Margin",
                            &mut self.conversion_options.pdf_margin,
                            ConversionOptions::MIN_PDF_MARGIN..=ConversionOptions::MAX_PDF_MARGIN,
                            "pt",
                        );
                    } else {
                        if matches!(
                            input_format,
                            Some(InputFormat::Html | InputFormat::Markdown)
                        ) {
                            ui.add_space(14.0);
                            pdf_choice_setting(
                                ui,
                                "Orientation",
                                "pdf-orientation",
                                &mut self.conversion_options.pdf_orientation,
                                &PdfOrientation::ALL,
                                PdfOrientation::label,
                            );
                        }
                        ui.add_space(14.0);
                        number_setting(
                            ui,
                            "Font size",
                            &mut self.conversion_options.pdf_font_size,
                            ConversionOptions::MIN_PDF_FONT_SIZE
                                ..=ConversionOptions::MAX_PDF_FONT_SIZE,
                            "pt",
                        );
                        ui.add_space(14.0);
                        number_setting(
                            ui,
                            "Margin",
                            &mut self.conversion_options.pdf_margin,
                            ConversionOptions::MIN_PDF_MARGIN..=ConversionOptions::MAX_PDF_MARGIN,
                            "pt",
                        );
                    }
                }
                if input_format.is_some_and(InputFormat::is_image) {
                    ui.add_space(18.0);
                    settings_section_heading(ui, "Image", None);
                    ui.add_space(10.0);
                    image_settings(ui, &mut self.conversion_options, true);
                }
            }
            OutputFormat::Epub | OutputFormat::Mobi | OutputFormat::Azw3 => {
                settings_section_heading(ui, "Ebook", None);
                ui.add_space(10.0);
                checkbox(
                    ui,
                    &mut self.conversion_options.epub_toc,
                    RichText::new("Table of contents").size(12.8).color(TEXT),
                );
                ui.label(
                    RichText::new("Adds a contents page to the book.")
                        .size(11.5)
                        .color(MUTED),
                );
            }
            _ if format_categories(target).contains(&FormatCategory::Image) => {
                if self.effective_input_format() == Some(InputFormat::Video) {
                    video_settings(ui, &mut self.conversion_options, target, false);
                    ui.add_space(18.0);
                }
                settings_section_heading(ui, "Image", None);
                ui.add_space(10.0);
                image_settings(
                    ui,
                    &mut self.conversion_options,
                    target.uses_image_background(),
                );
            }
            _ => {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} doesn't have any settings.",
                            format_extension(target)
                        ))
                        .size(12.8)
                        .color(MUTED),
                    );
                });
            }
        }
    }

    fn audio_track_setting(&mut self, ui: &mut egui::Ui) {
        let choices = self.audio_track_choices.clone();
        if !choices.is_empty() && !audio_track_picker_is_visible(&choices) {
            return;
        }
        ui.vertical(|ui| {
            ui.label(RichText::new("Audio track").size(12.8).strong().color(TEXT));
            if choices.is_empty() {
                ui.label(
                    RichText::new("Track information is unavailable for this file.")
                        .size(11.5)
                        .color(MUTED),
                );
                return;
            }
            ui.label(
                RichText::new("Read from the first selected file.")
                    .size(11.0)
                    .color(MUTED),
            );
            settings_input_frame(ui, |ui| {
                let selected = audio_track_selection_label(&self.conversion_options, &choices);
                let _ = egui::ComboBox::from_id_salt("audio-track")
                    .selected_text(selected)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        if selectable_label(
                            ui,
                            self.conversion_options.audio_track.is_none(),
                            "Auto (first track)",
                        )
                        .clicked()
                        {
                            self.conversion_options.audio_track = None;
                        }
                        for (index, track) in choices.iter().enumerate() {
                            if selectable_label(
                                ui,
                                self.conversion_options.audio_track == Some(index),
                                track.label(),
                            )
                            .clicked()
                            {
                                self.conversion_options.audio_track = Some(index);
                            }
                        }
                    })
                    .response
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
            });
        });
        if self.audio_tracks_loading {
            ui.label(
                RichText::new("Reading audio tracks...")
                    .size(11.0)
                    .color(MUTED),
            );
        } else if let Some(error) = &self.audio_track_error {
            ui.label(RichText::new(error).size(11.0).color(MUTED));
        }
    }

    fn refresh_audio_tracks(&mut self) {
        self.audio_track_generation = self.audio_track_generation.wrapping_add(1);
        let generation = self.audio_track_generation;
        self.audio_track_choices.clear();
        self.audio_track_error = None;
        self.audio_track_request = None;
        let first = self.inputs.first().cloned();
        if first != self.audio_track_source {
            self.audio_track_source = first.clone();
            self.conversion_options.audio_track = None;
        }
        let Some(path) = first else {
            self.audio_tracks_loading = false;
            return;
        };
        self.audio_tracks_loading = true;
        let (sender, receiver) = mpsc::channel();
        self.audio_track_request = Some(receiver);
        thread::spawn(move || {
            let result = audio_tracks_from_path(&path).map_err(|error| error.to_string());
            let _ = sender.send((generation, result));
        });
    }

    fn poll_audio_tracks(&mut self) {
        let received = match self.audio_track_request.as_ref() {
            Some(receiver) => receiver.try_recv(),
            None => return,
        };
        match received {
            Ok((generation, result)) => {
                if generation != self.audio_track_generation {
                    return;
                }
                self.audio_track_request = None;
                self.audio_tracks_loading = false;
                match result {
                    Ok(tracks) => {
                        self.audio_track_choices = tracks;
                        if self
                            .conversion_options
                            .audio_track
                            .is_some_and(|index| index >= self.audio_track_choices.len())
                        {
                            self.conversion_options.audio_track = None;
                        }
                    }
                    Err(error) => self.audio_track_error = Some(error),
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.audio_track_request = None;
                self.audio_tracks_loading = false;
            }
        }
    }

    fn effective_input_format(&self) -> Option<InputFormat> {
        if self.inputs.is_empty() {
            return self
                .input_format_override
                .or(self.input_format_override_entry.map(|entry| entry.format));
        }
        Some(
            self.input_format_override
                .unwrap_or_else(|| common_format(&self.input_formats)),
        )
    }

    fn detected_input_format(&self) -> Option<InputFormat> {
        if self.inputs.is_empty() {
            return None;
        }
        let detected = common_format(&self.input_formats);
        (!matches!(detected, InputFormat::Any | InputFormat::Mixed)).then_some(detected)
    }

    fn detected_input_entry(&self) -> Option<&'static InputFormatEntry> {
        let format = self.detected_input_format()?;
        let extension = self
            .inputs
            .first()
            .and_then(|path| path.extension())
            .and_then(|extension| extension.to_str())
            .map(|extension| extension.to_ascii_uppercase());
        extension
            .and_then(|extension| {
                INPUT_FORMATS
                    .iter()
                    .find(|entry| entry.format == format && entry.extension == extension)
            })
            .or_else(|| canonical_input_entry(format))
    }

    fn source_format_entry(&self) -> Option<&'static InputFormatEntry> {
        if let Some(entry) = self.input_format_override_entry {
            return Some(entry);
        }
        if self.input_format_override.is_none() {
            if let Some(entry) = self.detected_input_entry() {
                return Some(entry);
            }
        }
        self.effective_input_format()
            .and_then(canonical_input_entry)
    }

    fn open_input_format_picker(&mut self) {
        self.input_format_search.clear();
        self.input_format_show_all = self.input_format_override.is_some();
        self.show_input_format_picker = true;
    }

    fn input_format_choices(&self) -> Vec<&'static InputFormatEntry> {
        let detected = self.detected_input_format();
        if self.input_format_show_all || detected.is_none() {
            INPUT_FORMATS.iter().collect()
        } else {
            INPUT_FORMATS
                .iter()
                .filter(|entry| Some(entry.format) == detected)
                .collect()
        }
    }

    fn detected_input_label(&self) -> String {
        match common_format(&self.input_formats) {
            InputFormat::Any => "Unknown format".to_owned(),
            InputFormat::Mixed => InputFormat::Mixed.label().to_owned(),
            _ => self
                .detected_input_entry()
                .map(|entry| entry.description)
                .unwrap_or_else(|| {
                    self.effective_input_format()
                        .unwrap_or(InputFormat::Any)
                        .label()
                })
                .to_owned(),
        }
    }

    fn choose_input_entry(&mut self, entry: &'static InputFormatEntry) {
        let selected = self.input_format_override_entry == Some(entry)
            || (self.input_format_override_entry.is_none()
                && self.input_format_override.is_none()
                && self.detected_input_entry() == Some(entry));
        if selected {
            self.input_format_override = None;
            self.input_format_override_entry = None;
        } else {
            self.input_format_override = Some(entry.format);
            self.input_format_override_entry = Some(entry);
        }
        self.target = None;
        self.show_input_format_picker = false;
    }

    #[cfg(test)]
    fn choose_input_format(&mut self, format: InputFormat) {
        if let Some(entry) = canonical_input_entry(format) {
            self.choose_input_entry(entry);
            return;
        }
        self.input_format_override = if self.effective_input_format() == Some(format) {
            None
        } else {
            Some(format)
        };
        self.input_format_override_entry = None;
        self.target = None;
        self.show_input_format_picker = false;
    }

    fn show_input_format_dialog(&mut self, context: &egui::Context) {
        if !self.show_input_format_picker {
            return;
        }

        let detected = self.detected_input_format();
        let detected_label = self.detected_input_label();
        let detected_entry = self.detected_input_entry();
        let effective = self.effective_input_format();
        let current_override = self.input_format_override;
        let current_override_entry = self.input_format_override_entry;
        let using = if let Some(entry) = current_override_entry {
            Some(entry.description.to_owned())
        } else if let Some(format) = current_override {
            Some(
                canonical_input_entry(format)
                    .map(|entry| entry.description)
                    .unwrap_or_else(|| format.label())
                    .to_owned(),
            )
        } else {
            match effective {
                Some(InputFormat::Any | InputFormat::Mixed) => {
                    effective.map(|format| format.label().to_owned())
                }
                _ => None,
            }
        };
        let mut close = false;
        let mut selected = None;

        egui::Window::new("Input format")
            .collapsible(false)
            .resizable(false)
            .default_width(560.0)
            .show(context, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("Detected: {detected_label}"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if close_icon_button(ui).clicked() {
                            close = true;
                        }
                    });
                });
                if let Some(using) = using {
                    ui.label(format!("Using: {using}"));
                }
                ui.horizontal(|ui| {
                    if current_override.is_none() && detected.is_some() {
                        if self.input_format_show_all {
                            if ui.button("Show matching only").clicked() {
                                self.input_format_show_all = false;
                            }
                        } else if ui.button("Show all input formats").clicked() {
                            self.input_format_show_all = true;
                        }
                    }
                    if current_override.is_some() && ui.button("Auto-detect").clicked() {
                        self.input_format_override = None;
                        self.input_format_override_entry = None;
                        self.target = None;
                    }
                });

                ui.add(
                    egui::TextEdit::singleline(&mut self.input_format_search)
                        .hint_text("Search input formats..."),
                );
                ui.add_space(6.0);

                let term = normalize_format_search(&self.input_format_search);
                let formats: Vec<_> = self
                    .input_format_choices()
                    .into_iter()
                    .filter(|entry| entry.matches_search(&term))
                    .collect();

                if formats.is_empty() {
                    ui.label(RichText::new("No matching input formats.").color(MUTED));
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .show(ui, |ui| {
                            egui::Grid::new("input-format-grid")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    for entry in formats {
                                        let selected_format = current_override_entry == Some(entry)
                                            || (current_override_entry.is_none()
                                                && (detected_entry == Some(entry)
                                                    || (current_override == Some(entry.format)
                                                        && canonical_input_entry(entry.format)
                                                            == Some(entry))));
                                        if selectable_label(
                                            ui,
                                            selected_format,
                                            format!(".{}", entry.extension),
                                        )
                                        .clicked()
                                        {
                                            selected = Some(entry);
                                        }
                                        ui.label(
                                            RichText::new(entry.description)
                                                .size(11.0)
                                                .color(FOOTER_TEXT),
                                        );
                                        ui.end_row();
                                    }
                                });
                        });
                }
            });

        if context.input(|input| input.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        self.show_input_format_picker = !close;
        if let Some(entry) = selected {
            self.choose_input_entry(entry);
        }
    }

    fn show_help_modal(&mut self, context: &egui::Context) {
        if !self.show_help {
            return;
        }

        let mut dismiss = false;
        let modal = egui::Modal::new(egui::Id::new("help-modal"))
            .frame(
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(28)),
            )
            .show(context, |ui| {
                ui.set_max_width(512.0);
                ui.heading("Convert to it!");
                ui.label(
                    RichText::new("A local private file converter")
                        .strong()
                        .color(PRIMARY),
                );
                ui.add_space(8.0);

                egui::ScrollArea::vertical()
                    .max_height(context.screen_rect().height() * 0.58)
                    .show(ui, |ui| {
                        ui.heading("Why use this?");
                        ui.label(
                            "Your files stay on this device. They are never uploaded to a server.",
                        );
                        ui.label(
                            "Convert supported image, text, data, and archive formats locally.",
                        );
                        ui.add_space(8.0);
                        ui.heading("How to use");
                        ui.label("1. Select one or more files, or drag them onto the upload area.");
                        ui.label("2. Choose an output format.");
                        ui.label("3. Click Convert. Files are saved to your output folder.");
                        ui.add_space(8.0);
                        ui.hyperlink_to(
                            "Watch the more in-depth video.",
                            "https://youtu.be/btUbcsTbVA8",
                        );
                    });

                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    if ui.button("Got it").clicked() {
                        dismiss = true;
                    }
                });
            });
        if dismiss || modal.should_close() {
            self.show_help = false;
        }
    }

    fn show_conversion_notice(&mut self, context: &egui::Context) {
        let Some((title, message, is_error)) = self.conversion_notice.clone() else {
            return;
        };
        let mut dismiss = false;
        let modal = egui::Modal::new(egui::Id::new("conversion-notice-modal"))
            .frame(
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(28)),
            )
            .show(context, |ui| {
                ui.set_max_width(512.0);
                ui.heading(&title);
                ui.label(RichText::new(message).size(13.6).color(if is_error {
                    RED
                } else {
                    MUTED
                }));
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    if ui.button("OK").clicked() {
                        dismiss = true;
                    }
                });
            });
        if dismiss || modal.should_close() {
            self.conversion_notice = None;
        }
    }

    fn show_conversion_page(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        let height = ui.available_height();
        let main_height = (height - 56.0 - ACTION_BAR_HEIGHT - HOME_FOOTER_HEIGHT).max(0.0);
        let item_spacing = ui.spacing().item_spacing;
        ui.spacing_mut().item_spacing.y = 0.0;

        self.show_conversion_header(ui, width);
        let panel_width = if self.show_conversion_settings {
            if width <= 640.0 {
                width
            } else {
                320.0
            }
        } else {
            0.0
        };
        let content_width = (width - panel_width).max(0.0);
        if self.show_conversion_settings {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if content_width > 0.0 {
                    self.show_format_explorer(ui, content_width, main_height, width);
                }
                self.show_conversion_settings_panel(ui, panel_width, main_height);
            });
        } else {
            self.show_format_explorer(ui, width, main_height, width);
        }
        self.show_action_bar(ui, width);
        self.show_home_footer(ui, width);
        ui.spacing_mut().item_spacing = item_spacing;
    }

    fn show_conversion_header(&mut self, ui: &mut egui::Ui, width: f32) {
        let (header, _) = ui.allocate_exact_size(Vec2::new(width, 56.0), egui::Sense::empty());
        let painter = ui.painter();
        painter.rect_filled(header, 0.0, CARD);
        painter.line_segment(
            [header.left_bottom(), header.right_bottom()],
            Stroke::new(1.0_f32, BORDER),
        );

        let logo = egui::Rect::from_min_size(
            egui::pos2(header.left() + 20.0, header.center().y - 12.0),
            Vec2::splat(24.0),
        );
        let title_width = painter
            .layout_no_wrap("Convert to it!".to_owned(), bold_font(19.2), TEXT)
            .size()
            .x;
        let title = egui::Rect::from_min_max(
            egui::pos2(logo.left(), header.top()),
            egui::pos2(logo.right() + 10.0 + title_width, header.bottom()),
        );
        let logo_response = pointing(ui.interact(
            title,
            ui.make_persistent_id("back-to-upload-logo"),
            egui::Sense::click(),
        ));
        logo_response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                !self.is_converting(),
                "Back to upload",
            )
        });
        let logo_hovered = logo_response.hovered() && !self.is_converting();
        paint_refresh_icon(painter, logo, PRIMARY);
        painter.text(
            egui::pos2(logo.right() + 10.0, header.center().y),
            egui::Align2::LEFT_CENTER,
            "Convert to it!",
            bold_font(19.2),
            if logo_hovered { Color32::WHITE } else { TEXT },
        );
        logo_response.clone().on_hover_text("Back to upload");
        if logo_response.clicked() && !self.is_converting() {
            self.return_to_upload();
        }

        for (index, id) in ["settings", "conversion-settings"].iter().enumerate() {
            let button = egui::Rect::from_min_size(
                egui::pos2(
                    header.right() - 20.0 - 36.0 - (1.0 - index as f32) * 48.0,
                    header.center().y - 18.0,
                ),
                Vec2::splat(36.0),
            );
            let response = pointing(ui.interact(
                button,
                ui.make_persistent_id(("conversion-action", id)),
                egui::Sense::click(),
            ));
            let label = if *id == "settings" {
                "App settings"
            } else {
                "Conversion settings"
            };
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
            let active = *id == "conversion-settings" && self.show_conversion_settings;
            let hovered = response.hovered();
            painter.rect_filled(
                button,
                egui::CornerRadius::same(8),
                if active {
                    Color32::from_rgb(32, 42, 51)
                } else if hovered {
                    HOVER_BG
                } else {
                    CARD
                },
            );
            painter.rect_stroke(
                button,
                egui::CornerRadius::same(8),
                Stroke::new(
                    1.0_f32,
                    if active {
                        Color32::from_rgb(33, 62, 90)
                    } else if hovered {
                        PRIMARY
                    } else {
                        BORDER
                    },
                ),
                egui::StrokeKind::Inside,
            );
            let icon_color = if active {
                PRIMARY
            } else if hovered {
                Color32::WHITE
            } else {
                MUTED
            };
            match *id {
                "settings" => paint_settings_icon(painter, button.shrink(9.0), icon_color),
                "conversion-settings" => {
                    paint_sliders_icon(painter, button.shrink(9.0), icon_color);
                }
                _ => {}
            }
            if response.clicked() {
                match *id {
                    "settings" => self.show_settings = true,
                    "conversion-settings" => {
                        self.show_conversion_settings = !self.show_conversion_settings;
                    }
                    _ => {}
                }
            }
            response.on_hover_text(label);
        }
    }

    fn show_format_explorer(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        height: f32,
        viewport_width: f32,
    ) {
        ui.allocate_ui_with_layout(
            Vec2::new(width, height),
            Layout::top_down(Align::Min),
            |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                let input_format = self.effective_input_format();
                let targets = available_targets(input_format);
                let any_file = self.inputs.is_empty();
                let choosing_input = any_file && self.input_format_override.is_none();
                ui.add_space(20.0);

                let source_entry = self.source_format_entry();
                let source_format = input_format.unwrap_or(InputFormat::Any);
                let source_label = source_entry
                    .map(|entry| entry.extension.to_owned())
                    .unwrap_or_else(|| source_format.extension_label().to_owned());
                let row_height = 51.0;
                let source_width = 190.0;
                let output_width = 190.0;
                let gap = 12.0;
                let arrow_width = 24.0;
                let row_width = source_width + gap + arrow_width + gap + output_width;
                let (row, _) =
                    ui.allocate_exact_size(Vec2::new(width, row_height), egui::Sense::hover());
                let source = egui::Rect::from_min_size(
                    egui::pos2(row.center().x - row_width * 0.5, row.top()),
                    Vec2::new(source_width, row_height),
                );
                let output = egui::Rect::from_min_size(
                    egui::pos2(source.right() + gap + arrow_width + gap, row.top()),
                    Vec2::new(output_width, row_height),
                );
                let painter = ui.painter();
                if choosing_input {
                    painter.rect_filled(source, egui::CornerRadius::same(8), SOFT);
                    paint_dashed_border_with_radius(painter, source, BORDER, 8.0);
                    painter.text(
                        source.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{} input formats", input_format_count()),
                        FontId::proportional(14.0),
                        MUTED,
                    );
                } else {
                    let source_response = if self.is_converting() {
                        None
                    } else {
                        Some(pointing(ui.interact(
                            source,
                            ui.make_persistent_id("input-format-source"),
                            egui::Sense::click(),
                        )))
                    };
                    let hovered = source_response
                        .as_ref()
                        .is_some_and(egui::Response::hovered);
                    painter.rect_filled(
                        source,
                        egui::CornerRadius::same(8),
                        if hovered { HOVER_BG } else { SOFT },
                    );
                    if hovered {
                        painter.rect_stroke(
                            source,
                            egui::CornerRadius::same(8),
                            Stroke::new(1.0_f32, PRIMARY),
                            egui::StrokeKind::Inside,
                        );
                    }
                    let source_icon = egui::Rect::from_center_size(
                        egui::pos2(source.left() + 28.0, source.center().y),
                        Vec2::splat(18.0),
                    );
                    let source_icon_kind = match source_entry {
                        Some(entry) => icons::for_extension(entry.extension)
                            .unwrap_or_else(|| icons::for_input(entry.format)),
                        None => match input_format {
                            Some(format) => icons::for_input(format),
                            None => FormatIcon::File,
                        },
                    };
                    self.format_icons
                        .paint(ui.ctx(), painter, source_icon, source_icon_kind);
                    painter.text(
                        egui::pos2(source.left() + 48.0, source.center().y),
                        egui::Align2::LEFT_CENTER,
                        &source_label,
                        bold_font(14.0),
                        if hovered { Color32::WHITE } else { TEXT },
                    );
                    if let Some(source_response) = source_response {
                        let chevron = egui::pos2(source.right() - 14.0, source.center().y);
                        painter.add(egui::Shape::convex_polygon(
                            vec![
                                egui::pos2(chevron.x - 3.5, chevron.y - 2.0),
                                egui::pos2(chevron.x + 3.5, chevron.y - 2.0),
                                egui::pos2(chevron.x, chevron.y + 2.0),
                            ],
                            if hovered { Color32::WHITE } else { MUTED },
                            Stroke::NONE,
                        ));
                        source_response.widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::WidgetType::ComboBox,
                                true,
                                format!("Input format: {source_label}"),
                            )
                        });
                        if source_response.clicked() {
                            if self.inputs.is_empty() {
                                self.input_format_override = None;
                                self.input_format_override_entry = None;
                                self.target = None;
                            } else {
                                self.open_input_format_picker();
                            }
                        }
                        let _ = source_response.on_hover_text("Change input format");
                    }
                }
                paint_arrow_right(
                    painter,
                    egui::pos2(source.right() + gap + arrow_width * 0.5, row.center().y),
                    MUTED,
                );
                painter.rect_filled(output, egui::CornerRadius::same(8), SOFT);
                paint_dashed_border_with_radius(painter, output, BORDER, 8.0);
                painter.text(
                    output.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{} output formats", targets.len()),
                    FontId::proportional(14.0),
                    MUTED,
                );

                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    let search_margin = Vec2::new(38.4, 9.6);
                    let search_response = ui
                        .scope(|ui| {
                            let widgets = &mut ui.style_mut().visuals.widgets;
                            widgets.inactive.bg_fill = SOFT;
                            widgets.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::TRANSPARENT);
                            widgets.inactive.corner_radius = egui::CornerRadius::same(6);
                            widgets.hovered.bg_fill = SOFT;
                            widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::TRANSPARENT);
                            widgets.hovered.corner_radius = egui::CornerRadius::same(6);
                            widgets.active.bg_fill = SOFT;
                            widgets.active.bg_stroke = Stroke::new(1.0_f32, PRIMARY);
                            widgets.active.corner_radius = egui::CornerRadius::same(6);

                            ui.add_sized(
                                Vec2::new((width - 40.0).max(0.0), 38.2),
                                egui::TextEdit::singleline(&mut self.search_filter)
                                    .font(FontId::proportional(14.0))
                                    .margin(search_margin)
                                    .hint_text(
                                        RichText::new("Search formats...")
                                            .size(14.0)
                                            .color(FOOTER_TEXT),
                                    ),
                            )
                        })
                        .inner;
                    let search_rect = search_response.rect.expand2(search_margin);
                    search_response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::TextEdit,
                            true,
                            "Search formats",
                        )
                    });
                    paint_search_icon(ui.painter(), search_rect, FOOTER_TEXT);
                    if search_response.has_focus() {
                        ui.painter().rect_stroke(
                            search_rect.expand(1.0),
                            egui::CornerRadius::same(7),
                            Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(35, 131, 226, 38)),
                            egui::StrokeKind::Outside,
                        );
                    }
                });

                ui.add_space(12.0);
                let chip_gap = 6.4;
                let chip_height = 24.0;
                let available = (width - 40.0).max(0.0);
                let painter = ui.painter().clone();
                let mut chip_rows: Vec<Vec<(usize, FormatCategory, f32)>> = Vec::new();
                let mut row: Vec<(usize, FormatCategory, f32)> = Vec::new();
                let mut row_width = 0.0;
                for (index, category) in FormatCategory::ALL.into_iter().enumerate() {
                    let text_width = painter
                        .layout_no_wrap(
                            category.label().to_owned(),
                            FontId::proportional(12.0),
                            MUTED,
                        )
                        .size()
                        .x;
                    let chip_width = 2.0 * 9.6 + 14.0 + 5.6 + text_width + 2.0;
                    if !row.is_empty() && row_width + chip_gap + chip_width > available {
                        chip_rows.push(std::mem::take(&mut row));
                        row_width = 0.0;
                    }
                    row_width += if row.is_empty() {
                        chip_width
                    } else {
                        chip_gap + chip_width
                    };
                    row.push((index, category, chip_width));
                }
                if !row.is_empty() {
                    chip_rows.push(row);
                }
                let row_gap = 6.0;
                let filter_height = chip_rows.len() as f32 * chip_height
                    + chip_rows.len().saturating_sub(1) as f32 * row_gap;
                let (filter_area, _) =
                    ui.allocate_exact_size(Vec2::new(width, filter_height), egui::Sense::hover());
                for (row_index, row) in chip_rows.iter().enumerate() {
                    let top = filter_area.top() + row_index as f32 * (chip_height + row_gap);
                    let mut chip_x = filter_area.left() + 20.0;
                    for (index, category, chip_width) in row {
                        let selected = self.selected_category == Some(*category);
                        let label = category.label();
                        let chip = egui::Rect::from_min_size(
                            egui::pos2(chip_x, top),
                            Vec2::new(*chip_width, chip_height),
                        );
                        let response = pointing(ui.interact(
                            chip,
                            ui.make_persistent_id(("format-category-chip", *index)),
                            egui::Sense::click(),
                        ));
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::WidgetType::Checkbox,
                                true,
                                selected,
                                label,
                            )
                        });
                        let hovered = response.hovered();
                        painter.rect_filled(
                            chip,
                            egui::CornerRadius::same(6),
                            if selected {
                                PRIMARY
                            } else if hovered {
                                HOVER_BG
                            } else {
                                SOFT
                            },
                        );
                        if selected || hovered {
                            painter.rect_stroke(
                                chip,
                                egui::CornerRadius::same(6),
                                Stroke::new(1.0_f32, PRIMARY),
                                egui::StrokeKind::Inside,
                            );
                        }
                        paint_category_icon(
                            &painter,
                            egui::Rect::from_center_size(
                                egui::pos2(chip.left() + 16.6, chip.center().y),
                                Vec2::splat(14.0),
                            ),
                            *category,
                            if selected || hovered {
                                Color32::WHITE
                            } else {
                                FOOTER_TEXT
                            },
                        );
                        painter.text(
                            egui::pos2(chip.left() + 29.2, chip.center().y),
                            egui::Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(12.0),
                            if selected || hovered {
                                Color32::WHITE
                            } else {
                                MUTED
                            },
                        );
                        if response.clicked() {
                            self.selected_category = if selected { None } else { Some(*category) };
                        }
                        chip_x = chip.right() + chip_gap;
                    }
                }
                ui.add_space(20.0);

                let search = normalize_format_search(&self.search_filter);
                let cells: Vec<FormatCell> = if choosing_input {
                    input_format_cells(self.selected_category, &search)
                } else {
                    output_format_cells(targets, self.selected_category, &search)
                };
                if let Some((message, is_error)) = &self.status {
                    let color = if *is_error { RED } else { GREEN };
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add_space(20.0);
                        ui.label(RichText::new(message).size(12.0).color(color));
                    });
                }
                let count = cells.len();
                let heading = if choosing_input {
                    format!("{count} INPUT FORMATS")
                } else {
                    format!("{count} OUTPUT FORMATS")
                };
                ui.horizontal(|ui| {
                    ui.add_space(20.0);
                    ui.label(
                        RichText::new(heading)
                            .size(11.0)
                            .strong()
                            .color(FOOTER_TEXT),
                    );
                });
                ui.add_space(FORMAT_GRID_HEADING_GAP);

                egui::ScrollArea::vertical()
                    .id_salt("native-format-list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        if count == 0 {
                            ui.add_space(36.0);
                            ui.vertical_centered(|ui| {
                                ui.label(RichText::new("No matching formats found").color(MUTED));
                            });
                        } else {
                            let columns = format_grid_columns(viewport_width, width);
                            let gap = FORMAT_GRID_GAP;
                            let cell_width = ((width
                                - 40.0
                                - FORMAT_LIST_SCROLLBAR_GUTTER
                                - gap * (columns - 1) as f32)
                                / columns as f32)
                                .max(120.0);
                            for (row_index, row) in cells.chunks(columns).enumerate() {
                                if row_index > 0 {
                                    ui.add_space(gap);
                                }
                                ui.horizontal(|ui| {
                                    ui.add_space(20.0);
                                    for (index, cell) in row.iter().enumerate() {
                                        if index > 0 {
                                            ui.add_space(gap);
                                        }
                                        let (rect, response) = ui.allocate_exact_size(
                                            Vec2::new(cell_width, 54.0),
                                            egui::Sense::click(),
                                        );
                                        let response =
                                            pointing(response).on_hover_text(cell.description());
                                        let selected = match cell {
                                            FormatCell::Input(entry) => {
                                                self.input_format_override_entry == Some(*entry)
                                                    || (self.input_format_override_entry.is_none()
                                                        && self.input_format_override
                                                            == Some(entry.format))
                                            }
                                            FormatCell::Output(format) => {
                                                self.target == Some(*format)
                                            }
                                        };
                                        let label = cell.accessible_label();
                                        response.widget_info(|| {
                                            egui::WidgetInfo::selected(
                                                egui::WidgetType::RadioButton,
                                                true,
                                                selected,
                                                label.as_str(),
                                            )
                                        });
                                        self.paint_format_cell(
                                            ui, rect, &response, *cell, selected,
                                        );
                                        if response.clicked() {
                                            match cell {
                                                FormatCell::Input(entry) => {
                                                    self.input_format_override = Some(entry.format);
                                                    self.input_format_override_entry = Some(*entry);
                                                    self.target = None;
                                                }
                                                FormatCell::Output(format) => {
                                                    self.target = Some(*format);
                                                }
                                            }
                                            self.status = None;
                                        }
                                    }
                                });
                            }
                        }
                        ui.add_space(20.0);
                    });
            },
        );
    }

    fn paint_format_cell(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        response: &egui::Response,
        cell: FormatCell,
        selected: bool,
    ) {
        let hovered = response.hovered();
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(10),
            if selected {
                Color32::from_rgb(38, 55, 70)
            } else if hovered {
                HOVER_BG
            } else {
                CARD
            },
        );
        ui.painter().rect_stroke(
            rect,
            egui::CornerRadius::same(10),
            Stroke::new(1.5_f32, if selected || hovered { PRIMARY } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        self.format_icons.paint(
            ui.ctx(),
            ui.painter(),
            egui::Rect::from_min_size(
                egui::pos2(rect.left() + 12.0, rect.center().y - 8.0),
                Vec2::splat(18.0),
            ),
            cell.icon(),
        );
        ui.painter().text(
            egui::pos2(rect.left() + 40.0, rect.center().y - 7.0),
            egui::Align2::LEFT_CENTER,
            format!(".{}", cell.extension()),
            bold_font(14.0),
            if hovered { Color32::WHITE } else { TEXT },
        );
        let description_width = (rect.width() - 40.0 - 12.0).max(0.0);
        let mut description_job = egui::text::LayoutJob::simple(
            cell.description().to_owned(),
            FontId::proportional(11.0),
            if hovered { MUTED } else { FOOTER_TEXT },
            description_width,
        );
        description_job.wrap = egui::text::TextWrapping::truncate_at_width(description_width);
        let description = ui.painter().layout_job(description_job);
        ui.painter().galley(
            egui::pos2(
                rect.left() + 40.0,
                rect.center().y + 11.0 - description.size().y / 2.0,
            ),
            description,
            if hovered { MUTED } else { FOOTER_TEXT },
        );
    }

    fn show_action_bar(&mut self, ui: &mut egui::Ui, width: f32) {
        let (bar, _) =
            ui.allocate_exact_size(Vec2::new(width, ACTION_BAR_HEIGHT), egui::Sense::hover());
        let painter = ui.painter().clone();
        painter.rect_filled(bar, 0.0, CARD);
        painter.line_segment(
            [bar.left_top(), bar.right_top()],
            Stroke::new(1.0_f32, BORDER),
        );

        let center_y = bar.center().y;
        let convert_rect = egui::Rect::from_center_size(
            egui::pos2(bar.right() - 20.0 - 41.0, center_y),
            Vec2::new(82.0, 40.0),
        );
        let back_rect = egui::Rect::from_center_size(
            egui::pos2(convert_rect.left() - 12.0 - 38.0, center_y),
            Vec2::new(76.0, 40.0),
        );
        let mut remove_index = None;
        let busy = self.is_converting();
        let file_area_right = back_rect.left() - 12.0;
        let file_area = egui::Rect::from_min_max(
            egui::pos2(bar.left() + 20.0, bar.top()),
            egui::pos2(file_area_right, bar.bottom()),
        );
        let content_width = self.inputs.len() as f32 * (187.0 + 8.0) + 45.0;
        let max_scroll = (content_width - file_area.width()).max(0.0);
        self.file_scroll_offset = self.file_scroll_offset.clamp(0.0, max_scroll);
        let scroll_delta = ui.input(|input| {
            if input
                .pointer
                .hover_pos()
                .is_some_and(|position| file_area.contains(position))
            {
                input.raw_scroll_delta.x + input.raw_scroll_delta.y
            } else {
                0.0
            }
        });
        self.file_scroll_offset = (self.file_scroll_offset - scroll_delta).clamp(0.0, max_scroll);
        let file_painter = painter.with_clip_rect(file_area);
        let mut file_x = bar.left() + 20.0 - self.file_scroll_offset;
        for (index, path) in self.inputs.iter().enumerate() {
            let badge = egui::Rect::from_min_size(
                egui::pos2(file_x, center_y - 22.5),
                Vec2::new(187.0, 45.0),
            );
            if badge.intersects(file_area) {
                let visible_badge = badge.intersect(file_area);
                let response = ui.interact(
                    visible_badge,
                    ui.make_persistent_id(("file-info", index)),
                    egui::Sense::hover(),
                );
                let chip_label = format!("{}, {}", file_name(path), file_size(path));
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &chip_label)
                });
                file_painter.rect_filled(badge, egui::CornerRadius::same(8), SOFT);
                file_painter.rect_stroke(
                    badge,
                    egui::CornerRadius::same(8),
                    Stroke::new(
                        1.0_f32,
                        if response.hovered() {
                            BORDER_HOVER
                        } else {
                            BORDER
                        },
                    ),
                    egui::StrokeKind::Inside,
                );

                let extension = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let icon_rect = egui::Rect::from_center_size(
                    egui::pos2(badge.left() + 19.0, badge.center().y),
                    Vec2::splat(16.0),
                );
                let icon = icons::for_extension(&extension).unwrap_or(FormatIcon::File);
                self.format_icons
                    .paint(ui.ctx(), &file_painter, icon_rect, icon);

                let name = truncate_file_name(file_name(path), 18);
                file_painter.text(
                    egui::pos2(badge.left() + 34.0, badge.center().y - 6.5),
                    egui::Align2::LEFT_CENTER,
                    name,
                    bold_font(13.0),
                    TEXT,
                );
                file_painter.text(
                    egui::pos2(badge.left() + 34.0, badge.center().y + 8.5),
                    egui::Align2::LEFT_CENTER,
                    file_size(path),
                    FontId::proportional(11.0),
                    FOOTER_TEXT,
                );

                let remove_rect = egui::Rect::from_center_size(
                    egui::pos2(badge.right() - 18.0, badge.center().y),
                    Vec2::splat(24.0),
                );
                if remove_rect.intersects(file_area) {
                    let visible_remove = remove_rect.intersect(file_area);
                    let remove = pointing(ui.interact(
                        visible_remove,
                        ui.make_persistent_id(("remove-file", index)),
                        egui::Sense::click(),
                    ));
                    remove.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            !busy,
                            format!("Remove {}", file_name(path)),
                        )
                    });
                    if remove.hovered() {
                        file_painter.rect_filled(
                            remove_rect,
                            egui::CornerRadius::same(4),
                            Color32::from_rgba_unmultiplied(235, 93, 93, 26),
                        );
                    }
                    file_painter.text(
                        remove_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "×",
                        FontId::proportional(16.0),
                        if remove.hovered() { RED } else { MUTED },
                    );
                    if remove.clicked() && !busy {
                        remove_index = Some(index);
                    }
                }
            }
            file_x = badge.right() + 8.0;
        }

        let add_rect =
            egui::Rect::from_min_size(egui::pos2(file_x, center_y - 22.5), Vec2::splat(45.0));
        if add_rect.intersects(file_area) {
            let visible_add = add_rect.intersect(file_area);
            let add = pointing(ui.interact(
                visible_add,
                ui.make_persistent_id("add-files"),
                egui::Sense::click(),
            ));
            add.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Button, !busy, "Add files")
            });
            let add_hovered = add.hovered();
            file_painter.rect_filled(
                add_rect,
                egui::CornerRadius::same(8),
                if add_hovered { HOVER_BG } else { CARD },
            );
            paint_dashed_border_with_radius(
                &file_painter,
                add_rect,
                if add_hovered { PRIMARY } else { BORDER },
                8.0,
            );
            file_painter.text(
                add_rect.center(),
                egui::Align2::CENTER_CENTER,
                "+",
                FontId::proportional(21.0),
                if add_hovered { Color32::WHITE } else { TEXT },
            );
            if add.clicked() && !busy {
                self.pick_files();
            }
        }

        let back = pointing(ui.interact(
            back_rect,
            ui.make_persistent_id("back-to-upload"),
            egui::Sense::click(),
        ));
        back.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, !busy, "Back"));
        paint_action_button(&painter, back_rect, &back, "", false, !busy);
        let back_color = if busy {
            FOOTER_TEXT
        } else if back.hovered() {
            Color32::WHITE
        } else {
            MUTED
        };
        paint_arrow_left(
            &painter,
            egui::pos2(back_rect.left() + 17.0, center_y),
            back_color,
        );
        painter.text(
            egui::pos2(back_rect.center().x + 5.0, center_y),
            egui::Align2::CENTER_CENTER,
            "Back",
            FontId::proportional(12.0),
            back_color,
        );
        if back.clicked() && !busy {
            self.return_to_upload();
        }

        let can_convert = !busy
            && !self.inputs.is_empty()
            && self.target.is_some()
            && self.output_directory.is_some();
        let convert = pointing(ui.interact(
            convert_rect,
            ui.make_persistent_id("convert-files"),
            egui::Sense::click(),
        ));
        convert.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::Button,
                can_convert,
                if busy { "Converting..." } else { "Convert" },
            )
        });
        paint_action_button(
            &painter,
            convert_rect,
            &convert,
            if busy { "Converting..." } else { "Convert" },
            true,
            can_convert,
        );
        if convert.clicked() && can_convert {
            self.start_conversion();
        }

        if let Some(index) = remove_index {
            self.inputs.remove(index);
            self.input_formats.remove(index);
            self.input_format_override = None;
            self.input_format_override_entry = None;
            self.input_format_search.clear();
            self.input_format_show_all = false;
            self.show_input_format_picker = false;
            self.target = None;
            if self.inputs.is_empty() {
                self.return_to_upload();
            } else {
                self.refresh_audio_tracks();
            }
        }
    }

    fn return_to_upload(&mut self) {
        self.page = AppPage::Upload;
        self.inputs.clear();
        self.input_formats.clear();
        self.audio_track_choices.clear();
        self.audio_track_error = None;
        self.audio_track_source = None;
        self.conversion_options.audio_track = None;
        self.audio_track_generation = self.audio_track_generation.wrapping_add(1);
        self.audio_track_request = None;
        self.audio_tracks_loading = false;
        self.input_format_override = None;
        self.input_format_override_entry = None;
        self.input_format_search.clear();
        self.input_format_show_all = false;
        self.show_input_format_picker = false;
        self.file_scroll_offset = 0.0;
        self.target = None;
        self.status = None;
        self.search_filter.clear();
        self.selected_category = None;
        self.show_conversion_settings = false;
    }

    fn show_drop_overlay(&self, context: &egui::Context) {
        let hovered = context.input(|input| {
            input.raw.hovered_files.first().map(|file| {
                file.path
                    .as_deref()
                    .map(file_name)
                    .map(str::to_owned)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| file.mime.clone())
            })
        });
        let viewport = context.screen_rect();
        egui::Area::new(egui::Id::new("full-page-drop-overlay"))
            .order(egui::Order::Foreground)
            .fixed_pos(viewport.min)
            .show(context, |ui| {
                let (screen, _) = ui.allocate_exact_size(viewport.size(), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 150));

                let card_size = Vec2::new(screen.width() * 0.96, screen.height() * 0.88);
                let card = egui::Rect::from_center_size(screen.center(), card_size);
                painter.rect_filled(card, egui::CornerRadius::same(20), CARD);
                paint_dashed_border_with_radius(painter, card, PRIMARY, 20.0);

                let icon = egui::Rect::from_center_size(
                    egui::pos2(card.center().x, card.center().y - 68.0),
                    Vec2::splat(40.0),
                );
                paint_upload_icon(painter, icon, PRIMARY);
                painter.text(
                    egui::pos2(card.center().x, card.center().y - 20.0),
                    egui::Align2::CENTER_CENTER,
                    "Drop to upload",
                    FontId::proportional(24.0),
                    TEXT,
                );
                painter.text(
                    egui::pos2(card.center().x, card.center().y + 10.0),
                    egui::Align2::CENTER_CENTER,
                    "Release to convert your file",
                    FontId::proportional(15.0),
                    MUTED,
                );
                if let Some(name) = hovered {
                    let chip = egui::Rect::from_center_size(
                        egui::pos2(card.center().x, card.center().y + 52.0),
                        Vec2::new((name.len() as f32 * 7.0 + 44.0).clamp(150.0, 420.0), 34.0),
                    );
                    painter.rect_filled(chip, egui::CornerRadius::same(17), SOFT);
                    painter.rect_stroke(
                        chip,
                        egui::CornerRadius::same(17),
                        Stroke::new(1.0_f32, BORDER),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        chip.center(),
                        egui::Align2::CENTER_CENTER,
                        name,
                        FontId::proportional(12.0),
                        TEXT,
                    );
                }
            });
    }

    fn pick_files(&mut self) {
        let extensions = supported_input_extensions();
        if let Some(files) = FileDialog::new()
            .add_filter("Supported files", extensions.as_slice())
            .add_filter("All files", &["*"])
            .pick_files()
        {
            self.add_files(files);
        }
    }

    fn add_files(&mut self, files: impl IntoIterator<Item = PathBuf>) {
        let mut added = false;
        for file in files {
            if file.is_file() && !self.inputs.contains(&file) {
                self.input_formats.push(detect(&file));
                self.inputs.push(file);
                added = true;
            }
        }
        if added {
            self.refresh_audio_tracks();
            self.page = AppPage::Conversion;
            self.target = None;
            self.input_format_override = None;
            self.input_format_override_entry = None;
            self.input_format_search.clear();
            self.input_format_show_all = false;
            self.show_input_format_picker = false;
            self.search_filter.clear();
            self.selected_category = None;
            self.status = None;
        }
    }

    fn collect_dropped_files(&mut self, context: &egui::Context) {
        let dropped_files = context.input(|input| input.raw.dropped_files.clone());
        if dropped_files.iter().any(|file| file.path.is_some()) {
            self.add_files(dropped_files.into_iter().filter_map(|file| file.path));
        }
    }

    fn is_converting(&self) -> bool {
        self.conversion_job.is_some()
    }

    fn cancel_conversion(&mut self) {
        let Some(job) = self.conversion_job.as_mut() else {
            return;
        };
        if !job.cancel.swap(true, Ordering::Relaxed) {
            job.message = "Cancelling after the current step...".to_owned();
        }
    }

    fn show_conversion_progress(&mut self, context: &egui::Context) {
        let Some(job) = self.conversion_job.as_ref() else {
            return;
        };
        let mut cancel_clicked = false;

        let _ = egui::Modal::new(egui::Id::new("conversion-progress-modal"))
            .frame(
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(28)),
            )
            .show(context, |ui| {
                ui.set_max_width(512.0);
                ui.heading("Converting...");
                ui.label(
                    RichText::new(format!("{} → {}", job.source_label, job.target_label))
                        .size(13.0)
                        .color(MUTED),
                );
                ui.add_space(14.0);
                let step_fraction =
                    (job.completed as f32 / job.total.max(1) as f32).clamp(0.0, 1.0);
                ui.add(egui::ProgressBar::new(step_fraction).show_percentage());
                ui.add_space(8.0);
                ui.label(RichText::new(job.message.as_str()).size(12.0).color(TEXT));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    if job.cancel.load(Ordering::Relaxed) {
                        ui.add_enabled(false, egui::Button::new("Cancelling..."));
                    } else if ui.button("Cancel").clicked() {
                        cancel_clicked = true;
                    }
                });
            });

        if cancel_clicked {
            self.cancel_conversion();
        }
    }

    fn start_conversion(&mut self) {
        let Some(output_directory) = self.output_directory.clone() else {
            self.status = Some((
                "Choose an output folder before converting.".to_owned(),
                true,
            ));
            return;
        };
        if self.inputs.is_empty() {
            return;
        }

        let inputs = self.inputs.clone();
        let Some(target) = self.target else {
            return;
        };
        let options = self.conversion_options;
        let source_label = self
            .source_format_entry()
            .map(|entry| entry.extension.to_owned())
            .unwrap_or_else(|| {
                self.effective_input_format()
                    .unwrap_or(InputFormat::Any)
                    .extension_label()
                    .to_owned()
            });
        let target_label = format!(".{}", format_extension(target));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (sender, receiver) = mpsc::channel();
        self.conversion_job = Some(ConversionJob {
            receiver,
            cancel,
            completed: 0,
            // The worker counts the real work before it reports the first
            // step, so the bar starts empty rather than at a guessed total.
            total: 0,
            message: "Preparing...".to_owned(),
            source_label,
            target_label,
        });
        self.show_input_format_picker = false;
        self.conversion_notice = None;
        self.status = None;

        let progress_sender = sender.clone();
        thread::spawn(move || {
            let result = convert_to_directory(
                &inputs,
                target,
                options,
                &output_directory,
                worker_cancel.as_ref(),
                |completed, total, message| {
                    let _ = progress_sender.send(ConversionEvent::Progress {
                        completed,
                        total,
                        message,
                    });
                },
            );
            let event = match result {
                Ok(message) => ConversionEvent::Finished(Ok(message)),
                Err(ConversionFailure::Cancelled) => ConversionEvent::Cancelled,
                Err(ConversionFailure::Message(message)) => ConversionEvent::Finished(Err(message)),
            };
            let _ = sender.send(event);
        });
    }

    fn finish_conversion(&mut self, title: &str, message: String, error: bool) {
        self.conversion_job = None;
        self.status = None;
        self.conversion_notice = Some((title.to_owned(), message, error));
    }

    fn poll_conversion(&mut self) {
        loop {
            let received = match self.conversion_job.as_ref() {
                Some(job) => job.receiver.try_recv(),
                None => return,
            };
            match received {
                Ok(ConversionEvent::Progress {
                    completed,
                    total,
                    message,
                }) => {
                    if let Some(job) = self.conversion_job.as_mut() {
                        job.completed = completed;
                        job.total = total;
                        if !job.cancel.load(Ordering::Relaxed) {
                            job.message = message;
                        }
                    }
                }
                Ok(ConversionEvent::Finished(Ok(message))) => {
                    self.finish_conversion("Conversion complete!", message, false);
                    return;
                }
                Ok(ConversionEvent::Finished(Err(message))) => {
                    self.finish_conversion("Conversion failed", message, true);
                    return;
                }
                Ok(ConversionEvent::Cancelled) => {
                    self.finish_conversion(
                        "Conversion cancelled",
                        "No files were written.".to_owned(),
                        false,
                    );
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.finish_conversion(
                        "Conversion error",
                        "Conversion stopped unexpectedly.".to_owned(),
                        true,
                    );
                    return;
                }
            }
        }
    }
}

fn paint_search_icon(painter: &egui::Painter, field: egui::Rect, color: Color32) {
    let icon = egui::Rect::from_min_size(
        egui::pos2(field.left() + 13.6, field.center().y - 8.0),
        Vec2::splat(16.0),
    );
    let lens = egui::pos2(icon.left() + 6.2, icon.top() + 6.2);
    let stroke = Stroke::new(1.5_f32, color);
    painter.circle_stroke(lens, 4.0, stroke);
    painter.line_segment(
        [
            lens + Vec2::new(2.8, 2.8),
            egui::pos2(icon.right() - 1.0, icon.bottom() - 1.0),
        ],
        stroke,
    );
}

fn paint_refresh_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    let stroke = Stroke::new(2.5 * scale, color);

    painter.line_segment([point(3.0, 2.0), point(3.0, 8.0)], stroke);
    painter.line_segment([point(3.0, 8.0), point(9.0, 8.0)], stroke);
    painter.line_segment([point(21.0, 22.0), point(21.0, 16.0)], stroke);
    painter.line_segment([point(21.0, 16.0), point(15.0, 16.0)], stroke);

    for (start, end) in [(0.0_f32, -132.0_f32), (180.0_f32, 48.0_f32)] {
        let steps = 18;
        let mut previous = point(
            12.0 + 9.0 * start.to_radians().cos(),
            12.0 + 9.0 * start.to_radians().sin(),
        );
        for step in 1..=steps {
            let angle = (start + (end - start) * step as f32 / steps as f32).to_radians();
            let next = point(12.0 + 9.0 * angle.cos(), 12.0 + 9.0 * angle.sin());
            painter.line_segment([previous, next], stroke);
            previous = next;
        }
    }
}

fn paint_upload_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    let stroke = Stroke::new(2.0 * scale, color);
    painter.line_segment([point(12.0, 3.0), point(12.0, 15.0)], stroke);
    painter.line_segment([point(7.0, 8.0), point(12.0, 3.0)], stroke);
    painter.line_segment([point(12.0, 3.0), point(17.0, 8.0)], stroke);
    painter.line_segment([point(3.0, 15.0), point(3.0, 18.0)], stroke);
    painter.line_segment([point(3.0, 18.0), point(5.0, 20.0)], stroke);
    painter.line_segment([point(5.0, 20.0), point(19.0, 20.0)], stroke);
    painter.line_segment([point(19.0, 20.0), point(21.0, 18.0)], stroke);
    painter.line_segment([point(21.0, 18.0), point(21.0, 15.0)], stroke);
}

fn paint_settings_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let center = rect.center();
    painter.circle_stroke(center, rect.width() * 0.31, Stroke::new(1.5_f32, color));
    painter.circle_stroke(center, rect.width() * 0.1, Stroke::new(1.5_f32, color));
    for index in 0..8 {
        let angle = std::f32::consts::TAU * index as f32 / 8.0;
        let direction = Vec2::new(angle.cos(), angle.sin());
        painter.line_segment(
            [
                center + direction * rect.width() * 0.36,
                center + direction * rect.width() * 0.47,
            ],
            Stroke::new(1.5_f32, color),
        );
    }
}

fn paint_help_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    painter.circle_stroke(
        rect.center(),
        rect.width() * 0.46,
        Stroke::new(1.5_f32, color),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "?",
        FontId::proportional(rect.width() * 0.72),
        color,
    );
}

fn paint_github_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 12.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    painter.add(egui::Shape::convex_polygon(
        vec![
            point(1.5, 1.0),
            point(5.2, 3.2),
            point(4.7, 6.3),
            point(2.0, 5.2),
        ],
        color,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![
            point(6.8, 3.2),
            point(10.5, 1.0),
            point(10.0, 5.2),
            point(7.3, 6.3),
        ],
        color,
        Stroke::NONE,
    ));
    painter.circle_filled(point(6.0, 5.8), 4.7 * scale, color);
    painter.rect_filled(
        egui::Rect::from_min_max(point(2.8, 6.5), point(9.2, 10.2)),
        egui::CornerRadius::same(3),
        color,
    );
    painter.rect_filled(
        egui::Rect::from_min_max(point(3.4, 9.0), point(5.0, 12.0)),
        egui::CornerRadius::same(1),
        color,
    );
    painter.rect_filled(
        egui::Rect::from_min_max(point(7.0, 9.0), point(8.6, 12.0)),
        egui::CornerRadius::same(1),
        color,
    );
    painter.circle_filled(point(4.5, 5.3), 0.45 * scale, SOFT);
    painter.circle_filled(point(7.5, 5.3), 0.45 * scale, SOFT);
}

fn paint_formats_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let back = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 1.0, rect.top() + 1.0),
        Vec2::new(rect.width() * 0.57, rect.height() * 0.7),
    );
    painter.rect_stroke(
        back,
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    let front = egui::Rect::from_min_size(
        egui::pos2(
            rect.left() + rect.width() * 0.34,
            rect.top() + rect.height() * 0.28,
        ),
        Vec2::new(rect.width() * 0.57, rect.height() * 0.7),
    );
    painter.rect_stroke(
        front,
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            egui::pos2(front.left() + 3.0, front.top() + 5.0),
            egui::pos2(front.right() - 3.0, front.top() + 5.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(front.left() + 3.0, front.top() + 8.0),
            egui::pos2(front.right() - 3.0, front.top() + 8.0),
        ],
        stroke,
    );
}

fn bold_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("Inter Variable".into()))
}

fn paint_action_button(
    painter: &egui::Painter,
    rect: egui::Rect,
    response: &egui::Response,
    label: &str,
    primary: bool,
    enabled: bool,
) {
    let hovered = response.hovered() && enabled;
    let fill = if primary {
        if enabled {
            if hovered {
                PRIMARY_HOVER
            } else {
                PRIMARY
            }
        } else {
            Color32::from_rgb(67, 91, 115)
        }
    } else if hovered {
        HOVER_BG
    } else {
        CARD
    };
    painter.rect_filled(rect, egui::CornerRadius::same(8), fill);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(8),
        Stroke::new(
            1.0_f32,
            if primary {
                fill
            } else if hovered {
                PRIMARY
            } else {
                BORDER
            },
        ),
        egui::StrokeKind::Inside,
    );
    if !label.is_empty() {
        let color = if primary {
            if enabled {
                Color32::WHITE
            } else {
                MUTED
            }
        } else if !enabled {
            FOOTER_TEXT
        } else if hovered {
            Color32::WHITE
        } else {
            MUTED
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            if primary {
                bold_font(12.0)
            } else {
                FontId::proportional(12.0)
            },
            color,
        );
    }
}

fn paint_sliders_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    for (index, knob_x) in [0.3_f32, 0.7, 0.45].into_iter().enumerate() {
        let y = rect.top() + rect.height() * (0.2 + index as f32 * 0.3);
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            stroke,
        );
        painter.circle_filled(
            egui::pos2(rect.left() + rect.width() * knob_x, y),
            2.5,
            CARD,
        );
        painter.circle_stroke(
            egui::pos2(rect.left() + rect.width() * knob_x, y),
            2.5,
            stroke,
        );
    }
}

fn paint_arrow_right(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.8_f32, color);
    painter.line_segment(
        [center + Vec2::new(-8.0, 0.0), center + Vec2::new(8.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [center + Vec2::new(2.0, -6.0), center + Vec2::new(8.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [center + Vec2::new(2.0, 6.0), center + Vec2::new(8.0, 0.0)],
        stroke,
    );
}

fn paint_arrow_left(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    let stroke = Stroke::new(1.6_f32, color);
    painter.line_segment(
        [center + Vec2::new(-5.0, 0.0), center + Vec2::new(6.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [center + Vec2::new(-5.0, 0.0), center + Vec2::new(1.0, -6.0)],
        stroke,
    );
    painter.line_segment(
        [center + Vec2::new(-5.0, 0.0), center + Vec2::new(1.0, 6.0)],
        stroke,
    );
}

fn paint_image_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    painter.rect_stroke(
        rect.shrink(1.0),
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.circle_filled(
        egui::pos2(
            rect.left() + rect.width() * 0.68,
            rect.top() + rect.height() * 0.32,
        ),
        rect.width() * 0.08,
        color,
    );
    painter.line_segment(
        [
            egui::pos2(rect.left() + 3.0, rect.bottom() - 4.0),
            egui::pos2(
                rect.left() + rect.width() * 0.43,
                rect.top() + rect.height() * 0.48,
            ),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(
                rect.left() + rect.width() * 0.43,
                rect.top() + rect.height() * 0.48,
            ),
            egui::pos2(rect.right() - 3.0, rect.bottom() - 4.0),
        ],
        stroke,
    );
}

fn paint_archive_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    painter.rect_stroke(
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + 2.0, rect.top() + 4.0),
            egui::pos2(rect.right() - 2.0, rect.bottom() - 1.0),
        ),
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.line_segment(
        [
            egui::pos2(rect.left() + 1.0, rect.top() + 4.0),
            egui::pos2(rect.right() - 1.0, rect.top() + 4.0),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(rect.center().x, rect.top() + 5.0),
            egui::pos2(rect.center().x, rect.top() + rect.height() * 0.65),
        ],
        stroke,
    );
}

fn paint_text_category_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.2_f32, color);
    for y in [0.28_f32, 0.5, 0.72] {
        let line_y = rect.top() + rect.height() * y;
        painter.line_segment(
            [
                egui::pos2(rect.left() + 1.0, line_y),
                egui::pos2(rect.right() - 1.0, line_y),
            ],
            stroke,
        );
    }
}

fn paint_braces_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    let stroke = Stroke::new(2.0 * scale, color);
    let segments = [
        (8.0, 3.0, 7.0, 3.0),
        (7.0, 3.0, 5.0, 5.0),
        (5.0, 5.0, 5.0, 10.0),
        (5.0, 10.0, 3.0, 12.0),
        (3.0, 12.0, 5.0, 14.0),
        (5.0, 14.0, 5.0, 19.0),
        (5.0, 19.0, 7.0, 21.0),
        (7.0, 21.0, 8.0, 21.0),
        (16.0, 3.0, 17.0, 3.0),
        (17.0, 3.0, 19.0, 5.0),
        (19.0, 5.0, 19.0, 10.0),
        (19.0, 10.0, 21.0, 12.0),
        (21.0, 12.0, 19.0, 14.0),
        (19.0, 14.0, 19.0, 19.0),
        (19.0, 19.0, 17.0, 21.0),
        (17.0, 21.0, 16.0, 21.0),
    ];
    for (x1, y1, x2, y2) in segments {
        painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
    }
}

fn paint_category_icon(
    painter: &egui::Painter,
    rect: egui::Rect,
    category: FormatCategory,
    color: Color32,
) {
    match category {
        FormatCategory::Image => paint_image_icon(painter, rect, color),
        FormatCategory::Vector => paint_vector_icon(painter, rect, color),
        FormatCategory::Video => paint_image_icon(painter, rect, color),
        FormatCategory::Audio => paint_audio_icon(painter, rect, color),
        FormatCategory::Text => paint_text_category_icon(painter, rect, color),
        FormatCategory::Data => paint_braces_icon(painter, rect, color),
        FormatCategory::Code => paint_code_icon(painter, rect, color),
        FormatCategory::Document => paint_file_icon(painter, rect, color),
        FormatCategory::Spreadsheet => paint_spreadsheet_icon(painter, rect, color),
        FormatCategory::Presentation => paint_presentation_icon(painter, rect, color),
        FormatCategory::Archive => paint_archive_icon(painter, rect, color),
        FormatCategory::Font => paint_text_category_icon(painter, rect, color),
        FormatCategory::Model => paint_model_icon(painter, rect, color),
        FormatCategory::Database => paint_database_icon(painter, rect, color),
    }
}

fn paint_vector_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    let stroke = Stroke::new(1.6 * scale, color);
    let segments = [
        (4.0, 18.0, 8.0, 7.0),
        (8.0, 7.0, 16.0, 4.0),
        (16.0, 4.0, 20.0, 13.0),
        (20.0, 13.0, 12.0, 20.0),
        (12.0, 20.0, 4.0, 18.0),
    ];
    for (x1, y1, x2, y2) in segments {
        painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
    }
    for (x, y) in [
        (4.0, 18.0),
        (8.0, 7.0),
        (16.0, 4.0),
        (20.0, 13.0),
        (12.0, 20.0),
    ] {
        painter.circle_stroke(point(x, y), 1.7 * scale, stroke);
    }
}

fn paint_code_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    let stroke = Stroke::new(1.8 * scale, color);
    let segments = [
        (9.0, 6.0, 4.0, 12.0),
        (4.0, 12.0, 9.0, 18.0),
        (15.0, 6.0, 20.0, 12.0),
        (20.0, 12.0, 15.0, 18.0),
    ];
    for (x1, y1, x2, y2) in segments {
        painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
    }
}

fn paint_spreadsheet_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.3_f32, color);
    let table = egui::Rect::from_min_max(
        egui::pos2(
            rect.left() + rect.width() * 0.12,
            rect.top() + rect.height() * 0.15,
        ),
        egui::pos2(
            rect.right() - rect.width() * 0.12,
            rect.bottom() - rect.height() * 0.15,
        ),
    );
    painter.rect_stroke(
        table,
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    for fraction in [1.0 / 3.0, 2.0 / 3.0] {
        let y = table.top() + table.height() * fraction;
        painter.line_segment(
            [egui::pos2(table.left(), y), egui::pos2(table.right(), y)],
            stroke,
        );
        let x = table.left() + table.width() * fraction;
        painter.line_segment(
            [egui::pos2(x, table.top()), egui::pos2(x, table.bottom())],
            stroke,
        );
    }
}

fn paint_presentation_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let screen = egui::Rect::from_min_max(
        egui::pos2(
            rect.left() + rect.width() * 0.1,
            rect.top() + rect.height() * 0.14,
        ),
        egui::pos2(
            rect.right() - rect.width() * 0.1,
            rect.bottom() - rect.height() * 0.3,
        ),
    );
    painter.rect_stroke(
        screen,
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    let center = screen.center().x;
    painter.line_segment(
        [
            egui::pos2(center, screen.bottom()),
            egui::pos2(center, rect.bottom() - rect.height() * 0.1),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(
                center - rect.width() * 0.16,
                rect.bottom() - rect.height() * 0.1,
            ),
            egui::pos2(
                center + rect.width() * 0.16,
                rect.bottom() - rect.height() * 0.1,
            ),
        ],
        stroke,
    );
}

fn paint_database_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.4_f32, color);
    let left = rect.left() + rect.width() * 0.18;
    let right = rect.right() - rect.width() * 0.18;
    let top = rect.top() + rect.height() * 0.12;
    let bottom = rect.bottom() - rect.height() * 0.12;
    let radius = Vec2::new((right - left) * 0.5, rect.height() * 0.14);
    painter.circle_stroke(
        egui::pos2((left + right) * 0.5, top + radius.y),
        radius.y,
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(left, top + radius.y),
            egui::pos2(left, bottom - radius.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(right, top + radius.y),
            egui::pos2(right, bottom - radius.y),
        ],
        stroke,
    );
    let middle = (top + bottom) * 0.5;
    painter.line_segment(
        [egui::pos2(left, middle), egui::pos2(right, middle)],
        stroke,
    );
    painter.circle_stroke(
        egui::pos2((left + right) * 0.5, bottom - radius.y),
        radius.y,
        stroke,
    );
}

fn paint_model_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let scale = rect.width() / 24.0;
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x * scale, rect.top() + y * scale);
    let stroke = Stroke::new(1.4 * scale, color);
    let segments = [
        (12.0, 3.0, 20.0, 7.5),
        (20.0, 7.5, 20.0, 16.5),
        (20.0, 16.5, 12.0, 21.0),
        (12.0, 21.0, 4.0, 16.5),
        (4.0, 16.5, 4.0, 7.5),
        (4.0, 7.5, 12.0, 3.0),
        (12.0, 3.0, 12.0, 12.0),
        (12.0, 12.0, 4.0, 7.5),
        (12.0, 12.0, 20.0, 7.5),
    ];
    for (x1, y1, x2, y2) in segments {
        painter.line_segment([point(x1, y1), point(x2, y2)], stroke);
    }
}

fn paint_audio_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let heights = [0.32_f32, 0.62, 1.0, 0.48, 0.78, 0.38];
    let slot = rect.width() / heights.len() as f32;
    let bar_width = (slot * 0.45).max(1.0);
    for (index, height) in heights.iter().enumerate() {
        let center_x = rect.left() + slot * (index as f32 + 0.5);
        let bar_height = rect.height() * height;
        let bar = egui::Rect::from_center_size(
            egui::pos2(center_x, rect.center().y),
            Vec2::new(bar_width, bar_height),
        );
        painter.rect_filled(bar, egui::CornerRadius::same(1), color);
    }
}

fn paint_file_icon(painter: &egui::Painter, rect: egui::Rect, color: Color32) {
    let stroke = Stroke::new(1.5_f32, color);
    let page = egui::Rect::from_min_max(
        egui::pos2(rect.left() + rect.width() * 0.18, rect.top()),
        egui::pos2(rect.right() - rect.width() * 0.18, rect.bottom()),
    );
    painter.rect_stroke(
        page,
        egui::CornerRadius::same(2),
        stroke,
        egui::StrokeKind::Inside,
    );
    for offset in [0.38_f32, 0.58, 0.78] {
        let y = rect.top() + rect.height() * offset;
        painter.line_segment(
            [
                egui::pos2(page.left() + 3.0, y),
                egui::pos2(page.right() - 3.0, y),
            ],
            Stroke::new(1.0_f32, color),
        );
    }
}

fn truncate_file_name(name: &str, max_chars: usize) -> String {
    let mut characters = name.chars();
    let shortened: String = characters.by_ref().take(max_chars).collect();
    if characters.next().is_some() {
        format!("{shortened}…")
    } else {
        shortened
    }
}

fn file_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("File")
}

fn file_size(path: &Path) -> String {
    let bytes = fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

#[derive(Debug)]
enum ConversionFailure {
    Cancelled,
    Message(String),
}

/// The number of steps a directory conversion will take, so the progress bar
/// counts work that actually happens.
///
/// Every step the loop below reports is one unit: reading an input, converting
/// it, and saving each file it produced. A fixed multiplier per input cannot
/// express that, because a PDF rasterised to images writes one file per page
/// and the page count is only known by asking the converter. Archives build one
/// file from the whole batch, so they count differently.
fn planned_step_total(inputs: &[PathBuf], target: OutputFormat) -> usize {
    if matches!(
        target,
        OutputFormat::Zip
            | OutputFormat::Cbz
            | OutputFormat::Tar
            | OutputFormat::TarGz
            | OutputFormat::Cbt
            | OutputFormat::Cb7
            | OutputFormat::Brarchive
            | OutputFormat::Wim
            | OutputFormat::SevenZip
            | OutputFormat::Bz2
            | OutputFormat::Xz
    ) {
        return inputs.len().saturating_add(2);
    }
    if format_categories(target).contains(&FormatCategory::Audio) {
        return inputs.len().saturating_mul(2);
    }
    inputs
        .iter()
        .map(|input| {
            // A count that cannot be taken falls back to the smallest possible
            // output count; the conversion itself then reports the real error.
            2usize.saturating_add(planned_output_count(input, target).unwrap_or(1))
        })
        .sum()
}

fn convert_to_directory(
    inputs: &[PathBuf],
    target: OutputFormat,
    options: ConversionOptions,
    output_directory: &Path,
    cancel: &AtomicBool,
    mut report: impl FnMut(usize, usize, String),
) -> Result<String, ConversionFailure> {
    // Count the work before the first step so every report carries the same
    // total. The bar then reaches 100% exactly when the last file is saved.
    let total = planned_step_total(inputs, target);
    let mut report = |completed: usize, message: String| report(completed, total, message);
    let mut completed = 0;
    let mut written = Vec::new();
    let video = VideoToolConfig::default();
    if matches!(
        target,
        OutputFormat::Zip
            | OutputFormat::Cbz
            | OutputFormat::Tar
            | OutputFormat::TarGz
            | OutputFormat::Cbt
            | OutputFormat::Cb7
            | OutputFormat::Brarchive
            | OutputFormat::Wim
            | OutputFormat::SevenZip
            | OutputFormat::Bz2
            | OutputFormat::Xz
    ) {
        let mut files = Vec::with_capacity(inputs.len());
        for path in inputs {
            if cancel.load(Ordering::Relaxed) {
                return Err(ConversionFailure::Cancelled);
            }
            report(completed, format!("Reading {}...", file_name(path)));
            let bytes = fs::read(path).map_err(|error| {
                ConversionFailure::Message(format!("{}: {error}", path.display()))
            })?;
            files.push((path.clone(), bytes));
            completed += 1;
            report(
                completed,
                format!("Read {} of {} files", completed, inputs.len()),
            );
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(ConversionFailure::Cancelled);
        }
        report(completed, "Creating archive...".to_owned());
        let converted = convert_batch_with_options(&files, target, options)
            .map_err(|error| ConversionFailure::Message(error.to_string()))?;
        completed += 1;
        report(completed, "Archive created".to_owned());

        for file in converted {
            if cancel.load(Ordering::Relaxed) {
                remove_written(&written);
                return Err(ConversionFailure::Cancelled);
            }
            report(completed, format!("Saving {}...", file.name.display()));
            let output =
                write_unique(output_directory, &file.name, &file.bytes).map_err(|error| {
                    ConversionFailure::Message(format!("{}: {error}", file.name.display()))
                })?;
            written.push(output);
            completed += 1;
            report(completed, format!("Saved {}", file.name.display()));
        }
        return Ok(conversion_summary(&written, None));
    }

    // Convert and write one file at a time. A batch no longer keeps every
    // input and every output in memory at once, which matters for long videos
    // and high-resolution images.
    for (index, path) in inputs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            remove_written(&written);
            return Err(ConversionFailure::Cancelled);
        }
        if format_categories(target).contains(&FormatCategory::Audio) {
            report(
                completed,
                format!(
                    "Converting {} ({}/{})...",
                    file_name(path),
                    index + 1,
                    inputs.len()
                ),
            );
            let output_name = audio_output_name(file_name(path), target);
            let output = match write_unique_with(output_directory, &output_name, |file| {
                convert_audio_file_to_writer_with_cancel(
                    path,
                    file_name(path),
                    target,
                    options,
                    file,
                    cancel,
                )
                .map_err(|error| match error {
                    ConvertError::Cancelled => {
                        std::io::Error::new(std::io::ErrorKind::Interrupted, "conversion cancelled")
                    }
                    error => std::io::Error::other(error.to_string()),
                })
            }) {
                Ok(output) => output,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                    remove_written(&written);
                    return Err(ConversionFailure::Cancelled);
                }
                Err(error) => {
                    return Err(ConversionFailure::Message(format!(
                        "{}: {error}",
                        output_name.display()
                    )))
                }
            };
            completed += 2;
            written.push(output);
            report(completed, format!("Saved {}", output_name.display()));
            continue;
        }

        report(completed, format!("Reading {}...", file_name(path)));
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                remove_written(&written);
                return Err(ConversionFailure::Message(format!(
                    "{}: {error}",
                    path.display()
                )));
            }
        };
        completed += 1;

        report(
            completed,
            format!(
                "Converting {} ({}/{})...",
                file_name(path),
                index + 1,
                inputs.len()
            ),
        );
        // The ffmpeg encode path reports the encoded time as it goes and stops
        // when the sheet's Cancel button sets the same flag, so a long video
        // re-encode neither looks frozen nor ignores a cancel.
        let outputs = {
            let encoding = file_name(path);
            let mut on_progress = |progress: VideoProgress| {
                report(
                    completed,
                    format!("Encoding {encoding}... {}", encode_time(progress.out_time)),
                );
            };
            let mut control = VideoControl {
                cancel,
                on_progress: &mut on_progress,
            };
            convert_bytes_with_video_control(
                encoding,
                &bytes,
                target,
                options,
                &video,
                Some(&mut control),
            )
        };
        let outputs = match outputs {
            Ok(outputs) => outputs,
            Err(ConvertError::Cancelled) => {
                remove_written(&written);
                return Err(ConversionFailure::Cancelled);
            }
            Err(error) => {
                remove_written(&written);
                return Err(ConversionFailure::Message(error.to_string()));
            }
        };
        drop(bytes);
        completed += 1;

        for file in outputs {
            if cancel.load(Ordering::Relaxed) {
                remove_written(&written);
                return Err(ConversionFailure::Cancelled);
            }
            report(completed, format!("Saving {}...", file.name.display()));
            let output =
                write_unique(output_directory, &file.name, &file.bytes).map_err(|error| {
                    ConversionFailure::Message(format!("{}: {error}", file.name.display()))
                })?;
            written.push(output);
            completed += 1;
            report(completed, format!("Saved {}", file.name.display()));
        }
    }

    // Which audio path an audio-only source took, so the summary says it
    // instead of leaving the user to inspect the output.
    let audio = inputs.iter().find_map(|path| {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        let (_, extension) = name.rsplit_once('.')?;
        audio_container_path(target, extension, options.audio_container_codec)
    });
    Ok(conversion_summary(&written, audio))
}

/// Position inside the file ffmpeg has encoded so far, as `m:ss`.
fn encode_time(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn conversion_summary(written: &[PathBuf], audio: Option<AudioContainerPath>) -> String {
    let remaining = written.len().saturating_sub(3);
    let suffix = if remaining == 0 {
        String::new()
    } else {
        format!(", and {remaining} more")
    };
    format!(
        "Created {} file(s): {}{suffix}{audio}",
        written.len(),
        written
            .iter()
            .take(3)
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
        audio = audio
            .map(|path| format!(" ({})", path.label()))
            .unwrap_or_default(),
    )
}

fn remove_written(written: &[PathBuf]) {
    for path in written {
        let _ = fs::remove_file(path);
    }
}

fn write_unique(directory: &Path, relative_path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    write_unique_with(directory, relative_path, |file| file.write_all(bytes))
}

fn write_unique_with<F>(
    directory: &Path,
    relative_path: &Path,
    write: F,
) -> std::io::Result<PathBuf>
where
    F: FnOnce(&mut File) -> std::io::Result<()>,
{
    let relative_path = validate_relative_path(relative_path)?;
    let parent = relative_path.parent().unwrap_or_else(|| Path::new(""));
    let output_directory = directory.join(parent);
    fs::create_dir_all(&output_directory)?;
    let file_name = relative_path
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("converted"));
    let stem = Path::new(file_name)
        .file_stem()
        .filter(|stem| !stem.is_empty())
        .unwrap_or(file_name);
    let extension = Path::new(file_name).extension();

    for suffix in 1_u32.. {
        let candidate_name = if suffix == 1 {
            file_name.to_os_string()
        } else {
            let mut name = format!("{} ({})", stem.to_string_lossy(), suffix);
            if let Some(extension) = extension {
                name.push('.');
                name.push_str(&extension.to_string_lossy());
            }
            name.into()
        };
        let output = output_directory.join(candidate_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&output)
        {
            Ok(mut file) => {
                if let Err(error) = write(&mut file) {
                    drop(file);
                    return match fs::remove_file(&output) {
                        Ok(()) => Err(error),
                        Err(cleanup_error) => Err(std::io::Error::new(
                            error.kind(),
                            format!(
                                "{error}; also failed to remove partial output: {cleanup_error}"
                            ),
                        )),
                    };
                }
                return Ok(output);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("the suffix counter cannot exhaust every u32 value")
}

fn validate_relative_path(path: &Path) -> std::io::Result<PathBuf> {
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => safe.push(part),
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "output path must be relative and cannot contain parent components",
                ));
            }
        }
    }
    if safe.as_os_str().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "output path cannot be empty",
        ));
    }
    Ok(safe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use convert_to_it_native::{convert_audio_file_to_writer, VideoToolConfig};
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static VIDEO_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn arguments_select_the_cli_and_no_arguments_the_gui() {
        assert!(!dispatch_is_cli(&[]));
        for argument in ["--help", "--version", "--list-formats", "file.png"] {
            assert!(
                dispatch_is_cli(&[std::ffi::OsString::from(argument)]),
                "{argument} should run the CLI"
            );
        }
    }

    #[test]
    fn format_icon_textures_upload_the_site_icon_at_the_row_size() {
        let context = egui::Context::default();
        let icons = FormatIconTextures::default();
        let paint = |context: &egui::Context| {
            egui::CentralPanel::default().show(context, |ui| {
                icons.paint(
                    context,
                    ui.painter(),
                    egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(18.0)),
                    FormatIcon::Table,
                );
            });
        };
        let uploaded = |output: &egui::FullOutput| {
            output
                .textures_delta
                .set
                .iter()
                .filter_map(|(_, delta)| match &delta.image {
                    egui::ImageData::Color(image) => Some(image.size),
                    egui::ImageData::Font(_) => None,
                })
                .collect::<Vec<_>>()
        };
        let first = context.run(Default::default(), paint);
        assert!(
            uploaded(&first).contains(&[18, 18]),
            "the format icon should arrive as an 18 pixel texture, got {:?}",
            uploaded(&first)
        );
        let second = context.run(Default::default(), paint);
        assert!(
            !uploaded(&second).contains(&[18, 18]),
            "a second frame should reuse the cached texture"
        );
    }

    fn text_shapes(output: &egui::FullOutput) -> Vec<(String, egui::Pos2)> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                _ => None,
            })
            .collect()
    }

    fn conversion_frame_at(
        app: &mut ConvertApp,
        context: &egui::Context,
        size: Vec2,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        context.run(input, |context| {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::ZERO))
                .show(context, |ui| {
                    app.show_conversion_page(ui);
                });
        })
    }

    fn conversion_frame(
        app: &mut ConvertApp,
        context: &egui::Context,
        pointer: Option<egui::Pos2>,
    ) -> egui::FullOutput {
        let events = pointer
            .map(|position| vec![egui::Event::PointerMoved(position)])
            .unwrap_or_default();
        conversion_frame_at(app, context, Vec2::new(767.0, 675.0), events)
    }

    fn conversion_click_frame(
        app: &mut ConvertApp,
        context: &egui::Context,
        position: egui::Pos2,
    ) -> egui::FullOutput {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(767.0, 675.0));
        for pressed in [true, false] {
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            if pressed {
                input.events.push(egui::Event::PointerMoved(position));
            }
            input.events.push(egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
            let _ = context.run(input, |context| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::ZERO))
                    .show(context, |ui| {
                        app.show_conversion_page(ui);
                    });
            });
        }
        conversion_frame(app, context, None)
    }

    fn text_shape(output: &egui::FullOutput, label: &str) -> Option<(egui::Pos2, Vec2)> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some((text.pos, text.galley.size()))
                }
                _ => None,
            })
    }

    fn format_card_shapes(output: &egui::FullOutput) -> Vec<(egui::Rect, egui::Rect)> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect)
                    if (rect.rect.height() - 54.0).abs() < 1.0 && rect.fill == CARD =>
                {
                    Some((rect.rect, clipped.clip_rect))
                }
                _ => None,
            })
            .collect()
    }

    fn format_grid_app(choosing_input: bool) -> ConvertApp {
        ConvertApp {
            page: AppPage::Conversion,
            input_format_override: if choosing_input {
                None
            } else {
                Some(InputFormat::Png)
            },
            ..Default::default()
        }
    }

    fn format_grid_heading(choosing_input: bool) -> String {
        if choosing_input {
            format!("{} INPUT FORMATS", input_format_count())
        } else {
            format!(
                "{} OUTPUT FORMATS",
                available_targets(Some(InputFormat::Png)).len()
            )
        }
    }

    #[test]
    fn format_grid_at_fullscreen_keeps_the_heading_above_the_first_row() {
        for choosing_input in [true, false] {
            let context = egui::Context::default();
            apply_theme(&context);
            let mut app = format_grid_app(choosing_input);
            let size = Vec2::new(1920.0, 1080.0);
            let output = conversion_frame_at(&mut app, &context, size, Vec::new());
            let heading_label = format_grid_heading(choosing_input);
            let (heading_pos, heading_size) = text_shape(&output, &heading_label)
                .unwrap_or_else(|| panic!("the {heading_label} heading should be visible"));
            let heading_bottom = heading_pos.y + heading_size.y;
            let cards = format_card_shapes(&output);
            assert!(!cards.is_empty(), "the format grid should render cards");
            let first_row_top = cards
                .iter()
                .map(|(rect, _)| rect.top())
                .fold(f32::INFINITY, f32::min);
            let first_row: Vec<_> = cards
                .iter()
                .filter(|(rect, _)| (rect.top() - first_row_top).abs() < 0.5)
                .collect();
            assert_eq!(
                first_row.len(),
                9,
                "1920 px should tile the {heading_label} grid into the website's 9 auto-fill columns"
            );
            let expected_width = (size.x
                - 40.0
                - FORMAT_LIST_SCROLLBAR_GUTTER
                - FORMAT_GRID_GAP * (first_row.len() - 1) as f32)
                / first_row.len() as f32;
            for (rect, clip) in &first_row {
                assert!(
                    rect.top() >= heading_bottom + 8.0,
                    "the first card row should sit below the heading: heading bottom {heading_bottom}, card {rect:?}"
                );
                assert!(
                    rect.top() >= clip.top() - 0.5 && rect.bottom() <= clip.bottom() + 0.5,
                    "the first card row should be fully visible inside the scroll area: card {rect:?}, clip {clip:?}"
                );
                assert!(
                    rect.left() >= 20.0
                        && rect.right() <= size.x - 20.0 - FORMAT_LIST_SCROLLBAR_GUTTER + 0.5,
                    "the card should stay inside the grid's horizontal area: {rect:?}"
                );
                assert!(
                    (rect.width() - expected_width).abs() < 0.5,
                    "1920 px should give the website's ~200 px cards, got {}",
                    rect.width()
                );
            }
            let clip = first_row[0].1;
            assert!(
                clip.top() >= heading_bottom,
                "the scroll area should start below the heading: clip {clip:?}, heading bottom {heading_bottom}"
            );
            assert!(
                clip.bottom() <= size.y - ACTION_BAR_HEIGHT - HOME_FOOTER_HEIGHT + 4.0,
                "the scroll area should end above the action bar: clip {clip:?}"
            );
        }
    }

    #[test]
    fn format_grid_columns_match_the_website_at_every_size() {
        for (width, height, expected_columns) in [
            (560.0, 600.0, 1),
            (600.0, 600.0, 2),
            (DEFAULT_WINDOW_SIZE[0], DEFAULT_WINDOW_SIZE[1], 3),
            (1000.0, 700.0, 4),
            (1280.0, 800.0, 5),
            (1920.0, 1080.0, 9),
        ] {
            for choosing_input in [true, false] {
                let context = egui::Context::default();
                apply_theme(&context);
                let mut app = format_grid_app(choosing_input);
                let output =
                    conversion_frame_at(&mut app, &context, Vec2::new(width, height), Vec::new());
                let cards = format_card_shapes(&output);
                let first_row_top = cards
                    .iter()
                    .map(|(rect, _)| rect.top())
                    .fold(f32::INFINITY, f32::min);
                let first_row: Vec<_> = cards
                    .iter()
                    .filter(|(rect, _)| (rect.top() - first_row_top).abs() < 0.5)
                    .collect();
                assert_eq!(
                    first_row.len(),
                    expected_columns,
                    "{width}x{height} should tile into {expected_columns} columns"
                );
                let expected_width = (width
                    - 40.0
                    - FORMAT_LIST_SCROLLBAR_GUTTER
                    - FORMAT_GRID_GAP * (expected_columns - 1) as f32)
                    / expected_columns as f32;
                for (rect, _) in &first_row {
                    assert!(
                        (rect.width() - expected_width).abs() < 0.5,
                        "{width}x{height} card width should be {expected_width}, got {}",
                        rect.width()
                    );
                }
                let rightmost = first_row
                    .iter()
                    .map(|(rect, _)| rect.right())
                    .fold(f32::NEG_INFINITY, f32::max);
                assert!(
                    rightmost <= width - 20.0 - FORMAT_LIST_SCROLLBAR_GUTTER + 0.5,
                    "{width}x{height} cards should stay inside the scrollbar gutter: rightmost {rightmost}"
                );
            }
        }
    }

    #[test]
    fn format_grid_scrolls_to_the_last_row() {
        for choosing_input in [true, false] {
            let context = egui::Context::default();
            apply_theme(&context);
            let mut app = format_grid_app(choosing_input);
            let size = Vec2::new(1920.0, 1080.0);
            let _ = conversion_frame_at(&mut app, &context, size, Vec::new());
            let _ = conversion_frame_at(
                &mut app,
                &context,
                size,
                vec![
                    egui::Event::PointerMoved(egui::pos2(960.0, 600.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: Vec2::new(0.0, -100_000.0),
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
            let output = conversion_frame_at(&mut app, &context, size, Vec::new());
            let cards = format_card_shapes(&output);
            let last_row_top = cards
                .iter()
                .map(|(rect, _)| rect.top())
                .fold(f32::NEG_INFINITY, f32::max);
            let last_row: Vec<_> = cards
                .iter()
                .filter(|(rect, _)| (rect.top() - last_row_top).abs() < 0.5)
                .collect();
            assert!(!last_row.is_empty(), "the last row should render");
            let clip = last_row[0].1;
            for (rect, clip) in &last_row {
                assert!(
                    rect.top() >= clip.top() - 0.5 && rect.bottom() <= clip.bottom() + 0.5,
                    "the last row should be reachable inside the scroll area: card {rect:?}, clip {clip:?}"
                );
            }
            let first_row_top = cards
                .iter()
                .map(|(rect, _)| rect.top())
                .fold(f32::INFINITY, f32::min);
            assert!(
                first_row_top < clip.top(),
                "scrolling to the bottom should move the first row out of view"
            );
        }
    }

    #[test]
    fn input_format_dialog_stays_inside_its_scroll_area_at_fullscreen() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            input_format_show_all: true,
            show_input_format_picker: true,
            ..Default::default()
        };
        let size = Vec2::new(1920.0, 1080.0);
        let render = |app: &mut ConvertApp, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            context.run(input, |context| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin::ZERO))
                    .show(context, |ui| {
                        app.show_conversion_page(ui);
                    });
                app.show_input_format_dialog(context);
            })
        };
        let _ = render(&mut app, Vec::new());
        let output = render(&mut app, Vec::new());
        let (title_pos, title_size) =
            text_shape(&output, "Input format").expect("the input format dialog should be open");
        assert!(
            title_pos.x >= 0.0 && title_pos.x + title_size.x <= size.x,
            "the dialog title should stay on screen: {title_pos:?} {title_size:?}"
        );
        let dialog_item = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text)
                        if text.galley.text() == label && clipped.clip_rect.width() < 1000.0 =>
                    {
                        Some((text.pos, text.galley.size(), clipped.clip_rect))
                    }
                    _ => None,
                })
        };
        let (first_pos, first_size, first_clip) =
            dialog_item(&output, ".PNG").expect("the first input format should be visible");
        assert!(
            first_pos.y >= title_pos.y + title_size.y,
            "the first input format should sit below the dialog title"
        );
        assert!(
            first_pos.y >= first_clip.top() - 0.5
                && first_pos.y + first_size.y <= first_clip.bottom() + 0.5,
            "the first input format should be fully visible inside the dialog's scroll area: {first_pos:?} {first_size:?} {first_clip:?}"
        );
        assert!(
            first_clip.left() >= 0.0
                && first_clip.right() <= size.x
                && first_clip.bottom() <= size.y,
            "the dialog's scroll area should stay on screen: {first_clip:?}"
        );
        let _ = render(
            &mut app,
            vec![
                egui::Event::PointerMoved(egui::pos2(300.0, 300.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -100_000.0),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let output = render(&mut app, Vec::new());
        let last_format = INPUT_FORMATS.last().expect("a selectable input format");
        let last_label = format!(".{}", last_format.extension);
        let (last_pos, last_size, last_clip) =
            dialog_item(&output, &last_label).expect("the last input format should be reachable");
        assert!(
            last_pos.y >= last_clip.top() - 0.5
                && last_pos.y + last_size.y <= last_clip.bottom() + 0.5,
            "the last input format should be fully visible inside the dialog's scroll area: {last_pos:?} {last_size:?} {last_clip:?}"
        );
    }

    #[test]
    fn input_format_count_comes_from_the_registry() {
        assert_eq!(input_format_count(), INPUT_FORMATS.len());
        assert!(input_format_count() > InputFormat::SELECTABLE.len());
        assert!(!InputFormat::SELECTABLE.contains(&InputFormat::Any));
        assert!(!InputFormat::SELECTABLE.contains(&InputFormat::Mixed));
        assert!(INPUT_FORMATS
            .iter()
            .all(|entry| !matches!(entry.format, InputFormat::Any | InputFormat::Mixed)));
    }

    #[test]
    fn header_shows_registry_counts_when_no_input_is_selected() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            ..Default::default()
        };
        let output = conversion_frame(&mut app, &context, None);
        let texts: Vec<String> = text_shapes(&output)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(
            texts.contains(&format!("{} input formats", input_format_count())),
            "the any-file header should show the registry input count: {texts:?}"
        );
        assert!(
            texts.contains(&format!("{} output formats", OutputFormat::ALL.len())),
            "the any-file header should show the registry output count: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == "ANY FILE"),
            "the any-file placeholder should be replaced by the count: {texts:?}"
        );
    }

    #[test]
    fn no_file_format_list_lists_input_formats_and_selecting_one_sets_the_input() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            ..Default::default()
        };
        let first = conversion_frame(&mut app, &context, None);
        let shapes = text_shapes(&first);
        let texts: Vec<String> = shapes.iter().map(|(text, _)| text.clone()).collect();
        assert!(
            texts.contains(&format!("{} INPUT FORMATS", input_format_count())),
            "the no-file list should list input formats: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.ends_with("OUTPUT FORMATS")),
            "the no-file list should not list output formats before an input is chosen: {texts:?}"
        );
        assert!(
            texts.iter().any(|text| text == ".PNM"),
            "an input-only extension should be listed: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == ".PWG"),
            "an output-only extension should not be listed as an input: {texts:?}"
        );

        let (_, png_text) = shapes
            .iter()
            .find(|(text, _)| text == ".PNG")
            .expect("the PNG input cell should be visible");
        let clicked = conversion_click_frame(&mut app, &context, *png_text + Vec2::new(12.0, 8.0));
        assert_eq!(app.input_format_override, Some(InputFormat::Png));
        assert_eq!(app.target, None);
        assert_eq!(app.page, AppPage::Conversion);

        let clicked_texts: Vec<String> = text_shapes(&clicked)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        let targets = available_targets(Some(InputFormat::Png));
        assert!(
            clicked_texts.iter().any(|text| text == "PNG"),
            "the source pill should show the chosen input format: {clicked_texts:?}"
        );
        assert!(
            clicked_texts.contains(&format!("{} output formats", targets.len())),
            "the output pill should count the chosen input's targets: {clicked_texts:?}"
        );
        assert!(
            clicked_texts.contains(&format!("{} OUTPUT FORMATS", targets.len())),
            "the list should switch to the chosen input's output formats: {clicked_texts:?}"
        );
        assert!(
            clicked_texts.iter().any(|text| text == ".PDF"),
            "PNG should offer PDF output: {clicked_texts:?}"
        );
    }

    #[test]
    fn clicking_the_source_pill_returns_to_the_input_format_list() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            input_format_override: Some(InputFormat::Png),
            ..Default::default()
        };
        let first = conversion_frame(&mut app, &context, None);
        let shapes = text_shapes(&first);
        let (_, source_text) = shapes
            .iter()
            .find(|(text, _)| text == "PNG")
            .expect("the chosen input format should be shown in the source pill");
        let after = conversion_click_frame(&mut app, &context, *source_text + Vec2::new(12.0, 0.0));
        assert_eq!(app.input_format_override, None);
        assert_eq!(app.target, None);
        let texts: Vec<String> = text_shapes(&after)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(
            texts.contains(&format!("{} INPUT FORMATS", input_format_count())),
            "clicking the source pill should return to the input format list: {texts:?}"
        );
    }

    #[test]
    fn input_format_categories_cover_the_selectable_formats() {
        let categories_for = |format_name: &str| {
            INPUT_FORMATS
                .iter()
                .find(|entry| entry.format_name == format_name)
                .map(|entry| entry.categories())
                .unwrap_or_else(|| panic!("missing input entry for {format_name}"))
        };
        assert_eq!(categories_for("png"), CAT_IMAGE);
        assert_eq!(categories_for("mp3"), CAT_AUDIO);
        assert_eq!(categories_for("pdf"), CAT_DOCUMENT);
        assert_eq!(categories_for("json"), CAT_DATA);
        assert_eq!(categories_for("zip"), CAT_ARCHIVE);
        assert_eq!(categories_for("ttf"), CAT_FONT);
        assert_eq!(categories_for("mp4"), CAT_VIDEO);
        assert_eq!(categories_for("text"), CAT_TEXT);
        assert_eq!(categories_for("stl"), CAT_MODEL);
        assert_eq!(categories_for("css"), CAT_CODE);
        assert_eq!(categories_for("sqlite3"), CAT_DATABASE);
        assert_eq!(categories_for("svg"), CAT_IMAGE_VECTOR_DOCUMENT);
        assert_eq!(categories_for("html"), CAT_TEXT_DOCUMENT);
        assert_eq!(categories_for("xlsx"), CAT_DOCUMENT_SPREADSHEET);
        assert_eq!(categories_for("pptx"), CAT_DOCUMENT_PRESENTATION);
        assert_eq!(categories_for("ods"), CAT_SPREADSHEET);
        assert_eq!(categories_for("odp"), CAT_PRESENTATION);
        assert_eq!(categories_for("har"), CAT_ARCHIVE);
        assert_eq!(categories_for("rtf"), CAT_TEXT);
        assert_eq!(categories_for("rst"), CAT_TEXT);
        assert_eq!(categories_for("textile"), CAT_TEXT);
        assert_eq!(categories_for("gif"), CAT_IMAGE_VIDEO);
        assert_eq!(categories_for("flv"), CAT_VIDEO_ARCHIVE);
        assert_eq!(categories_for("gmd2"), CAT_DATA_ARCHIVE);
        assert_eq!(categories_for("csv"), CAT_DATA_DOCUMENT);
        assert_eq!(format_categories(OutputFormat::Glb), CAT_MODEL);
        assert_eq!(format_categories(OutputFormat::Css), CAT_CODE);
        assert_eq!(format_categories(OutputFormat::Sqlite), CAT_DATABASE);
        assert_eq!(
            format_categories(OutputFormat::Svg),
            CAT_IMAGE_VECTOR_DOCUMENT
        );
        assert_eq!(format_categories(OutputFormat::Html), CAT_TEXT_DOCUMENT);
        assert_eq!(
            format_categories(OutputFormat::Xlsx),
            CAT_DOCUMENT_SPREADSHEET
        );
        assert_eq!(
            format_categories(OutputFormat::Pptx),
            CAT_DOCUMENT_PRESENTATION
        );
        assert_eq!(format_categories(OutputFormat::Ppm), CAT_IMAGE_AUDIO);
        assert_eq!(format_categories(OutputFormat::Gif), CAT_IMAGE_VIDEO);
        assert_eq!(format_categories(OutputFormat::Flv), CAT_VIDEO_ARCHIVE);
        assert_eq!(format_categories(OutputFormat::Gmd2), CAT_DATA_ARCHIVE);
        for format in InputFormat::SELECTABLE {
            if matches!(format, InputFormat::Any | InputFormat::Mixed) {
                continue;
            }
            assert!(
                INPUT_FORMATS.iter().any(|entry| entry.format == format),
                "missing input table entries for {format:?}"
            );
        }
        for format in OutputFormat::ALL {
            assert!(
                !format_categories(format).is_empty(),
                "missing categories for {format:?}"
            );
        }
        for entry in INPUT_FORMATS {
            assert!(
                !entry.categories().is_empty(),
                "missing site categories for {entry:?}"
            );
        }
    }

    #[test]
    fn category_tabs_list_concrete_formats_without_group_rows() {
        for category in FormatCategory::ALL {
            let cells = input_format_cells(Some(category), "");
            let expected = INPUT_FORMATS
                .iter()
                .filter(|entry| entry.categories().contains(&category))
                .count();
            assert_eq!(cells.len(), expected, "{category:?}");
            assert!(expected > 0, "{category:?} should list formats");
            for cell in cells {
                let FormatCell::Input(entry) = cell else {
                    panic!("input category should only list input cells");
                };
                assert!(
                    !matches!(entry.format, InputFormat::Any | InputFormat::Mixed),
                    "{entry:?}"
                );
                assert!(
                    !["VIDEO", "AUDIO", "ARCHIVE", "ANY", "MIXED"].contains(&entry.extension),
                    "grouped row leaked into {category:?}: {entry:?}"
                );
                assert!(
                    ![
                        "Video",
                        "Audio file",
                        "Archive file",
                        "Any file",
                        "Mixed formats"
                    ]
                    .contains(&entry.description),
                    "grouped row leaked into {category:?}: {entry:?}"
                );
            }
        }
    }

    #[test]
    fn clicking_each_category_chip_lists_concrete_formats_and_counts() {
        for category in FormatCategory::ALL {
            let context = egui::Context::default();
            apply_theme(&context);
            let mut app = ConvertApp {
                page: AppPage::Conversion,
                ..Default::default()
            };
            let first = conversion_frame(&mut app, &context, None);
            let shapes = text_shapes(&first);
            let (_, chip_position) = shapes
                .iter()
                .find(|(text, _)| text == category.label())
                .unwrap_or_else(|| panic!("missing {:?} category chip", category.label()));
            let clicked =
                conversion_click_frame(&mut app, &context, *chip_position + Vec2::new(6.0, 4.0));
            assert_eq!(
                app.selected_category,
                Some(category),
                "clicking {:?} should select it",
                category.label()
            );
            let texts: Vec<String> = text_shapes(&clicked)
                .into_iter()
                .map(|(text, _)| text)
                .collect();
            let expected = INPUT_FORMATS
                .iter()
                .filter(|entry| entry.categories().contains(&category))
                .count();
            assert!(
                texts.contains(&format!("{expected} INPUT FORMATS")),
                "{:?} should list {expected} concrete input formats: {texts:?}",
                category.label()
            );
            assert!(
                !texts
                    .iter()
                    .any(|text| ["VIDEO", "AUDIO", "ARCHIVE", "ANY", "MIXED"]
                        .contains(&text.trim_start_matches('.'))),
                "{:?} should not show a grouped medium row: {texts:?}",
                category.label()
            );
            assert!(
                texts.iter().any(|text| text.starts_with('.')),
                "{:?} should render concrete format cards",
                category.label()
            );
        }
    }

    #[test]
    fn video_category_lists_mp4_and_selecting_it_shows_mp4_in_the_source_pill() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            selected_category: Some(FormatCategory::Video),
            search_filter: "mp4".to_owned(),
            ..Default::default()
        };
        let first = conversion_frame(&mut app, &context, None);
        let shapes = text_shapes(&first);
        let texts: Vec<String> = shapes.iter().map(|(text, _)| text.clone()).collect();
        assert!(
            texts.iter().any(|text| text == ".MP4"),
            "the Video category should list .MP4: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text == ".VIDEO"),
            "the Video category should not list a .VIDEO group row: {texts:?}"
        );
        let (_, mp4_position) = shapes
            .iter()
            .find(|(text, _)| text == ".MP4")
            .expect("the MP4 input card should be visible");
        let mp4_card = rect_shapes(&first)
            .into_iter()
            .find(|(rect, _, _)| (rect.height() - 54.0).abs() < 1.0 && rect.contains(*mp4_position))
            .map(|(rect, _, _)| rect)
            .expect("the MP4 card rect should be visible");
        let clicked = conversion_click_frame(&mut app, &context, mp4_card.center());
        assert_eq!(app.input_format_override, Some(InputFormat::Video));
        assert_eq!(
            app.input_format_override_entry.map(|entry| entry.extension),
            Some("MP4")
        );
        let clicked_texts: Vec<String> = text_shapes(&clicked)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(
            clicked_texts.iter().any(|text| text == "MP4"),
            "the source pill should show MP4, not VIDEO: {clicked_texts:?}"
        );
        assert!(
            !clicked_texts.iter().any(|text| text == "VIDEO"),
            "the source pill should not show the VIDEO group row: {clicked_texts:?}"
        );
        assert!(
            clicked_texts
                .iter()
                .any(|text| text.ends_with("OUTPUT FORMATS")),
            "selecting MP4 should switch the explorer to its outputs: {clicked_texts:?}"
        );
    }

    #[test]
    fn choosing_an_input_format_without_files_updates_the_preview() {
        let mut app = ConvertApp::default();
        assert_eq!(app.effective_input_format(), None);
        app.choose_input_format(InputFormat::Png);
        assert_eq!(app.input_format_override, Some(InputFormat::Png));
        assert_eq!(app.effective_input_format(), Some(InputFormat::Png));
        assert_eq!(app.target, None);
        app.choose_input_format(InputFormat::Png);
        assert_eq!(app.input_format_override, None);
        assert_eq!(app.effective_input_format(), None);
    }

    #[test]
    fn header_keeps_the_format_chip_for_a_selected_input() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            ..Default::default()
        };
        let output = conversion_frame(&mut app, &context, None);
        let texts: Vec<String> = text_shapes(&output)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert!(
            texts.iter().any(|text| text == "PNG"),
            "the selected input should keep its format chip: {texts:?}"
        );
        assert!(
            texts.contains(&format!(
                "{} output formats",
                available_targets(Some(InputFormat::Png)).len()
            )),
            "the output pill should count the selected input's targets: {texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.ends_with("input formats")),
            "a selected input should not show the any-file input count: {texts:?}"
        );
    }

    #[test]
    fn clickable_controls_show_the_pointing_hand_cursor() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            ..Default::default()
        };
        let first = conversion_frame(&mut app, &context, None);
        let shapes = text_shapes(&first);
        for label in [".PNG", "Image", "Back", "Convert"] {
            let (_, position) = shapes
                .iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {label:?} in {:?}",
                        shapes.iter().map(|(text, _)| text).collect::<Vec<_>>()
                    )
                });
            let output =
                conversion_frame(&mut app, &context, Some(*position + Vec2::new(12.0, 8.0)));
            assert_eq!(
                output.platform_output.cursor_icon,
                egui::CursorIcon::PointingHand,
                "hovering {label:?} should show the pointing hand"
            );
        }
    }

    #[test]
    fn standard_widgets_show_the_pointing_hand_cursor() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut checked = false;
        let mut selected = false;
        let render = |pointer: Option<egui::Pos2>, checked: &mut bool, selected: &mut bool| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(400.0, 300.0),
                )),
                ..Default::default()
            };
            if let Some(position) = pointer {
                input.events.push(egui::Event::PointerMoved(position));
            }
            context.run(input, |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    let _ = ui.button("Standard");
                    selectable_label(ui, *selected, "Selectable");
                    checkbox(ui, checked, "Checkbox");
                });
            })
        };
        let first = render(None, &mut checked, &mut selected);
        let shapes = text_shapes(&first);
        for label in ["Standard", "Selectable", "Checkbox"] {
            let (_, position) = shapes
                .iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("missing {label:?}"));
            let output = render(
                Some(*position + Vec2::new(8.0, 6.0)),
                &mut checked,
                &mut selected,
            );
            assert_eq!(
                output.platform_output.cursor_icon,
                egui::CursorIcon::PointingHand,
                "hovering {label:?} should show the pointing hand"
            );
        }
    }

    #[test]
    fn settings_controls_show_the_pointing_hand_cursor() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            target: Some(OutputFormat::Pdf),
            ..Default::default()
        };
        let render = |app: &mut ConvertApp, pointer: Option<egui::Pos2>| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(400.0, 700.0),
                )),
                ..Default::default()
            };
            if let Some(position) = pointer {
                input.events.push(egui::Event::PointerMoved(position));
            }
            context.run(input, |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    app.conversion_settings_body(ui);
                });
            })
        };
        let first = render(&mut app, None);
        let shapes = text_shapes(&first);
        for label in ["A4", "Apply EXIF orientation"] {
            let (_, position) = shapes
                .iter()
                .find(|(text, _)| text == label)
                .unwrap_or_else(|| {
                    panic!(
                        "missing {label:?} in {:?}",
                        shapes.iter().map(|(text, _)| text).collect::<Vec<_>>()
                    )
                });
            let output = render(&mut app, Some(*position + Vec2::new(8.0, 6.0)));
            assert_eq!(
                output.platform_output.cursor_icon,
                egui::CursorIcon::PointingHand,
                "hovering {label:?} should show the pointing hand"
            );
        }
    }

    fn rect_shapes(output: &egui::FullOutput) -> Vec<(egui::Rect, Color32, Stroke)> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(rect) => Some((rect.rect, rect.fill, rect.stroke)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn hovered_format_cell_matches_the_standard_button_hover() {
        let context = egui::Context::default();
        apply_theme(&context);
        let mut app = ConvertApp {
            page: AppPage::Conversion,
            ..Default::default()
        };
        let first = conversion_frame(&mut app, &context, None);
        let shapes = text_shapes(&first);
        let (_, cell_text) = shapes
            .iter()
            .find(|(text, _)| text == ".PNG")
            .expect("the first format cell should be visible");
        let cell_shapes: Vec<_> = rect_shapes(&first)
            .into_iter()
            .filter(|(rect, _, _)| {
                (rect.width() - 232.0).abs() < 1.0
                    && (rect.height() - 54.0).abs() < 1.0
                    && rect.contains(*cell_text)
            })
            .collect();
        assert!(
            cell_shapes.iter().any(|(_, fill, _)| *fill == CARD),
            "the resting format cell should be filled with CARD: {cell_shapes:?}"
        );
        assert!(
            cell_shapes
                .iter()
                .any(|(_, _, stroke)| stroke.color == BORDER),
            "the resting format cell should have a BORDER stroke: {cell_shapes:?}"
        );

        let hovered = conversion_frame(&mut app, &context, Some(*cell_text + Vec2::new(12.0, 8.0)));
        let hovered_shapes: Vec<_> = rect_shapes(&hovered)
            .into_iter()
            .filter(|(rect, _, _)| {
                (rect.width() - 232.0).abs() < 1.0
                    && (rect.height() - 54.0).abs() < 1.0
                    && rect.contains(*cell_text)
            })
            .collect();
        assert!(
            hovered_shapes.iter().any(|(_, fill, _)| *fill == HOVER_BG),
            "the hovered format cell should be filled with HOVER_BG: {hovered_shapes:?}"
        );
        assert!(
            hovered_shapes
                .iter()
                .any(|(_, _, stroke)| stroke.color == PRIMARY),
            "the hovered format cell should have a PRIMARY stroke: {hovered_shapes:?}"
        );

        let mut checked = false;
        let render_button = |pointer: Option<egui::Pos2>, checked: &mut bool| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(300.0, 200.0),
                )),
                ..Default::default()
            };
            if let Some(position) = pointer {
                input.events.push(egui::Event::PointerMoved(position));
            }
            context.run(input, |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    let _ = ui.button("Standard");
                    let _ = checkbox(ui, checked, "Checkbox");
                });
            })
        };
        let first_button = render_button(None, &mut checked);
        let (_, button_text) = text_shapes(&first_button)
            .into_iter()
            .find(|(text, _)| text == "Standard")
            .expect("the standard button should be visible");
        let hovered_button = render_button(Some(button_text + Vec2::new(8.0, 6.0)), &mut checked);
        let button_hover = rect_shapes(&hovered_button)
            .into_iter()
            .find(|(rect, fill, stroke)| {
                rect.contains(button_text + Vec2::new(8.0, 6.0))
                    && *fill == HOVER_BG
                    && stroke.color == PRIMARY
            })
            .expect("the hovered standard button should use the shared hover fill and border");
        assert_eq!(button_hover.1, HOVER_BG);
        assert_eq!(button_hover.2.color, PRIMARY);
    }

    #[test]
    fn format_card_descriptions_are_truncated_to_fit() {
        for (input, filter, extension, description_start) in [
            (Some(InputFormat::Video), "aac", ".AAC", "raw ADTS AAC"),
            (
                Some(InputFormat::Png),
                "pbm",
                ".PBM",
                "Portable bitmap format",
            ),
            (
                None,
                "encapsulated postscript interchange",
                ".EPI",
                "Encapsulated PostScript Interchange",
            ),
        ] {
            let context = egui::Context::default();
            apply_theme(&context);
            let mut app = ConvertApp {
                page: AppPage::Conversion,
                input_format_override: input,
                search_filter: filter.to_owned(),
                ..Default::default()
            };
            let output = conversion_frame(&mut app, &context, None);
            let shapes = text_shapes(&output);
            let (_, extension_pos) = shapes
                .iter()
                .find(|(text, _)| text == extension)
                .unwrap_or_else(|| panic!("missing {extension} card"));
            let card = rect_shapes(&output)
                .into_iter()
                .find(|(rect, _, _)| {
                    (rect.height() - 54.0).abs() < 1.0 && rect.contains(*extension_pos)
                })
                .map(|(rect, _, _)| rect)
                .unwrap_or_else(|| panic!("missing {extension} card rect"));
            let (description, elided, description_pos, description_size) = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text)
                        if text.galley.text().starts_with(description_start)
                            && card.contains(text.pos) =>
                    {
                        Some((
                            text.galley
                                .rows
                                .iter()
                                .map(|row| row.text())
                                .collect::<String>(),
                            text.galley.elided,
                            text.pos,
                            text.galley.size(),
                        ))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {extension} description"));
            assert!(
                elided && description.ends_with('…'),
                "{extension} description should be elided: {description:?}"
            );
            assert!(
                description_pos.x + description_size.x <= card.right() - 12.0 + 0.5,
                "{extension} description should fit inside the card: {description_pos:?} {description_size:?} {card:?}"
            );
        }
    }

    fn ffmpeg_stub() -> &'static Path {
        static STUB: OnceLock<PathBuf> = OnceLock::new();
        STUB.get_or_init(|| {
            let directory = std::env::temp_dir()
                .join(format!("convert2it-gui-ffmpeg-stub-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let source = directory.join("ffmpeg_stub.rs");
            std::fs::write(
                &source,
                r#"
use std::{env, fs, process};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Ok(code) = env::var("STUB_EXIT") {
        process::exit(code.parse().unwrap_or(1));
    }
    if let Some(output) = args.last() {
        fs::copy(env::var("STUB_OUTPUT").unwrap(), output).unwrap();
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

    struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl EnvGuard {
        fn set(&mut self, key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> &mut Self {
            self.0.push((key, std::env::var_os(key)));
            std::env::set_var(key, value);
            self
        }
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (key, value) in self.0.drain(..).rev() {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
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

    #[derive(Default)]
    struct MemoryStorage(HashMap<String, String>);

    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }

        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }

        fn flush(&mut self) {}
    }

    fn non_default_settings_options() -> ConversionOptions {
        ConversionOptions {
            jpeg_quality: Some(91),
            png_compression: Some(8),
            webp_quality: Some(90),
            webp_lossless: true,
            archive_compression: Some(2),
            audio_sample_rate: Some(48_000),
            audio_channels: Some(AudioChannels::Stereo),
            audio_track: Some(1),
            audio_bit_depth: AudioBitDepth::Bit24,
            mp3_bitrate: Mp3Bitrate::Kbps320,
            image_background: [12, 34, 56],
            image_apply_exif_orientation: false,
            pdf_page_size: PdfPageSize::Letter,
            pdf_orientation: PdfOrientation::Landscape,
            pdf_image_fit: PdfImageFit::Cover,
            pdf_font_size: 14,
            pdf_margin: 24,
            epub_toc: true,
            video_frame_time_ms: 1_250,
            video_thumbnail_width: 480,
            audio_container_codec: AudioContainerCodec::Aac,
            trace_preset: TracePreset::Detailed,
            trace_colors: Some(32),
        }
    }

    struct CloseAfterFirstFrame {
        app: ConvertApp,
    }

    impl eframe::App for CloseAfterFirstFrame {
        fn update(&mut self, context: &egui::Context, frame: &mut eframe::Frame) {
            self.app.update(context, frame);
            context.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        fn save(&mut self, storage: &mut dyn eframe::Storage) {
            self.app.save(storage);
        }
    }

    const DISK_TEST_APP_ID: &str = "Convert to it! disk storage test";

    fn run_hidden_eframe(
        persistence_path: &Path,
        app_creator: eframe::AppCreator<'static>,
    ) -> eframe::Result<()> {
        eframe::run_native(
            DISK_TEST_APP_ID,
            eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default()
                    .with_inner_size([64.0, 64.0])
                    .with_position(egui::pos2(-10_000.0, -10_000.0))
                    .with_visible(false),
                persistence_path: Some(persistence_path.to_path_buf()),
                run_and_return: true,
                event_loop_builder: Some(Box::new(|builder| {
                    #[cfg(target_os = "windows")]
                    {
                        use winit::platform::windows::EventLoopBuilderExtWindows as _;
                        builder.with_any_thread(true);
                    }
                    #[cfg(not(target_os = "windows"))]
                    let _ = builder;
                })),
                ..Default::default()
            },
            app_creator,
        )
    }

    fn write_settings_via_real_eframe(
        persistence_path: &Path,
        output_directory: &Path,
        target: OutputFormat,
        conversion_options: ConversionOptions,
    ) {
        let output_directory = output_directory.to_path_buf();
        let result = run_hidden_eframe(
            persistence_path,
            Box::new(move |creation_context| {
                apply_theme(&creation_context.egui_ctx);
                let mut app = ConvertApp::from_storage(creation_context.storage);
                app.output_directory = Some(output_directory);
                app.target = Some(target);
                app.conversion_options = conversion_options;
                Ok(Box::new(CloseAfterFirstFrame { app }))
            }),
        );
        assert!(
            result.is_ok(),
            "eframe disk-storage save failed: {result:?}"
        );
    }

    type LoadedSettings = (Option<PathBuf>, Option<OutputFormat>, ConversionOptions);

    fn read_settings_via_real_eframe(persistence_path: &Path) -> LoadedSettings {
        let loaded = Arc::new(Mutex::new(None::<LoadedSettings>));
        let loaded_for_creator = Arc::clone(&loaded);
        let result = run_hidden_eframe(
            persistence_path,
            Box::new(move |creation_context| {
                apply_theme(&creation_context.egui_ctx);
                let app = ConvertApp::from_storage(creation_context.storage);
                *loaded_for_creator.lock().unwrap() = Some((
                    app.output_directory.clone(),
                    app.target,
                    app.conversion_options,
                ));
                Ok(Box::new(CloseAfterFirstFrame { app }))
            }),
        );
        assert!(
            result.is_ok(),
            "eframe disk-storage load failed: {result:?}"
        );
        let settings = loaded
            .lock()
            .unwrap()
            .take()
            .expect("eframe app creator did not run");
        settings
    }

    fn disk_test_directory(label: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "convert2it-eframe-disk-{label}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn secondary_text_clears_the_body_contrast_target() {
        fn luminance(color: Color32) -> f64 {
            fn channel(value: u8) -> f64 {
                let value = f64::from(value) / 255.0;
                if value <= 0.039_28 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            }
            0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
        }

        fn contrast(foreground: Color32, background: Color32) -> f64 {
            let foreground = luminance(foreground);
            let background = luminance(background);
            let lighter = foreground.max(background);
            let darker = foreground.min(background);
            (lighter + 0.05) / (darker + 0.05)
        }

        for background in [BG, CARD, SOFT] {
            let ratio = contrast(MUTED, background);
            assert!(
                ratio >= 4.5,
                "MUTED on {background:?} is {ratio:.2}:1, under the 4.5:1 body-text target"
            );
        }
    }

    #[test]
    fn settings_round_trip_through_eframe_storage() {
        let directory = std::env::temp_dir().join(format!(
            "convert2it-settings-round-trip-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let options = non_default_settings_options();
        let mut app = ConvertApp {
            output_directory: Some(directory.clone()),
            target: Some(OutputFormat::Jpeg),
            conversion_options: options,
            ..Default::default()
        };
        let mut storage = MemoryStorage::default();
        eframe::App::save(&mut app, &mut storage);

        let restored = ConvertApp::from_storage(Some(&storage));
        assert_eq!(restored.output_directory, Some(directory.clone()));
        assert_eq!(restored.target, Some(OutputFormat::Jpeg));
        assert_eq!(restored.conversion_options, options);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    #[ignore = "opens a native eframe window; run explicitly to verify real disk persistence"]
    fn settings_round_trip_through_real_eframe_disk_storage() {
        let directory = disk_test_directory("round-trip");
        let output_directory = directory.join("output");
        std::fs::create_dir_all(&output_directory).unwrap();
        let persistence = directory.join("app.ron");
        let options = non_default_settings_options();

        write_settings_via_real_eframe(
            &persistence,
            &output_directory,
            OutputFormat::Jpeg,
            options,
        );

        let blob = std::fs::read_to_string(&persistence)
            .expect("eframe should have written its disk-backed app.ron");
        assert!(
            blob.contains(SETTINGS_KEY),
            "eframe's app.ron did not contain the persisted settings key: {blob}"
        );

        let (restored_output, restored_target, restored_options) =
            read_settings_via_real_eframe(&persistence);
        assert_eq!(restored_output, Some(output_directory));
        assert_eq!(restored_target, Some(OutputFormat::Jpeg));
        assert_eq!(restored_options, options);

        let cases: [(&str, Option<&str>); 3] = [
            ("absent", None),
            ("empty", Some("")),
            ("corrupt", Some("{ this is not a RON map")),
        ];
        for (label, contents) in cases {
            let _ = std::fs::remove_file(&persistence);
            if let Some(contents) = contents {
                std::fs::write(&persistence, contents).unwrap();
            }
            let (output, target, options) = read_settings_via_real_eframe(&persistence);
            assert_eq!(output, default_output_directory(), "{label} blob");
            assert_eq!(target, None, "{label} blob");
            assert_eq!(options, ConversionOptions::default(), "{label} blob");
        }

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn persistence_path_is_writable_in_supplied_directory() {
        let root = disk_test_directory("persistence-path");
        let directory = root.join("data");
        let path =
            persistence_path_in(&directory).expect("persistence directory should be creatable");
        assert_eq!(path, directory.join("app.ron"));
        assert!(directory.is_dir());

        std::fs::write(&path, b"probe").expect("persistence file should be writable");
        std::fs::remove_file(&path).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn production_native_options_pass_persistence_path() {
        let path = std::env::temp_dir().join(format!(
            "convert2it-native-options-{}.ron",
            std::process::id()
        ));
        let options = native_options(Some(path.clone()));
        assert_eq!(options.persistence_path, Some(path));
    }

    #[test]
    fn production_native_options_open_at_the_default_window_size() {
        let options = native_options(None);
        assert!(!options.persist_window);
        assert_eq!(
            options.viewport.inner_size,
            Some(egui::vec2(DEFAULT_WINDOW_SIZE[0], DEFAULT_WINDOW_SIZE[1]))
        );
        let hook = options
            .window_builder
            .expect("native options should force the startup window");
        let restored = egui::ViewportBuilder::default()
            .with_title(APP_ID)
            .with_inner_size([1920.0, 1080.0])
            .with_position(egui::pos2(0.0, 0.0))
            .with_maximized(true)
            .with_fullscreen(true);
        let viewport = hook(restored);
        assert_eq!(
            viewport.inner_size,
            Some(egui::vec2(DEFAULT_WINDOW_SIZE[0], DEFAULT_WINDOW_SIZE[1]))
        );
        assert_eq!(
            viewport.min_inner_size,
            Some(egui::vec2(MIN_WINDOW_SIZE[0], MIN_WINDOW_SIZE[1]))
        );
        assert_eq!(viewport.maximized, Some(false));
        assert_eq!(viewport.fullscreen, Some(false));
        assert_eq!(viewport.position, None);
        assert_eq!(viewport.title.as_deref(), Some(APP_ID));
    }

    #[test]
    fn absent_settings_storage_uses_defaults() {
        let app = ConvertApp::from_storage(None);
        assert_eq!(app.output_directory, default_output_directory());
        assert_eq!(app.target, None);
        assert_eq!(app.conversion_options, ConversionOptions::default());
    }

    #[test]
    fn corrupt_settings_storage_falls_back_to_defaults_without_panicking() {
        for blob in [
            "{not valid json",
            "{}",
            "{\"output_directory\":42,\"target\":\"Bogus\"}",
        ] {
            let mut storage = MemoryStorage::default();
            eframe::Storage::set_string(&mut storage, SETTINGS_KEY, blob.to_owned());
            let app = ConvertApp::from_storage(Some(&storage));
            assert_eq!(app.output_directory, default_output_directory());
            assert_eq!(app.target, None);
            assert_eq!(app.conversion_options, ConversionOptions::default());
        }
    }

    fn test_conversion_job(receiver: Receiver<ConversionEvent>) -> ConversionJob {
        ConversionJob {
            receiver,
            cancel: Arc::new(AtomicBool::new(false)),
            completed: 0,
            total: 3,
            message: "Preparing...".to_owned(),
            source_label: "TXT".to_owned(),
            target_label: ".JSON".to_owned(),
        }
    }

    fn ffmpeg_targets() -> Vec<OutputFormat> {
        OutputFormat::ALL
            .iter()
            .copied()
            .filter(|format| format.is_ffmpeg_target())
            .collect()
    }

    fn ffmpeg_audio_targets() -> Vec<OutputFormat> {
        ffmpeg_targets()
            .into_iter()
            .filter(|format| format.is_audio_target())
            .collect()
    }

    fn ffmpeg_image_targets() -> Vec<OutputFormat> {
        ffmpeg_targets()
            .into_iter()
            .filter(|format| {
                matches!(
                    format.ffmpeg_format().map(|format| format.spec().kind),
                    Some(FfmpegKind::Video | FfmpegKind::Image)
                )
            })
            .collect()
    }

    #[test]
    fn dashed_border_outline_follows_all_rounded_corners() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(100.0, 50.0));
        let points = rounded_rect_outline(rect, 10.0);

        assert_eq!(points.first(), points.last());
        assert!(points.iter().any(|point| point.x > 90.0 && point.y < 10.0));
        assert!(points.iter().any(|point| point.x < 10.0 && point.y > 40.0));
    }

    #[test]
    fn image_files_only_offer_supported_image_and_archive_outputs() {
        let mut expected = vec![
            OutputFormat::Png,
            OutputFormat::Jpeg,
            OutputFormat::Webp,
            OutputFormat::Gif,
            OutputFormat::Bmp,
            OutputFormat::Tiff,
            OutputFormat::Ico,
            OutputFormat::Ppm,
            OutputFormat::Pbm,
            OutputFormat::Pgm,
            OutputFormat::Pam,
            OutputFormat::Tga,
            OutputFormat::Qoi,
            OutputFormat::Hdr,
            OutputFormat::Farbfeld,
            OutputFormat::Pdf,
            OutputFormat::Pclm,
            OutputFormat::Pwg,
            OutputFormat::Text,
            OutputFormat::Mp4,
            OutputFormat::Webm,
            OutputFormat::Mov,
            OutputFormat::Avi,
            OutputFormat::Mkv,
            OutputFormat::Zip,
            OutputFormat::Tar,
            OutputFormat::TarGz,
            OutputFormat::Gzip,
            OutputFormat::SevenZip,
            OutputFormat::Bz2,
            OutputFormat::Xz,
            OutputFormat::Svg,
            OutputFormat::Svgz,
            OutputFormat::Epub,
            OutputFormat::Mobi,
            OutputFormat::Azw3,
            OutputFormat::Html,
            OutputFormat::Apng,
            OutputFormat::Jxl,
            OutputFormat::Avif,
            OutputFormat::Gif87,
            OutputFormat::Jng,
            OutputFormat::Dds,
            OutputFormat::Psd,
            OutputFormat::Icns,
            OutputFormat::Cur,
            OutputFormat::Docx,
            OutputFormat::Pptx,
            OutputFormat::Ai,
            OutputFormat::Eps,
            OutputFormat::Ps,
            OutputFormat::Epi,
            OutputFormat::Pcl,
            OutputFormat::Mpc,
        ];
        expected.extend(ffmpeg_image_targets());
        expected.extend([
            OutputFormat::Exr,
            OutputFormat::Jp2,
            OutputFormat::J2k,
            OutputFormat::J2c,
            OutputFormat::Jpc,
            OutputFormat::Jpm,
            OutputFormat::Jpt,
            OutputFormat::Jps,
            OutputFormat::Pcx,
            OutputFormat::Xpm,
            OutputFormat::Xbm,
            OutputFormat::Wbmp,
            OutputFormat::Vst,
            OutputFormat::Sgi,
            OutputFormat::Sf3,
            OutputFormat::Rgb,
            OutputFormat::Ras,
            OutputFormat::Ptif,
            OutputFormat::Psb,
            OutputFormat::Pfm,
            OutputFormat::Pdb,
            OutputFormat::Pct,
            OutputFormat::G3,
            OutputFormat::Group4,
            OutputFormat::Dpx,
            OutputFormat::Aseprite,
            OutputFormat::Ase,
            OutputFormat::Fits,
            OutputFormat::Ani,
            OutputFormat::Pnm,
            OutputFormat::Pkm,
            OutputFormat::Brarchive,
            OutputFormat::Wim,
            OutputFormat::Rgba,
            OutputFormat::Apf,
            OutputFormat::Otb,
            OutputFormat::Mcmap,
            OutputFormat::Lzh,
        ]);
        assert_eq!(available_targets(Some(InputFormat::Webp)), expected);
    }

    #[test]
    fn text_files_offer_the_encodings_supported_by_the_web_handler() {
        assert_eq!(
            available_targets(Some(InputFormat::Text)),
            [
                OutputFormat::Png,
                OutputFormat::Jpeg,
                OutputFormat::Webp,
                OutputFormat::Gif,
                OutputFormat::Bmp,
                OutputFormat::Tiff,
                OutputFormat::Ico,
                OutputFormat::Ppm,
                OutputFormat::Pbm,
                OutputFormat::Pgm,
                OutputFormat::Pam,
                OutputFormat::Tga,
                OutputFormat::Qoi,
                OutputFormat::Hdr,
                OutputFormat::Farbfeld,
                OutputFormat::Pdf,
                OutputFormat::Pclm,
                OutputFormat::Pwg,
                OutputFormat::Text,
                OutputFormat::TextUtf8NoBom,
                OutputFormat::TextUtf8Bom,
                OutputFormat::TextUtf16Le,
                OutputFormat::TextUtf16Be,
                OutputFormat::TextUtf32Le,
                OutputFormat::TextUtf32Be,
                OutputFormat::TextUtf1,
                OutputFormat::TextUtf7,
                OutputFormat::TextUtf8Mod,
                OutputFormat::TextUtfEBCDIC,
                OutputFormat::Csv,
                OutputFormat::Json,
                OutputFormat::Xml,
                OutputFormat::Yaml,
                OutputFormat::Toml,
                OutputFormat::Mp4,
                OutputFormat::Webm,
                OutputFormat::Mov,
                OutputFormat::Avi,
                OutputFormat::Mkv,
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::Cbz,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Svg,
                OutputFormat::Svgz,
                OutputFormat::Epub,
                OutputFormat::Mobi,
                OutputFormat::Azw3,
                OutputFormat::Html,
                OutputFormat::Markdown,
                OutputFormat::Apng,
                OutputFormat::Jxl,
                OutputFormat::Avif,
                OutputFormat::Gif87,
                OutputFormat::Jng,
                OutputFormat::Dds,
                OutputFormat::Psd,
                OutputFormat::Icns,
                OutputFormat::Cur,
                OutputFormat::Docx,
                OutputFormat::Pptx,
                OutputFormat::Xlsx,
                OutputFormat::Eps,
                OutputFormat::Ps,
                OutputFormat::Epi,
                OutputFormat::Pcl,
                OutputFormat::Mpc,
                OutputFormat::Latex,
                OutputFormat::Rtf,
                OutputFormat::Bbcode,
                OutputFormat::Man,
                OutputFormat::AsciiDoc,
                OutputFormat::Ansi,
                OutputFormat::Bibtex,
                OutputFormat::Djot,
                OutputFormat::DokuWiki,
                OutputFormat::Fb2,
                OutputFormat::Fodt,
                OutputFormat::Haddock,
                OutputFormat::Icml,
                OutputFormat::Ipynb,
                OutputFormat::Jira,
                OutputFormat::Markua,
                OutputFormat::Mathml,
                OutputFormat::Ms,
                OutputFormat::Muse,
                OutputFormat::Odt,
                OutputFormat::Opml,
                OutputFormat::Org,
                OutputFormat::Rst,
                OutputFormat::T2t,
                OutputFormat::Texi,
                OutputFormat::Textile,
                OutputFormat::Typst,
                OutputFormat::Wiki,
                OutputFormat::Xwiki,
                OutputFormat::Zimwiki,
                OutputFormat::Json5,
                OutputFormat::Jsonc,
                OutputFormat::Ini,
                OutputFormat::Jsonl,
                OutputFormat::Bson,
                OutputFormat::Toon,
                OutputFormat::Pbf,
                OutputFormat::Lang,
                OutputFormat::Bat,
                OutputFormat::C,
                OutputFormat::Cpp,
                OutputFormat::Cs,
                OutputFormat::Go,
                OutputFormat::Js,
                OutputFormat::Py,
                OutputFormat::Rs,
                OutputFormat::Sh,
                OutputFormat::Exr,
                OutputFormat::Jp2,
                OutputFormat::J2k,
                OutputFormat::J2c,
                OutputFormat::Jpc,
                OutputFormat::Jpm,
                OutputFormat::Jpt,
                OutputFormat::Jps,
                OutputFormat::Pcx,
                OutputFormat::Xpm,
                OutputFormat::Xbm,
                OutputFormat::Wbmp,
                OutputFormat::Vst,
                OutputFormat::Sgi,
                OutputFormat::Sf3,
                OutputFormat::Rgb,
                OutputFormat::Ras,
                OutputFormat::Ptif,
                OutputFormat::Psb,
                OutputFormat::Pfm,
                OutputFormat::Pdb,
                OutputFormat::Pct,
                OutputFormat::G3,
                OutputFormat::Group4,
                OutputFormat::Dpx,
                OutputFormat::Aseprite,
                OutputFormat::Ase,
                OutputFormat::Fits,
                OutputFormat::Ani,
                OutputFormat::Pnm,
                OutputFormat::Pkm,
                OutputFormat::Brarchive,
                OutputFormat::Cbt,
                OutputFormat::Cb7,
                OutputFormat::Wim,
                OutputFormat::Rgba,
                OutputFormat::Apf,
                OutputFormat::Otb,
                OutputFormat::Ic,
                OutputFormat::Lzh,
            ]
        );
    }

    #[test]
    fn html_and_markdown_files_offer_pdf() {
        for input in [InputFormat::Html, InputFormat::Markdown] {
            let targets = available_targets(Some(input));
            assert!(
                targets.contains(&OutputFormat::Pdf),
                "{} does not offer PDF",
                input.label()
            );
        }
    }

    #[test]
    fn epub_files_offer_text_markup_and_pdf_outputs() {
        // An ebook becomes text, a document or a PDF, never an image: one
        // conversion is one input format to one output. The archive targets
        // every input offers stay available, so an EPUB can still be re-packed
        // as one.
        assert_eq!(
            available_targets(Some(InputFormat::Epub)),
            [
                OutputFormat::Pdf,
                OutputFormat::Pclm,
                OutputFormat::Pwg,
                OutputFormat::Text,
                OutputFormat::TextUtf8NoBom,
                OutputFormat::TextUtf8Bom,
                OutputFormat::TextUtf16Le,
                OutputFormat::TextUtf16Be,
                OutputFormat::TextUtf32Le,
                OutputFormat::TextUtf32Be,
                OutputFormat::Mp4,
                OutputFormat::Webm,
                OutputFormat::Mov,
                OutputFormat::Avi,
                OutputFormat::Mkv,
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::Cbz,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Mobi,
                OutputFormat::Azw3,
                OutputFormat::Html,
                OutputFormat::Markdown,
                OutputFormat::Docx,
                OutputFormat::Pptx,
                OutputFormat::Latex,
                OutputFormat::Rtf,
                OutputFormat::Bbcode,
                OutputFormat::Man,
                OutputFormat::AsciiDoc,
                OutputFormat::Ansi,
                OutputFormat::Bibtex,
                OutputFormat::Djot,
                OutputFormat::DokuWiki,
                OutputFormat::Fb2,
                OutputFormat::Fodt,
                OutputFormat::Haddock,
                OutputFormat::Icml,
                OutputFormat::Ipynb,
                OutputFormat::Jira,
                OutputFormat::Markua,
                OutputFormat::Mathml,
                OutputFormat::Ms,
                OutputFormat::Muse,
                OutputFormat::Odt,
                OutputFormat::Opml,
                OutputFormat::Org,
                OutputFormat::Rst,
                OutputFormat::T2t,
                OutputFormat::Texi,
                OutputFormat::Textile,
                OutputFormat::Typst,
                OutputFormat::Wiki,
                OutputFormat::Xwiki,
                OutputFormat::Zimwiki,
                OutputFormat::Brarchive,
                OutputFormat::Cbt,
                OutputFormat::Cb7,
                OutputFormat::Wim,
                OutputFormat::Lzh,
            ]
        );
    }

    #[test]
    fn pdf_files_offer_raster_and_text_outputs() {
        assert_eq!(
            available_targets(Some(InputFormat::Pdf)),
            [
                OutputFormat::Png,
                OutputFormat::Jpeg,
                OutputFormat::Webp,
                OutputFormat::Gif,
                OutputFormat::Bmp,
                OutputFormat::Tiff,
                OutputFormat::Ico,
                OutputFormat::Ppm,
                OutputFormat::Pbm,
                OutputFormat::Pgm,
                OutputFormat::Pam,
                OutputFormat::Tga,
                OutputFormat::Qoi,
                OutputFormat::Hdr,
                OutputFormat::Farbfeld,
                OutputFormat::Pclm,
                OutputFormat::Pwg,
                OutputFormat::Text,
                OutputFormat::TextUtf8NoBom,
                OutputFormat::TextUtf8Bom,
                OutputFormat::TextUtf16Le,
                OutputFormat::TextUtf16Be,
                OutputFormat::TextUtf32Le,
                OutputFormat::TextUtf32Be,
                OutputFormat::Csv,
                OutputFormat::Json,
                OutputFormat::Xml,
                OutputFormat::Mp4,
                OutputFormat::Webm,
                OutputFormat::Mov,
                OutputFormat::Avi,
                OutputFormat::Mkv,
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::Cbz,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Svg,
                OutputFormat::Svgz,
                OutputFormat::Epub,
                OutputFormat::Mobi,
                OutputFormat::Azw3,
                OutputFormat::Html,
                OutputFormat::Markdown,
                OutputFormat::Apng,
                OutputFormat::Jxl,
                OutputFormat::Avif,
                OutputFormat::Gif87,
                OutputFormat::Jng,
                OutputFormat::Dds,
                OutputFormat::Psd,
                OutputFormat::Icns,
                OutputFormat::Cur,
                OutputFormat::Docx,
                OutputFormat::Pptx,
                OutputFormat::Ai,
                OutputFormat::Eps,
                OutputFormat::Ps,
                OutputFormat::Epi,
                OutputFormat::Pcl,
                OutputFormat::Mpc,
                OutputFormat::Latex,
                OutputFormat::Rtf,
                OutputFormat::Bbcode,
                OutputFormat::Man,
                OutputFormat::AsciiDoc,
                OutputFormat::Ansi,
                OutputFormat::Bibtex,
                OutputFormat::Djot,
                OutputFormat::DokuWiki,
                OutputFormat::Fb2,
                OutputFormat::Fodt,
                OutputFormat::Haddock,
                OutputFormat::Icml,
                OutputFormat::Ipynb,
                OutputFormat::Jira,
                OutputFormat::Markua,
                OutputFormat::Mathml,
                OutputFormat::Ms,
                OutputFormat::Muse,
                OutputFormat::Odt,
                OutputFormat::Opml,
                OutputFormat::Org,
                OutputFormat::Rst,
                OutputFormat::T2t,
                OutputFormat::Texi,
                OutputFormat::Textile,
                OutputFormat::Typst,
                OutputFormat::Wiki,
                OutputFormat::Xwiki,
                OutputFormat::Zimwiki,
                OutputFormat::Exr,
                OutputFormat::Jp2,
                OutputFormat::J2k,
                OutputFormat::J2c,
                OutputFormat::Jpc,
                OutputFormat::Jpm,
                OutputFormat::Jpt,
                OutputFormat::Jps,
                OutputFormat::Pcx,
                OutputFormat::Xpm,
                OutputFormat::Xbm,
                OutputFormat::Wbmp,
                OutputFormat::Vst,
                OutputFormat::Sgi,
                OutputFormat::Sf3,
                OutputFormat::Rgb,
                OutputFormat::Ras,
                OutputFormat::Ptif,
                OutputFormat::Psb,
                OutputFormat::Pfm,
                OutputFormat::Pdb,
                OutputFormat::Pct,
                OutputFormat::G3,
                OutputFormat::Group4,
                OutputFormat::Dpx,
                OutputFormat::Aseprite,
                OutputFormat::Ase,
                OutputFormat::Fits,
                OutputFormat::Ani,
                OutputFormat::Pnm,
                OutputFormat::Pkm,
                OutputFormat::Brarchive,
                OutputFormat::Cbt,
                OutputFormat::Cb7,
                OutputFormat::Wim,
                OutputFormat::Rgba,
                OutputFormat::Apf,
                OutputFormat::Otb,
                OutputFormat::Lzh,
            ]
        );
    }

    #[test]
    fn svg_inputs_offer_svg_svgz_and_raster_outputs() {
        let targets = available_targets(Some(InputFormat::Svg));
        assert!(targets.contains(&OutputFormat::Svg));
        assert!(targets.contains(&OutputFormat::Svgz));
        assert!(targets.contains(&OutputFormat::Png));
        assert!(targets.contains(&OutputFormat::Pdf));
        assert!(!targets.contains(&OutputFormat::Mp3));
    }

    #[test]
    fn bmp_and_tiff_files_offer_supported_image_outputs() {
        let mut expected = vec![
            OutputFormat::Png,
            OutputFormat::Jpeg,
            OutputFormat::Webp,
            OutputFormat::Gif,
            OutputFormat::Bmp,
            OutputFormat::Tiff,
            OutputFormat::Ico,
            OutputFormat::Ppm,
            OutputFormat::Pbm,
            OutputFormat::Pgm,
            OutputFormat::Pam,
            OutputFormat::Tga,
            OutputFormat::Qoi,
            OutputFormat::Hdr,
            OutputFormat::Farbfeld,
            OutputFormat::Pdf,
            OutputFormat::Pclm,
            OutputFormat::Pwg,
            OutputFormat::Text,
            OutputFormat::Mp4,
            OutputFormat::Webm,
            OutputFormat::Mov,
            OutputFormat::Avi,
            OutputFormat::Mkv,
            OutputFormat::Zip,
            OutputFormat::Tar,
            OutputFormat::TarGz,
            OutputFormat::Gzip,
            OutputFormat::SevenZip,
            OutputFormat::Bz2,
            OutputFormat::Xz,
            OutputFormat::Svg,
            OutputFormat::Svgz,
            OutputFormat::Epub,
            OutputFormat::Mobi,
            OutputFormat::Azw3,
            OutputFormat::Html,
            OutputFormat::Apng,
            OutputFormat::Jxl,
            OutputFormat::Avif,
            OutputFormat::Gif87,
            OutputFormat::Jng,
            OutputFormat::Dds,
            OutputFormat::Psd,
            OutputFormat::Icns,
            OutputFormat::Cur,
            OutputFormat::Docx,
            OutputFormat::Pptx,
            OutputFormat::Ai,
            OutputFormat::Eps,
            OutputFormat::Ps,
            OutputFormat::Epi,
            OutputFormat::Pcl,
            OutputFormat::Mpc,
        ];
        expected.extend(ffmpeg_image_targets());
        expected.extend([
            OutputFormat::Exr,
            OutputFormat::Jp2,
            OutputFormat::J2k,
            OutputFormat::J2c,
            OutputFormat::Jpc,
            OutputFormat::Jpm,
            OutputFormat::Jpt,
            OutputFormat::Jps,
            OutputFormat::Pcx,
            OutputFormat::Xpm,
            OutputFormat::Xbm,
            OutputFormat::Wbmp,
            OutputFormat::Vst,
            OutputFormat::Sgi,
            OutputFormat::Sf3,
            OutputFormat::Rgb,
            OutputFormat::Ras,
            OutputFormat::Ptif,
            OutputFormat::Psb,
            OutputFormat::Pfm,
            OutputFormat::Pdb,
            OutputFormat::Pct,
            OutputFormat::G3,
            OutputFormat::Group4,
            OutputFormat::Dpx,
            OutputFormat::Aseprite,
            OutputFormat::Ase,
            OutputFormat::Fits,
            OutputFormat::Ani,
            OutputFormat::Pnm,
            OutputFormat::Pkm,
            OutputFormat::Brarchive,
            OutputFormat::Wim,
            OutputFormat::Rgba,
            OutputFormat::Apf,
            OutputFormat::Otb,
            OutputFormat::Mcmap,
            OutputFormat::Lzh,
        ]);
        for input in [InputFormat::Bmp, InputFormat::Tiff] {
            assert_eq!(available_targets(Some(input)), expected);
        }
    }

    #[test]
    fn conversion_page_lists_all_formats_when_no_file_is_selected() {
        assert_eq!(available_targets(None), OutputFormat::ALL);
    }

    #[test]
    fn unknown_files_only_offer_archive_outputs() {
        assert_eq!(
            available_targets(Some(InputFormat::Any)),
            [
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Lzh,
                OutputFormat::Wim,
            ]
        );
    }

    #[test]
    fn mixed_inputs_only_offer_archive_outputs() {
        assert_eq!(
            available_targets(Some(InputFormat::Mixed)),
            [
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Lzh,
                OutputFormat::Wim,
            ]
        );
    }

    #[test]
    fn zip_files_only_offer_archive_outputs() {
        assert_eq!(
            available_targets(Some(InputFormat::Archive)),
            [
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::Cbz,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Brarchive,
                OutputFormat::Cbt,
                OutputFormat::Cb7,
                OutputFormat::Wim,
                OutputFormat::Sb3,
                OutputFormat::Lzh,
            ]
        );
    }

    #[test]
    fn tar_gz_files_only_offer_archive_outputs() {
        assert_eq!(
            available_targets(Some(InputFormat::Archive)),
            [
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::Cbz,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Brarchive,
                OutputFormat::Cbt,
                OutputFormat::Cb7,
                OutputFormat::Wim,
                OutputFormat::Sb3,
                OutputFormat::Lzh,
            ]
        );
    }

    #[test]
    fn rar_and_seven_zip_inputs_offer_archive_outputs() {
        for input in [InputFormat::Rar, InputFormat::SevenZip] {
            assert_eq!(
                available_targets(Some(input)),
                [
                    OutputFormat::Zip,
                    OutputFormat::Tar,
                    OutputFormat::TarGz,
                    OutputFormat::Gzip,
                    OutputFormat::Cbz,
                    OutputFormat::SevenZip,
                    OutputFormat::Bz2,
                    OutputFormat::Xz,
                    OutputFormat::Brarchive,
                    OutputFormat::Cbt,
                    OutputFormat::Cb7,
                    OutputFormat::Wim,
                    OutputFormat::Lzh
                ]
            );
        }
    }
    #[test]
    fn audio_track_picker_defaults_to_auto_and_uses_probed_metadata() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-interleaved-tracks.mkv");
        let choices = audio_tracks_from_path(&path).unwrap();

        assert!(!audio_track_picker_is_visible(&[]));
        assert!(!audio_track_picker_is_visible(&choices[..1]));
        assert!(audio_track_picker_is_visible(&choices));
        assert_eq!(
            audio_track_selection_label(&ConversionOptions::default(), &choices),
            "Auto (first track)"
        );
        let first = audio_track_selection_label(
            &ConversionOptions {
                audio_track: Some(0),
                ..Default::default()
            },
            &choices,
        );
        assert_eq!(first, "#1 · stream 3 · eng · AC-3 · 5.1 · 48.0 kHz");
        let second = audio_track_selection_label(
            &ConversionOptions {
                audio_track: Some(1),
                ..Default::default()
            },
            &choices,
        );
        assert_eq!(second, "#2 · stream 4 · fra · AC-3 · 5.1 · 48.0 kHz");

        let mut no_language = choices[0].clone();
        no_language.language = None;
        no_language.index = 0;
        no_language.id = 1;
        assert_eq!(no_language.label(), "#1 · AC-3 · 5.1 · 48.0 kHz");
    }

    #[test]
    fn audio_container_setting_is_a_non_default_setting() {
        assert!(!target_has_applied_setting(
            OutputFormat::Mp4,
            &ConversionOptions::default()
        ));
        let copied = ConversionOptions {
            audio_container_codec: AudioContainerCodec::Copy,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Mp4, &copied));
        assert!(!target_has_applied_setting(OutputFormat::Webm, &copied));
        assert!(!target_has_applied_setting(OutputFormat::Mp3, &copied));
    }

    #[test]
    fn ogg_audio_settings_are_non_default_and_mov_avi_ignore_the_container_setting() {
        assert!(!target_has_applied_setting(
            OutputFormat::Ogg,
            &ConversionOptions::default()
        ));
        let resampled = ConversionOptions {
            audio_sample_rate: Some(16_000),
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Ogg, &resampled));
        assert!(!target_has_applied_setting(OutputFormat::Mov, &resampled));
        let copied = ConversionOptions {
            audio_container_codec: AudioContainerCodec::Copy,
            ..Default::default()
        };
        for target in [OutputFormat::Mov, OutputFormat::Avi] {
            assert!(!target_has_applied_setting(target, &copied), "{target:?}");
        }
        assert_eq!(format_categories(OutputFormat::Ogg), CAT_AUDIO);
        assert_eq!(format_categories(OutputFormat::Mov), CAT_VIDEO);
        assert_eq!(format_categories(OutputFormat::Avi), CAT_VIDEO);
        assert_eq!(format_extension(OutputFormat::Ogg), "OGG");
        assert_eq!(format_extension(OutputFormat::Mov), "MOV");
        assert_eq!(format_extension(OutputFormat::Avi), "AVI");
        assert_eq!(format_description(OutputFormat::Ogg), "Ogg Audio");
        assert_eq!(format_description(OutputFormat::Mov), "QuickTime / MOV");
        assert_eq!(
            format_description(OutputFormat::Avi),
            "AVI (Audio Video Interleaved)"
        );
    }

    #[test]
    fn mp3_bitrate_is_a_non_default_setting() {
        assert!(!target_has_applied_setting(
            OutputFormat::Mp3,
            &ConversionOptions::default()
        ));
        let high_bitrate = ConversionOptions {
            mp3_bitrate: Mp3Bitrate::Kbps320,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Mp3, &high_bitrate));
        assert!(!target_has_applied_setting(
            OutputFormat::Wav,
            &high_bitrate
        ));
        assert_eq!(Mp3Bitrate::ALL.len(), 4);
        assert_eq!(Mp3Bitrate::Kbps320.kbps(), 320);
    }

    #[test]
    fn image_background_setting_is_scoped_to_alpha_less_targets() {
        for target in [
            OutputFormat::Jpeg,
            OutputFormat::Bmp,
            OutputFormat::Hdr,
            OutputFormat::Ppm,
            OutputFormat::Pbm,
            OutputFormat::Pgm,
            OutputFormat::Pdf,
        ] {
            assert!(target.uses_image_background(), "{target:?}");
        }
        for target in [
            OutputFormat::Png,
            OutputFormat::Webp,
            OutputFormat::Gif,
            OutputFormat::Tiff,
            OutputFormat::Ico,
            OutputFormat::Pam,
            OutputFormat::Tga,
            OutputFormat::Qoi,
            OutputFormat::Farbfeld,
        ] {
            assert!(!target.uses_image_background(), "{target:?}");
        }

        let custom_background = ConversionOptions {
            image_background: [1, 2, 3],
            ..Default::default()
        };
        assert!(target_has_applied_setting(
            OutputFormat::Jpeg,
            &custom_background
        ));
        assert!(target_has_applied_setting(
            OutputFormat::Bmp,
            &custom_background
        ));
        assert!(target_has_applied_setting(
            OutputFormat::Pdf,
            &custom_background
        ));
        assert!(!target_has_applied_setting(
            OutputFormat::Png,
            &custom_background
        ));
        assert!(!target_has_applied_setting(
            OutputFormat::Webp,
            &custom_background
        ));
        assert!(target_has_applied_setting(
            OutputFormat::Png,
            &ConversionOptions {
                image_apply_exif_orientation: false,
                ..Default::default()
            }
        ));
    }

    #[test]
    fn svg_trace_settings_panel_offers_preset_and_colors() {
        fn texts(output: &egui::FullOutput) -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }

        let context = egui::Context::default();
        let mut app = ConvertApp {
            target: Some(OutputFormat::Svg),
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            ..Default::default()
        };
        let rendered = texts(&context.run(Default::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                app.conversion_settings_body(ui);
            });
        }));
        assert!(
            rendered
                .iter()
                .any(|text| text.eq_ignore_ascii_case("tracing")),
            "the SVG panel has no tracing section: {rendered:?}"
        );
        assert!(
            rendered.iter().any(|text| text == "Preset"),
            "the SVG panel has no preset control: {rendered:?}"
        );
        assert!(
            rendered.iter().any(|text| text == "Colors"),
            "the SVG panel has no colour control: {rendered:?}"
        );

        let trace = ConversionOptions {
            trace_preset: TracePreset::Detailed,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Svg, &trace));
        assert!(target_has_applied_setting(OutputFormat::Svgz, &trace));
        assert!(!target_has_applied_setting(OutputFormat::Png, &trace));
    }

    #[test]
    fn webp_settings_panel_offers_lossless_and_quality() {
        fn texts(output: &egui::FullOutput) -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }

        let context = egui::Context::default();
        let mut app = ConvertApp {
            target: Some(OutputFormat::Webp),
            ..Default::default()
        };
        let render = |app: &mut ConvertApp| {
            context.run(Default::default(), |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    app.conversion_settings_body(ui);
                });
            })
        };
        let rendered = texts(&render(&mut app));
        assert!(
            rendered.iter().any(|text| text == "Lossless"),
            "the WebP panel has no lossless toggle: {rendered:?}"
        );
        assert!(
            rendered.iter().any(|text| text == "Quality"),
            "the WebP panel has no quality control: {rendered:?}"
        );
        assert!(
            rendered.iter().any(|text| text == "Auto"),
            "the WebP quality control has no default: {rendered:?}"
        );

        app.conversion_options.webp_lossless = true;
        let rendered = texts(&render(&mut app));
        assert!(
            rendered
                .iter()
                .any(|text| text.contains("ignores the quality")),
            "the lossless toggle does not explain that quality is ignored: {rendered:?}"
        );
        assert!(
            !rendered.iter().any(|text| text == "Auto"),
            "the quality control is still shown in lossless mode: {rendered:?}"
        );
    }

    #[test]
    fn webp_quality_and_lossless_are_non_default_settings() {
        assert!(!target_has_applied_setting(
            OutputFormat::Webp,
            &ConversionOptions::default()
        ));
        let quality = ConversionOptions {
            webp_quality: Some(80),
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Webp, &quality));
        assert!(!target_has_applied_setting(OutputFormat::Png, &quality));
        let lossless = ConversionOptions {
            webp_lossless: true,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Webp, &lossless));
        assert!(!target_has_applied_setting(OutputFormat::Png, &lossless));
    }

    #[test]
    fn epub_settings_panel_offers_table_of_contents() {
        fn texts(output: &egui::FullOutput) -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }

        let context = egui::Context::default();
        let mut app = ConvertApp {
            target: Some(OutputFormat::Epub),
            ..Default::default()
        };
        let rendered = texts(&context.run(Default::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                app.conversion_settings_body(ui);
            });
        }));
        assert!(
            rendered.iter().any(|text| text == "Table of contents"),
            "the EPUB panel has no table-of-contents toggle: {rendered:?}"
        );
    }

    #[test]
    fn epub_toc_is_a_non_default_setting() {
        assert!(!target_has_applied_setting(
            OutputFormat::Epub,
            &ConversionOptions::default()
        ));
        let toc = ConversionOptions {
            epub_toc: true,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Epub, &toc));
        assert!(!target_has_applied_setting(OutputFormat::Pdf, &toc));
    }

    #[test]
    fn audio_bit_depth_settings_reach_encoders_and_flac_resets_float() {
        assert!(audio_bit_depth_choices(OutputFormat::Wav).contains(&AudioBitDepth::Float32));
        assert!(audio_bit_depth_choices(OutputFormat::Wav).contains(&AudioBitDepth::Bit24));
        assert!(!audio_bit_depth_choices(OutputFormat::Flac).contains(&AudioBitDepth::Float32));

        fn wav_format_and_bits(bytes: &[u8]) -> (u16, u16) {
            assert_eq!(&bytes[0..4], b"RIFF");
            assert_eq!(&bytes[12..16], b"fmt ");
            (
                u16::from_le_bytes(bytes[20..22].try_into().unwrap()),
                u16::from_le_bytes(bytes[34..36].try_into().unwrap()),
            )
        }

        fn flac_bits_per_sample(bytes: &[u8]) -> u16 {
            assert_eq!(&bytes[0..4], b"fLaC");
            let streaminfo = &bytes[8..8 + 34];
            let packed = u64::from_be_bytes(streaminfo[10..18].try_into().unwrap());
            (((packed >> 36) & 0x1F) + 1) as u16
        }

        let directory = std::env::temp_dir().join(format!(
            "convert2it-depth-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let input = directory.join("tone.wav");
        fs::write(&input, tiny_wav()).unwrap();

        let encode = |requested: AudioBitDepth, target: OutputFormat| {
            let mut options = ConversionOptions {
                audio_bit_depth: requested,
                ..Default::default()
            };
            normalize_audio_bit_depth(&mut options.audio_bit_depth, target);
            let mut output = std::io::Cursor::new(Vec::new());
            convert_audio_file_to_writer(&input, "tone.wav", target, options, &mut output).unwrap();
            (options.audio_bit_depth, output.into_inner())
        };

        let (depth, wav24) = encode(AudioBitDepth::Bit24, OutputFormat::Wav);
        assert_eq!(depth, AudioBitDepth::Bit24);
        assert_eq!(wav_format_and_bits(&wav24), (1, 24));

        let (depth, wav_float) = encode(AudioBitDepth::Float32, OutputFormat::Wav);
        assert_eq!(depth, AudioBitDepth::Float32);
        assert_eq!(wav_format_and_bits(&wav_float), (3, 32));

        let (depth, flac24) = encode(AudioBitDepth::Bit24, OutputFormat::Flac);
        assert_eq!(depth, AudioBitDepth::Bit24);
        assert_eq!(flac_bits_per_sample(&flac24), 24);

        // Selecting float for WAV and then switching to FLAC must reset to a
        // supported depth instead of encoding a hidden invalid value.
        let (depth, flac_reset) = encode(AudioBitDepth::Float32, OutputFormat::Flac);
        assert_eq!(depth, AudioBitDepth::Bit16);
        assert_eq!(flac_bits_per_sample(&flac_reset), 16);

        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn audio_files_offer_audio_and_archive_outputs() {
        let audio = [
            OutputFormat::Wav,
            OutputFormat::Flac,
            OutputFormat::Aiff,
            OutputFormat::Au,
            OutputFormat::Opus,
            OutputFormat::Mp3,
            OutputFormat::Ogg,
            OutputFormat::M4a,
            OutputFormat::Aac,
            OutputFormat::Ac3,
        ];
        // MP3 and M4A also fill an MP4 container, which copies the stream
        // rather than decoding it.
        for input in [InputFormat::Mp3, InputFormat::M4a] {
            let mut expected = audio.to_vec();
            expected.push(OutputFormat::Mp4);
            expected.push(OutputFormat::Mkv);
            expected.extend([
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Html,
            ]);
            expected.extend(ffmpeg_audio_targets());
            expected.push(OutputFormat::Brarchive);
            expected.push(OutputFormat::Wim);
            expected.push(OutputFormat::Flo);
            expected.push(OutputFormat::Lzh);
            assert_eq!(available_targets(Some(input)), expected, "{input:?}");
        }
        for input in [
            InputFormat::Flac,
            InputFormat::Ogg,
            InputFormat::Opus,
            InputFormat::Aiff,
        ] {
            let mut expected = audio.to_vec();
            expected.extend([
                OutputFormat::Zip,
                OutputFormat::Tar,
                OutputFormat::TarGz,
                OutputFormat::Gzip,
                OutputFormat::SevenZip,
                OutputFormat::Bz2,
                OutputFormat::Xz,
                OutputFormat::Html,
            ]);
            expected.extend(ffmpeg_audio_targets());
            expected.push(OutputFormat::Brarchive);
            expected.push(OutputFormat::Wim);
            expected.push(OutputFormat::Flo);
            expected.push(OutputFormat::Lzh);
            assert_eq!(available_targets(Some(input)), expected, "{input:?}");
        }
    }

    #[test]
    fn video_files_offer_thumbnails_animation_containers_and_audio_outputs() {
        let mut expected = vec![
            OutputFormat::Png,
            OutputFormat::Jpeg,
            OutputFormat::Webp,
            OutputFormat::Gif,
            OutputFormat::Pdf,
            OutputFormat::Pclm,
            OutputFormat::Pwg,
            OutputFormat::Wav,
            OutputFormat::Flac,
            OutputFormat::Aiff,
            OutputFormat::Au,
            OutputFormat::Opus,
            OutputFormat::Mp3,
            OutputFormat::Ogg,
            OutputFormat::M4a,
            OutputFormat::Aac,
            OutputFormat::Ac3,
            OutputFormat::Mp4,
            OutputFormat::Webm,
            OutputFormat::Mov,
            OutputFormat::Avi,
            OutputFormat::Mkv,
            OutputFormat::Zip,
            OutputFormat::Tar,
            OutputFormat::TarGz,
            OutputFormat::Gzip,
            OutputFormat::SevenZip,
            OutputFormat::Bz2,
            OutputFormat::Xz,
            OutputFormat::Html,
            OutputFormat::Apng,
            OutputFormat::Avif,
            OutputFormat::Pptx,
            OutputFormat::Wmv,
            OutputFormat::Flv,
            OutputFormat::Mpg,
            OutputFormat::Ts,
            OutputFormat::Ogv,
            OutputFormat::ThreeGp,
            OutputFormat::ThreeG2,
            OutputFormat::Hevc,
            OutputFormat::H264,
            OutputFormat::M4v,
            OutputFormat::Vob,
            OutputFormat::Mxf,
            OutputFormat::Asf,
            OutputFormat::Wtv,
            OutputFormat::F4v,
            OutputFormat::Dv,
            OutputFormat::Mjpg,
            OutputFormat::Mpeg2Video,
            OutputFormat::Vc1,
            OutputFormat::Vvc,
            OutputFormat::Avs2,
            OutputFormat::Avs3,
            OutputFormat::CavsVideo,
            OutputFormat::Dirac,
            OutputFormat::Dnxhd,
            OutputFormat::Evc,
            OutputFormat::H261,
            OutputFormat::H263,
            OutputFormat::Nut,
            OutputFormat::Rm,
            OutputFormat::Roq,
            OutputFormat::Swf,
            OutputFormat::Yuv4MpegPipe,
            OutputFormat::Gxf,
            OutputFormat::MxfD10,
            OutputFormat::Amv,
        ];
        expected.extend(ffmpeg_targets());
        expected.push(OutputFormat::Brarchive);
        expected.push(OutputFormat::Wim);
        expected.push(OutputFormat::Flo);
        expected.push(OutputFormat::Lzh);
        assert_eq!(available_targets(Some(InputFormat::Video)), expected);
    }

    #[test]
    fn video_directory_conversion_reports_progress_and_writes_remux() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-gui-video-test-{}", std::process::id()));
        let output_directory = directory.join("out");
        std::fs::create_dir_all(&output_directory).unwrap();
        let input = directory.join("sample-vp9-opus.mp4");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join("sample-vp9-opus.mp4"),
            &input,
        )
        .unwrap();
        let prepared = directory.join("prepared.webm");
        std::fs::write(&prepared, b"\x1aE\xdf\xa3gui-webm").unwrap();
        let mut env = EnvGuard(Vec::new());
        env.set("CONVERT2IT_FFMPEG", ffmpeg_stub())
            .set("STUB_OUTPUT", &prepared);

        let mut messages = Vec::new();
        let summary = convert_to_directory(
            &[input],
            OutputFormat::Webm,
            ConversionOptions::default(),
            &output_directory,
            &AtomicBool::new(false),
            |completed, _total, message| messages.push((completed, message)),
        )
        .unwrap();
        let written = output_directory.join("sample-vp9-opus.webm");
        assert_eq!(std::fs::read(&written).unwrap(), b"\x1aE\xdf\xa3gui-webm");
        assert_eq!(summary, format!("Created 1 file(s): {}", written.display()));
        assert!(messages
            .iter()
            .any(|(_, message)| message.starts_with("Reading")));
        assert!(messages
            .iter()
            .any(|(_, message)| message.contains("Converting")));
        assert!(messages
            .iter()
            .any(|(_, message)| message.starts_with("Saving")));
        assert!(messages
            .iter()
            .any(|(_, message)| message.starts_with("Saved")));
        assert_eq!(messages.last().unwrap().0, 3);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// A PDF with one page per size, each carrying a filled rectangle. Built
    /// here so the progress test does not depend on a committed multi-page
    /// fixture.
    fn multi_page_pdf(pages: &[(f32, f32)]) -> Vec<u8> {
        use pdf_writer::{Content, Pdf, Rect, Ref};
        let mut pdf = Pdf::new();
        let catalog_id = Ref::new(1);
        let pages_id = Ref::new(2);
        pdf.catalog(catalog_id).pages(pages_id);
        let kids: Vec<Ref> = (0..pages.len())
            .map(|index| Ref::new(3 + index as i32 * 2))
            .collect();
        pdf.pages(pages_id).kids(kids).count(pages.len() as i32);
        for (index, (width, height)) in pages.iter().copied().enumerate() {
            let page_id = Ref::new(3 + index as i32 * 2);
            let content_id = Ref::new(4 + index as i32 * 2);
            let mut content = Content::new();
            content.set_fill_color([0.0, 0.0, 0.0]);
            content.rect(20.0, 20.0, 40.0, 40.0);
            content.fill_nonzero();
            let content = content.finish();
            {
                let mut page = pdf.page(page_id);
                page.parent(pages_id)
                    .media_box(Rect::new(0.0, 0.0, width, height))
                    .contents(content_id);
            }
            pdf.stream(content_id, &content);
        }
        pdf.finish()
    }

    #[test]
    fn multi_page_pdf_reports_a_total_that_matches_the_work() {
        let directory =
            std::env::temp_dir().join(format!("convert2it-gui-pdf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let output_directory = directory.join("out");
        std::fs::create_dir_all(&output_directory).unwrap();
        let input = directory.join("report.pdf");
        std::fs::write(
            &input,
            multi_page_pdf(&[(200.0, 100.0), (100.0, 50.0), (80.0, 80.0)]),
        )
        .unwrap();

        let mut messages = Vec::new();
        let summary = convert_to_directory(
            &[input],
            OutputFormat::Png,
            ConversionOptions::default(),
            &output_directory,
            &AtomicBool::new(false),
            |completed, total, message| messages.push((completed, total, message)),
        )
        .unwrap();

        // Three pages means three output files: a read step and a convert step
        // on top of one save per page, so five steps and never three.
        let totals: std::collections::BTreeSet<usize> =
            messages.iter().map(|(_, total, _)| *total).collect();
        assert_eq!(totals, std::iter::once(5).collect());
        assert_eq!(messages.last().unwrap().0, 5);
        assert!(summary.contains("Created 3 file(s)"));
        for page in 0..3 {
            assert!(output_directory
                .join(format!("report_{page}.png"))
                .is_file());
        }
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_gui_video_when_available() {
        let _lock = VIDEO_ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("GUI test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-gui-real-video-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let input = directory.join("synthetic.mp4");
        generate_real_video(&ffmpeg, &input);
        let output_directory = directory.join("out");
        std::fs::create_dir_all(&output_directory).unwrap();
        let mut env = EnvGuard(Vec::new());
        env.set("CONVERT2IT_FFMPEG", &ffmpeg);

        let mut messages = Vec::new();
        let summary = convert_to_directory(
            std::slice::from_ref(&input),
            OutputFormat::Webm,
            ConversionOptions::default(),
            &output_directory,
            &AtomicBool::new(false),
            |completed, _total, message| messages.push((completed, message)),
        )
        .unwrap();
        let webm = std::fs::read(output_directory.join("synthetic.webm")).unwrap();
        assert!(!webm.is_empty());
        assert!(webm.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
        assert!(summary.contains("synthetic.webm"));
        assert!(messages
            .iter()
            .any(|(_, message)| message.contains("Converting")));

        let back_directory = directory.join("back");
        std::fs::create_dir_all(&back_directory).unwrap();
        let back_summary = convert_to_directory(
            &[output_directory.join("synthetic.webm")],
            OutputFormat::Mp4,
            ConversionOptions::default(),
            &back_directory,
            &AtomicBool::new(false),
            |_, _, _| {},
        )
        .unwrap();
        assert!(back_summary.contains("synthetic.mp4"));
        let back = std::fs::read(back_directory.join("synthetic.mp4")).unwrap();
        assert_eq!(back.get(4..8), Some(b"ftyp".as_slice()));

        for (target, format, extension) in [
            (OutputFormat::Png, image::ImageFormat::Png, "png"),
            (OutputFormat::Jpeg, image::ImageFormat::Jpeg, "jpg"),
            (OutputFormat::Webp, image::ImageFormat::WebP, "webp"),
        ] {
            let summary = convert_to_directory(
                std::slice::from_ref(&input),
                target,
                ConversionOptions {
                    video_frame_time_ms: 500,
                    video_thumbnail_width: 160,
                    ..Default::default()
                },
                &output_directory,
                &AtomicBool::new(false),
                |_, _, _| {},
            )
            .unwrap();
            assert!(summary.contains(&format!("synthetic.{extension}")));
            let bytes =
                std::fs::read(output_directory.join(format!("synthetic.{extension}"))).unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), format);
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (160, 120));
        }

        let empty_output = directory.join("empty-out");
        std::fs::create_dir_all(&empty_output).unwrap();
        let error = convert_to_directory(
            std::slice::from_ref(&input),
            OutputFormat::Png,
            ConversionOptions {
                video_frame_time_ms: 10_000,
                video_thumbnail_width: 160,
                ..Default::default()
            },
            &empty_output,
            &AtomicBool::new(false),
            |_, _, _| {},
        )
        .unwrap_err();
        match error {
            ConversionFailure::Message(message) => {
                assert!(message.contains("ffmpeg produced no output"), "{message}");
            }
            other => panic!("expected the empty-output error, got {other:?}"),
        }
        assert!(std::fs::read_dir(&empty_output).unwrap().next().is_none());

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn yaml_and_toml_files_offer_data_outputs() {
        let expected = [
            OutputFormat::Png,
            OutputFormat::Jpeg,
            OutputFormat::Webp,
            OutputFormat::Gif,
            OutputFormat::Pdf,
            OutputFormat::Pclm,
            OutputFormat::Pwg,
            OutputFormat::Text,
            OutputFormat::Csv,
            OutputFormat::Json,
            OutputFormat::Xml,
            OutputFormat::Yaml,
            OutputFormat::Toml,
            OutputFormat::Mp4,
            OutputFormat::Webm,
            OutputFormat::Mov,
            OutputFormat::Avi,
            OutputFormat::Mkv,
            OutputFormat::Zip,
            OutputFormat::Tar,
            OutputFormat::TarGz,
            OutputFormat::Gzip,
            OutputFormat::SevenZip,
            OutputFormat::Bz2,
            OutputFormat::Xz,
            OutputFormat::Svg,
            OutputFormat::Svgz,
            OutputFormat::Html,
            OutputFormat::Markdown,
            OutputFormat::Apng,
            OutputFormat::Jxl,
            OutputFormat::Avif,
            OutputFormat::Gif87,
            OutputFormat::Jng,
            OutputFormat::Dds,
            OutputFormat::Psd,
            OutputFormat::Icns,
            OutputFormat::Cur,
            OutputFormat::Docx,
            OutputFormat::Xlsx,
            OutputFormat::Latex,
            OutputFormat::Man,
            OutputFormat::AsciiDoc,
            OutputFormat::Ansi,
            OutputFormat::Bibtex,
            OutputFormat::Djot,
            OutputFormat::DokuWiki,
            OutputFormat::Fb2,
            OutputFormat::Fodt,
            OutputFormat::Haddock,
            OutputFormat::Icml,
            OutputFormat::Ipynb,
            OutputFormat::Jira,
            OutputFormat::Markua,
            OutputFormat::Mathml,
            OutputFormat::Ms,
            OutputFormat::Muse,
            OutputFormat::Odt,
            OutputFormat::Opml,
            OutputFormat::Org,
            OutputFormat::Rst,
            OutputFormat::T2t,
            OutputFormat::Texi,
            OutputFormat::Textile,
            OutputFormat::Typst,
            OutputFormat::Wiki,
            OutputFormat::Xwiki,
            OutputFormat::Zimwiki,
            OutputFormat::Json5,
            OutputFormat::Jsonc,
            OutputFormat::Ini,
            OutputFormat::Jsonl,
            OutputFormat::Bson,
            OutputFormat::Toon,
            OutputFormat::Pbf,
            OutputFormat::Lang,
            OutputFormat::Brarchive,
            OutputFormat::Wim,
            OutputFormat::Lzh,
        ];
        for input in [InputFormat::Yaml, InputFormat::Toml] {
            assert_eq!(available_targets(Some(input)), expected);
        }
    }

    #[test]
    fn manual_input_override_takes_precedence_over_detection() {
        let mut app = ConvertApp {
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            ..Default::default()
        };
        assert_eq!(app.effective_input_format(), Some(InputFormat::Png));

        app.input_format_override = Some(InputFormat::Mp3);
        assert_eq!(app.effective_input_format(), Some(InputFormat::Mp3));
        let mut expected = vec![
            OutputFormat::Wav,
            OutputFormat::Flac,
            OutputFormat::Aiff,
            OutputFormat::Au,
            OutputFormat::Opus,
            OutputFormat::Mp3,
            OutputFormat::Ogg,
            OutputFormat::M4a,
            OutputFormat::Aac,
            OutputFormat::Ac3,
            OutputFormat::Mp4,
            OutputFormat::Mkv,
            OutputFormat::Zip,
            OutputFormat::Tar,
            OutputFormat::TarGz,
            OutputFormat::Gzip,
            OutputFormat::SevenZip,
            OutputFormat::Bz2,
            OutputFormat::Xz,
            OutputFormat::Html,
        ];
        expected.extend(ffmpeg_audio_targets());
        expected.push(OutputFormat::Brarchive);
        expected.push(OutputFormat::Wim);
        expected.push(OutputFormat::Flo);
        expected.push(OutputFormat::Lzh);
        assert_eq!(available_targets(app.effective_input_format()), expected);
    }

    #[test]
    fn input_picker_starts_with_detected_formats_and_can_show_all() {
        let mut app = ConvertApp {
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            ..Default::default()
        };
        let detected = app.input_format_choices();
        assert!(!detected.is_empty());
        assert!(detected
            .iter()
            .all(|entry| entry.format == InputFormat::Png));
        assert!(detected
            .iter()
            .any(|entry| entry.extension == "PNG"
                && entry.description == "Portable Network Graphics"));

        app.input_format_show_all = true;
        let choices = app.input_format_choices();
        assert_eq!(choices.first().map(|entry| entry.extension), Some("PNG"));
        assert_eq!(
            choices.first().map(|entry| entry.format),
            Some(InputFormat::Png)
        );
        assert!(choices.len() > 1);
        assert!(choices.iter().any(|entry| entry.format == InputFormat::Mp3));
        assert!(choices
            .iter()
            .any(|entry| entry.format == InputFormat::Aiff));
        assert!(choices
            .iter()
            .any(|entry| entry.format == InputFormat::Video && entry.extension == "MP4"));
        assert!(choices
            .iter()
            .all(|entry| !matches!(entry.format, InputFormat::Any | InputFormat::Mixed)));
    }

    #[test]
    fn choosing_the_effective_format_clears_the_override() {
        let mut app = ConvertApp {
            inputs: vec![PathBuf::from("photo.png")],
            input_formats: vec![InputFormat::Png],
            ..Default::default()
        };

        app.show_input_format_picker = true;
        app.choose_input_format(InputFormat::Png);
        assert_eq!(app.input_format_override, None);
        assert!(!app.show_input_format_picker);

        app.choose_input_format(InputFormat::Mp3);
        assert_eq!(app.input_format_override, Some(InputFormat::Mp3));
        assert!(!app.show_input_format_picker);
    }

    #[test]
    fn input_format_labels_describe_unknown_and_mixed_selections() {
        let mut app = ConvertApp {
            inputs: vec![PathBuf::from("mystery.bin")],
            input_formats: vec![InputFormat::Any],
            ..Default::default()
        };
        assert_eq!(app.detected_input_label(), "Unknown format");

        app.input_formats = vec![InputFormat::Png, InputFormat::Text];
        assert_eq!(app.detected_input_label(), "Mixed formats");

        app.input_formats = vec![InputFormat::Png];
        assert_eq!(app.detected_input_label(), "Portable Network Graphics");
    }

    #[test]
    fn completed_conversions_open_a_notice_instead_of_inline_status() {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(ConversionEvent::Finished(Ok(
                "Created 1 file(s): output.png".to_owned(),
            )))
            .unwrap();
        let mut app = ConvertApp {
            conversion_job: Some(test_conversion_job(receiver)),
            status: Some(("Converting your files...".to_owned(), false)),
            ..Default::default()
        };

        app.poll_conversion();

        assert_eq!(app.status, None);
        assert_eq!(
            app.conversion_notice,
            Some((
                "Conversion complete!".to_owned(),
                "Created 1 file(s): output.png".to_owned(),
                false
            ))
        );
        assert!(app.conversion_job.is_none());
    }

    #[test]
    fn progress_events_update_the_active_job() {
        let (sender, receiver) = mpsc::channel();
        sender
            .send(ConversionEvent::Progress {
                completed: 2,
                total: 5,
                message: "Saving output.png...".to_owned(),
            })
            .unwrap();
        let mut app = ConvertApp {
            conversion_job: Some(test_conversion_job(receiver)),
            ..Default::default()
        };

        app.poll_conversion();

        let job = app.conversion_job.as_ref().unwrap();
        assert_eq!(job.completed, 2);
        assert_eq!(job.total, 5);
        assert_eq!(job.message, "Saving output.png...");
    }

    #[test]
    fn cancellation_clears_the_job_and_shows_a_notice() {
        let (sender, receiver) = mpsc::channel();
        sender.send(ConversionEvent::Cancelled).unwrap();
        let mut app = ConvertApp {
            conversion_job: Some(test_conversion_job(receiver)),
            ..Default::default()
        };

        app.poll_conversion();

        assert!(app.conversion_job.is_none());
        assert_eq!(
            app.conversion_notice,
            Some((
                "Conversion cancelled".to_owned(),
                "No files were written.".to_owned(),
                false
            ))
        );
    }

    #[test]
    fn requesting_cancel_sets_the_worker_flag() {
        let (_sender, receiver) = mpsc::channel();
        let mut app = ConvertApp {
            conversion_job: Some(test_conversion_job(receiver)),
            ..Default::default()
        };

        app.cancel_conversion();

        let job = app.conversion_job.as_ref().unwrap();
        assert!(job.cancel.load(Ordering::Relaxed));
        assert_eq!(job.message, "Cancelling after the current step...");
    }

    #[test]
    fn pdf_image_layout_options_trigger_reset_state() {
        assert!(!target_has_applied_setting(
            OutputFormat::Pdf,
            &ConversionOptions::default()
        ));

        let landscape = ConversionOptions {
            pdf_orientation: PdfOrientation::Landscape,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Pdf, &landscape));

        let cover = ConversionOptions {
            pdf_image_fit: PdfImageFit::Cover,
            ..Default::default()
        };
        assert!(target_has_applied_setting(OutputFormat::Pdf, &cover));
    }

    fn tiny_wav() -> Vec<u8> {
        let frames = 800_u32;
        let data_size = frames * 4;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&2_u16.to_le_bytes());
        wav.extend_from_slice(&8_000_u32.to_le_bytes());
        wav.extend_from_slice(&32_000_u32.to_le_bytes());
        wav.extend_from_slice(&4_u16.to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        wav.resize(wav.len() + data_size as usize, 0);
        wav
    }

    #[test]
    fn wav_conversion_streams_to_the_output_file() {
        let directory = std::env::temp_dir().join(format!(
            "convert2it-wav-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let input = directory.join("tone.wav");
        fs::write(&input, tiny_wav()).unwrap();
        let output_directory = directory.join("out");
        let mut last_step = 0;
        let summary = convert_to_directory(
            std::slice::from_ref(&input),
            OutputFormat::Wav,
            ConversionOptions::default(),
            &output_directory,
            &AtomicBool::new(false),
            |completed, _total, _message| last_step = completed,
        )
        .unwrap();

        assert!(summary.contains("tone.wav"));
        let output = fs::read(output_directory.join("tone.wav")).unwrap();
        assert_eq!(&output[..4], b"RIFF");
        assert!(output.len() > 44);
        assert_eq!(last_step, 2);
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn cancellation_before_start_writes_nothing() {
        let cancel = AtomicBool::new(true);
        let result = convert_to_directory(
            &[PathBuf::from("input.txt")],
            OutputFormat::Text,
            ConversionOptions::default(),
            Path::new("unused"),
            &cancel,
            |_, _, _| {},
        );

        assert!(matches!(result, Err(ConversionFailure::Cancelled)));
    }
}

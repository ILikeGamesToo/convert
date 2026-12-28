// SPDX-License-Identifier: GPL-2.0-or-later

/// Image extensions accepted by the conversion engine.
pub const IMAGE_INPUT_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "ico", "pnm", "pbm", "pgm", "ppm",
    "pam", "tga", "qoi", "hdr", "ff", "dds", "svg", "svgz", "avif", "heic", "heif", "apng", "jxl",
    "gif87", "jng", "psd", "rpgmvp",
];

/// Text and data extensions accepted by the conversion engine. HAR is a JSON
/// document, so it takes the same data targets as the other JSON-based inputs.
pub const DATA_INPUT_EXTENSIONS: &[&str] = &[
    "txt", "csv", "tsv", "json", "json5", "jsonc", "jsonl", "ini", "xml", "yaml", "yml", "toml",
    "bson", "toon", "pbf", "lang", "har",
];

/// Stylesheet extensions. CSS passes through; LESS and SCSS compile to CSS.
pub const STYLE_INPUT_EXTENSIONS: &[&str] = &["css", "less", "scss"];

/// SQLite database files. `db` is the generic extension and `itdb` is an
/// iTunes library database; both are SQLite files. They become one CSV per
/// table, and a CSV or TSV becomes a `db` database.
pub const DATABASE_INPUT_EXTENSIONS: &[&str] = &["db", "itdb"];

/// PDF documents. Their text is extracted for the text targets, and their pages
/// are rasterised in-process for the image targets.
pub const PDF_INPUT_EXTENSIONS: &[&str] = &["pdf"];

/// Video container extensions. The first five are parsed in process for their
/// codecs, so a target that already takes them is stream-copied; the rest are
/// read by ffmpeg alone and are therefore always re-encoded. The raw video
/// bitstream extensions (`av1` Annex B, `ivf`, `obu`, `h264`, `hevc`, `mjpg`,
/// `mpeg2video`, `vc1`, `vvc`, `avs2`, `avs3`, `cavsvideo`, `dirac`, `dnxhd`,
/// `evc`, `h261`, `h263`, `yuv4mpegpipe`) are also ffmpeg-only and always
/// re-encoded. They are listed for the video targets only: the audio targets
/// decode through Symphonia, which has no AVI, ASF, MPEG program-stream or raw
/// video demuxer.
pub const VIDEO_INPUT_EXTENSIONS: &[&str] = &[
    "mp4",
    "m4v",
    "mov",
    "mkv",
    "webm",
    "avi",
    "wmv",
    "mpeg",
    "mpg",
    "av1",
    "ivf",
    "obu",
    "ts",
    "mts",
    "m2ts",
    "flv",
    "f4v",
    "3gp",
    "3g2",
    "hevc",
    "vob",
    "ogv",
    "mxf",
    "asf",
    "wtv",
    "bik",
    "mvi",
    "m2v",
    "mod",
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

/// Audio extensions accepted by the conversion engine, including video
/// containers whose audio track can be extracted.
pub const AUDIO_INPUT_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "flac", "ogg", "oga", "opus", "m4a", "aac", "mp4", "m4v", "mov", "mkv", "webm",
    "alac", "aiff", "aif", "ac3", "eac3", "ec3", "amr", "amrnb", "amrwb", "aax", "caf", "ape",
    "wv", "tta", "dts", "mp2", "mka", "ac4", "flv", "f4v", "ts", "mts", "m2ts", "3gp", "3g2",
    "hevc", "vob", "ogv", "mxf", "asf", "wtv", "bik", "mvi", "m2v", "mod", "gif",
];

/// Audio extensions that only ffmpeg can demux or decode. The pure-Rust audio
/// path handles the rest; these route to the ffmpeg audio encoder.
pub const FFMPEG_AUDIO_INPUT_EXTENSIONS: &[&str] = &[
    "amr", "amrnb", "amrwb", "aax", "caf", "ape", "wv", "tta", "dts", "mp2", "mka", "ac4", "flv",
    "f4v", "ts", "mts", "m2ts", "3gp", "3g2", "hevc", "vob", "ogv", "mxf", "asf", "wtv", "bik",
    "mvi", "m2v", "mod", "gif",
];

/// Font extensions accepted by the conversion engine. Collections are listed
/// because their first face is converted.
pub const FONT_INPUT_EXTENSIONS: &[&str] = &["ttf", "otf", "woff", "woff2", "ttc", "otc"];

/// EPUB containers. An EPUB is a ZIP, so the container is what tells it apart
/// from an archive: the extension only decides when the bytes cannot.
pub const EPUB_INPUT_EXTENSIONS: &[&str] = &["epub"];

/// Rich Text Format documents.
pub const RTF_INPUT_EXTENSIONS: &[&str] = &["rtf"];

/// LaTeX source documents.
pub const LATEX_INPUT_EXTENSIONS: &[&str] = &["tex", "latex", "ltx"];

/// HTML and XHTML documents.
pub const HTML_INPUT_EXTENSIONS: &[&str] = &["html", "htm", "xhtml"];

/// Markdown documents, which are read as CommonMark.
pub const MARKDOWN_INPUT_EXTENSIONS: &[&str] = &["md", "markdown"];

/// Archive extensions accepted for extraction and re-packing. The comic
/// extensions name the same four containers: CBR is a RAR, CBZ a ZIP, CBT a
/// TAR and CB7 a 7z.
pub const ARCHIVE_INPUT_EXTENSIONS: &[&str] = &[
    "zip", "tar", "gz", "tgz", "rar", "cbr", "7z", "cb7", "cbz", "cbt",
];

/// Office documents. DOCX, XLSX and PPTX are ZIP packages of XML parts, XLS is
/// the legacy OLE2 workbook, and ODT, ODS and ODP are OpenDocument packages.
/// Their content is extracted into the text and data targets; nothing is
/// rendered.
pub const OFFICE_INPUT_EXTENSIONS: &[&str] = &["docx", "xlsx", "xls", "pptx", "odt", "ods", "odp"];

/// Every extension accepted by the conversion engine, for the default
/// "Supported files" filter. Archive inputs are included so archives can be
/// re-packed into another archive container.
pub fn supported_input_extensions() -> Vec<&'static str> {
    let mut extensions: Vec<&'static str> = Vec::new();
    for extension in IMAGE_INPUT_EXTENSIONS
        .iter()
        .chain(DATA_INPUT_EXTENSIONS)
        .chain(STYLE_INPUT_EXTENSIONS)
        .chain(DATABASE_INPUT_EXTENSIONS)
        .chain(PDF_INPUT_EXTENSIONS)
        .chain(AUDIO_INPUT_EXTENSIONS)
        .chain(VIDEO_INPUT_EXTENSIONS)
        .chain(ARCHIVE_INPUT_EXTENSIONS)
        .chain(FONT_INPUT_EXTENSIONS)
        .chain(OFFICE_INPUT_EXTENSIONS)
        .chain(EPUB_INPUT_EXTENSIONS)
        .chain(RTF_INPUT_EXTENSIONS)
        .chain(LATEX_INPUT_EXTENSIONS)
        .chain(HTML_INPUT_EXTENSIONS)
        .chain(MARKDOWN_INPUT_EXTENSIONS)
    {
        // The video containers that carry audio appear in both lists, and the
        // file picker filter must not name an extension twice.
        if !extensions.contains(extension) {
            extensions.push(extension);
        }
    }
    extensions
}

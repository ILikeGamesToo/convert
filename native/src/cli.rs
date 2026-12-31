// SPDX-License-Identifier: GPL-2.0-or-later

//! Scriptable front end for the native conversion engine.
//!
//! This binary deliberately uses the same `convert_batch_with_options` entry
//! point as the GUI, so format support, limits and archive handling cannot
//! drift between the two front ends.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
};

use convert_to_it_native::{
    audio_container_path, convert_batch_with_video_config, native_format_registry,
    native_video_routes, AudioBitDepth, AudioChannels, AudioContainerCodec, ConversionOptions,
    Mp3Bitrate, OutputFormat, PdfImageFit, PdfOrientation, PdfPageSize, TracePreset,
    VideoToolConfig, MAX_TRACE_DIMENSION, MAX_TRACE_PIXELS,
};

const USAGE: &str = "\
convert2it - convert files without the GUI

Usage:
  convert2it --format <FORMAT> [OPTIONS] <INPUT>...

Required:
  -f, --format <FORMAT>       Output format, e.g. png, jpg, mp3, pdf, zip, svg

Options:
  -o, --output <DIR>          Output directory (default: current directory)
      --overwrite             Replace existing output files
      --jpeg-quality <1-100>
      --png-compression <1-9>
      --webp-quality <1-100>  Lossy WebP quality (default: 75)
      --webp-lossless         Encode WebP losslessly instead of lossy VP8
      --archive-compression <1-9>
      --audio-sample-rate <HZ>
      --audio-channels <mono|stereo>
      --audio-track <INDEX>   Zero-based audio track index
      --audio-bit-depth <16|24|float32>
      --mp3-bitrate <128|192|256|320>
      --image-background <RRGGBB>
      --no-exif-orientation
      --pdf-page-size <a3|a4|a5|letter|legal>
      --pdf-orientation <portrait|landscape>
      --pdf-image-fit <contain|cover>
      --pdf-font-size <PT>
      --pdf-margin <PT>
      --epub-toc              Add a table of contents page to EPUB output
      --video-frame-ms <MS>   Frame timestamp for video thumbnails
      --thumbnail-width <PX>  Thumbnail width (0 = source width)
      --audio-container <auto|copy|aac>
                              Audio into a video container: auto encodes audio
                              the container does not play everywhere (MP3 in
                              MP4), copy keeps the original stream, aac always
                              encodes (default: auto)
      --trace-preset <NAME>   Preset for raster-to-SVG tracing (default: default)
      --trace-colors <2-256>  Approximate colour count for raster-to-SVG tracing
      --ffmpeg <PATH>         ffmpeg executable (default: PATH/CONVERT2IT_FFMPEG/FFMPEG)
  -h, --help
      --list-formats          Print the native input/output registry and exit
      --list-video            Print the automatic video routes and exit

Video (`mp4`/`webm`/`mov`/`avi`/`gif`) and thumbnails (`png`/`jpg`/`webp` from
video) require ffmpeg on PATH, CONVERT2IT_FFMPEG/FFMPEG, or --ffmpeg. A pair
whose codecs the target already takes is stream-copied; any other pair is
re-encoded, and without ffmpeg there is no conversion. An audio-only source into
MP4 follows --audio-container; it is offered only where the choice changes the
output. `ogg` writes Ogg Opus in-process and needs no ffmpeg.
";

#[derive(Debug)]
struct Cli {
    inputs: Vec<PathBuf>,
    target: OutputFormat,
    output: PathBuf,
    options: ConversionOptions,
    video: VideoToolConfig,
    overwrite: bool,
}

pub(crate) fn main() -> ExitCode {
    #[cfg(windows)]
    crate::windows_console::attach_parent_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|argument| argument == "--list-formats") {
        print_format_registry();
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|argument| argument == "--list-video") {
        print_video_routes();
        return ExitCode::SUCCESS;
    }
    match parse_args(args.into_iter()) {
        Ok(Some(cli)) => match run(cli) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("convert2it: {error}");
                ExitCode::FAILURE
            }
        },
        Ok(None) => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("convert2it: {error}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn print_format_registry() {
    for handler in native_format_registry() {
        let extension = handler.canonical_extension.unwrap_or("*");
        let outputs = handler
            .outputs
            .iter()
            .map(|output| output_token(*output))
            .collect::<Vec<_>>()
            .join(",");
        println!("{}\t{}\t{}", handler.input.label(), extension, outputs);
    }
    println!();
    println!(
        "Metadata: images keep EXIF and ICC profiles into jpg, png, webp and tiff \
         (orientation is reset to 1 after the pixels are rotated, and targets that \
         cannot store the blocks drop them); audio keeps title, artist, album, track \
         and embedded cover art into mp3, flac, opus and ogg."
    );
    println!();
    println!(
        "Data: CSV, TSV, JSON, JSON5, JSONC, JSONL, XML, YAML, TOML, INI, BSON, TOON, PBF \
         and Minecraft .lang convert between each other; HAR is read as JSON data. CSS \
         passes through and LESS/SCSS compile to CSS. SQLite databases (db/itdb) become one \
         CSV per table, and CSV/TSV becomes a SQLite database. Plain text becomes Python, \
         JavaScript, C, C++, C#, Go, Rust, shell or Windows batch source. XML is read \
         into the website's parseXML shape (an array of elements with _tag, attributes and \
         _children) and written back with the fromJson rules; XML to CSV flattens repeated \
         elements into rows. CSV, TSV, JSON, XML, text, HTML/Markdown tables and \
         DOCX/ODT/PPTX tables can be written as an XLSX workbook. Tabular data also \
         becomes an HTML table or a PDF through the same layout engine. PDF text \
         extraction also feeds CSV, HTML, Markdown, JSON and XML. PSD input is decoded \
         from its composite image in pure Rust (raw, PackBits RLE or ZIP; RGB, grayscale, \
         indexed and CMYK), and PSD output writes a flat single-layer 8-bit RGB or RGBA \
         document with raw planar channels. DDS is written uncompressed BGRA8 and read back by the native \
         decoder (compressed DXT DDS still goes through the image crate); ICNS writes the \
         website's 16-1024 px PNG chunks, and CUR is an ICO with a zero hotspot. Raster \
         images also become ASCII art text through the website's image-to-txt shape table. \
         RPG Maker MV encrypted images (rpgmvp) are decrypted before the normal image path. \
         ai is written as a PDF-compatible Illustrator document: a PDF is copied unchanged and \
         an image or SVG is embedded in a PDF page; EPS/PS/AI input is not read. Images, audio \
         and video also become the website's htmlEmbed wrapper with a base64 data URL. eps is \
         written as EPSF-3.0 with a hex RGB colorimage raster, one file per PDF page."
    );
    println!();
    println!(
        "Video: png/jpg/webp are frame thumbnails; mp4/webm/mov/mkv copy the streams when the \
         codecs already fit and re-encode otherwise; avi is re-encoded to MPEG-4 Part 2 video and \
         MP3 audio; gif is an animated 12 fps GIF and apng an animated 12 fps APNG. A GIF's \
         frames become a video container instead of a single thumbnail, raster images \
         (png/jpg/webp/gif/bmp/tiff/tga/apng/svg) fill mp4/webm/mov/avi/mkv through ffmpeg, and \
         PDF/DOCX/PPTX/XLSX/HTML/Markdown/EPUB/TXT and tabular data pages become a video at one \
         second per page, and a video becomes a one-page PDF, one-slide PPTX or AVIF still of its \
         first frame. An audio-only source into MP4 follows --audio-container: auto (the \
         default) encodes MP3 audio to AAC because MP4 players do not all take MP3, copy keeps the \
         original stream, and AAC is already copied as it is; MP3 and M4A also fill MKV. m4a and \
         aac encode the first audio track to AAC at 192 kbps through ffmpeg, and ac3 encodes it \
         to AC-3 at 192 kbps. avi/wmv/mpeg, the \
         ffmpeg-only containers (ts/mts/m2ts, flv/f4v, 3gp/3g2, hevc, vob, ogv, mxf, asf, wtv, bik, \
         mvi, m2v, mod, h264, dv, mjpg, mj2, vc1, vvc, avs2, avs3, cavsvideo, dirac, dnxhd, evc, \
         h261, h263, nut, nsv, rm, roq, rpl, swf, yuv4mpegpipe, gxf, mpegvideo, mpegtsraw) and raw \
         AV1 (av1/ivf/obu) are always re-encoded; all require ffmpeg (PATH, CONVERT2IT_FFMPEG/FFMPEG, \
         or --ffmpeg). The additional video targets follow the website's ffmpeg defaults: wmv/asf \
         (MS-MPEG4 + WMA2), flv/swf (Sorenson Spark + MP3), mpg (MPEG-1 + MP2), ts/vob (MPEG-2 + \
         MP2), ogv (Theora + Vorbis), 3gp/3g2 (H.263 + AAC), hevc (H.265), h264 (H.264), m4v \
         (MPEG-4 Part 2), mxf (MPEG-2 + PCM), wtv (MPEG-2 + AC-3), f4v (H.264 + AAC), dv (DV + \
         PCM), mjpg (MJPEG), mpeg2video (MPEG-2), dirac (VC-2), dnxhd (DNxHD), h261 (H.261), h263 \
         (H.263), nut (MPEG-4 + Vorbis), rm (RV10 + AC-3), roq (RoQ), yuv4mpegpipe (raw YUV), gxf \
         (MPEG-2 + PCM), mxf_d10 (MPEG-2 + PCM), amv (AMV), and the raw vc1/vvc/avs2/avs3/\
         cavsvideo/evc bitstreams, which need an ffmpeg build with that encoder. Audio targets also \
         accept the ffmpeg-only audio containers (amr, aax, caf, ape, wv, tta, dts, mp2, mka, ac4, \
         flv, ts, 3gp, gif) and encode them through ffmpeg. The remaining FFmpeg formats the \
         website lists are also targets: video containers (a64, filmstrip, film_cpk, ivf, obu, \
         psp, smjpeg, ...), audio formats (alp, daud, gsm, s16le, spx, latm, ...), caption formats \
         (lrc, mcc, scc, rcwt, dvbsub, dvbtxt, tedcaptions) and the FITS image; each uses ffmpeg's \
         default muxer and codec, and the same extensions are accepted as inputs through ffmpeg's \
         demuxer."
    );
    println!();
    println!(
        "Office: docx, pptx and xlsx render to PDF (flow layout for Word and Excel, slide \
         layout for PowerPoint; charts, SmartArt and DOCX headers/footers are not drawn). \
         HTML and Markdown render to PDF through the same layout engine (headings, lists, \
         tables, links, code blocks and data-URL images; scripts, remote/relative images and \
         external stylesheets are dropped). docx, pptx and odt also become Markdown-shaped \
         text (headings, list items and pipe tables in reading order); xlsx, xls and ods \
         become one CSV per sheet, one JSON or XML document, or one text file of tab-separated \
         rows per sheet. DOCX, PPTX and XLSX also become one self-contained HTML file (images \
         inlined as data URLs), Markdown, or EPUB; ODT/ODS/XLS fall back to text-shaped HTML. \
         Text and SVG become HTML with the website's htmlEmbed wrapper. HTML and Markdown \
         tables become JSON, CSV, XML or XLSX. DOCX, PPTX, XLSX, \
         HTML, Markdown and plain text also render to every image target and to SVG/SVGZ \
         through the same layout engine and PDF rasteriser, one file per page. A PDF can be \
         written as a page-image DOCX (one SVG page per Word page) or PPTX (one PNG page per slide). \
         Text, markup, office, EPUB and image inputs also become an editable DOCX (headings, \
         paragraphs, list items, tables and inline PNG pictures); PDF keeps the page-image path. \
         Images and videos also become a one-slide page-image PPTX. \
         RTF is read into paragraphs, headings, inline formatting and simple tables and rendered \
         through the same HTML, PDF, DOCX, XLSX, EPUB, Markdown, text, CSV, JSON, XML, image, \
         SVG/SVGZ and page-image PPTX paths. DOCX, PPTX, XLSX, \
         HTML, Markdown, text, RTF, LaTeX and EPUB also become a page-image PPTX by rendering to \
         PDF and turning each page into a PNG slide. LaTeX is read as a structural subset: \
         headings, inline formatting, list items, tabular tables and verbatim blocks; it is not a \
         TeX engine. LaTeX also renders to every image target, SVG/SVGZ and EPS through its \
         HTML/PDF path. tex output writes a standalone LaTeX article from HTML or extracted PDF \
         text with sections, itemize/enumerate, tabular tables and escaped special characters. \
         rtf output writes Rich Text Format from HTML or extracted PDF text with headings, \
         inline formatting, lists and tables; bbcode output writes pandoc-shaped BBCode."
    );
    println!();
    println!(
        "Ebooks: EPUB 2 and 3, MOBI and AZW3 become text, Markdown, HTML, PDF, PCLM or DOCX; \
         MOBI and AZW3 are read in pure Rust (PalmDOC, HUFF/CDIC, MOBI 6 and KF8) and DRM is \
         refused; PDF becomes an EPUB with reflowed text and embedded images; any image input \
         becomes a one-page EPUB with the image embedded as a PNG resource. Documents and \
         images also become a classic MOBI 6 book (PalmDOC-compressed HTML, image resources \
         and EXTH metadata) or a KF8 AZW3 book. --epub-toc adds a contents page to EPUB, MOBI \
         and AZW3 output. A PDF page with no text or extractable image falls back to a page \
         image."
    );
    println!();
    println!(
        "SVG: `svg` is one format whose route follows the input: a raster is traced into \
         paths, a PDF page becomes one SVG per page, a font becomes its glyph specimen, and \
         an SVG is passed through. `svgz` is the same document gzip-compressed. Tracing is \
         limited to images of at most {max_side} pixels per side and {max_megapixels} \
         megapixels in total; --trace-preset and --trace-colors adjust it.",
        max_side = MAX_TRACE_DIMENSION,
        max_megapixels = MAX_TRACE_PIXELS / 1_000_000,
    );
    println!();
    println!(
        "Models: 3mf, stl, glb, gltf, obj, ply, fbx and dae convert between each other's mesh \
         targets stl, obj, glb and ply. STL and 3MF are Z-up and are rotated into the Y-up frame \
         the other formats use; 3MF is a ZIP+XML package, COLLADA is XML, FBX is read in both \
         its ASCII and binary containers, and glTF/GLB buffers must be embedded (GLB or data \
         URIs). 3D models do not render to images."
    );
    println!();
    println!(
        "Source and demos: c, cpp and s compile to assembly (s) with clang/gcc on PATH \
         (CONVERT2IT_CC / CONVERT2IT_CXX override the compiler); s passes through to s. \
         Cross-compiling to executables or WebAssembly is not implemented. typ is read as a \
         structural Typst markup subset into the HTML/PDF pipeline (headings, paragraphs, \
         emphasis, raw blocks, lists, links, page breaks; #set/#show/#let directives are \
         skipped and math stays literal). dem parses the PBDEMS2 demo container into JSON or \
         text and plots the camera path as SVG or a raster image; full 3D scene playback is \
         not implemented."
    );
    println!();
    println!(
        "Disks: mbr and gpt partition tables convert between each other (partition starts, \
         lengths, type families and boot flags are preserved; MBR is limited to 4 primary \
         partitions and 2 TiB). vhd, vhdx, vmdk, vdi, qcow and dmg virtual disk containers \
         convert between each other's logical disk bytes, including dynamic VHD/VHDX, sparse \
         VMDK, dynamic VDI, QCOW2 and UDIF DMG output; no filesystem is read."
    );
}

/// The name a target is asked for on the command line.
fn output_token(target: OutputFormat) -> &'static str {
    target.extension()
}

fn print_video_routes() {
    println!("source\ttarget\troute\tvideo\taudio\tfallback");
    for route in native_video_routes() {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            route.source_extension,
            output_token(route.target),
            route.route.label(),
            route.video_codecs.join(","),
            route.audio_codecs.join(","),
            route
                .fallback
                .map(|fallback| fallback.label())
                .unwrap_or("none")
        );
    }
    println!();
    println!(
        "Routing is automatic: a source whose codecs fit the target is stream-copied; any other \
         pair is re-encoded. The video and audio columns list the codecs the target copies \
         without re-encoding. A GIF is encoded because an MP4 holds no frame of an image, and \
         AVI is always encoded to MPEG-4 Part 2 video and MP3 audio. The additional video targets \
         are always encoded with the website's ffmpeg defaults (see --help). The mp3 row is the \
         --audio-container auto route: auto encodes audio the container does not play everywhere, \
         copy (--audio-container copy) keeps it as it is, and an m4a is copied under every value."
    );
}

fn run(cli: Cli) -> Result<(), String> {
    fs::create_dir_all(&cli.output)
        .map_err(|error| format!("{}: {error}", cli.output.display()))?;

    let mut inputs = Vec::with_capacity(cli.inputs.len());
    for path in &cli.inputs {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("{} has no file name", path.display()))?;
        if !cli.target.supports_input(name) {
            return Err(format!(
                "{} cannot be converted to {}",
                path.display(),
                cli.target.label()
            ));
        }
        let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        inputs.push((path.clone(), bytes));
    }

    let converted = convert_batch_with_video_config(&inputs, cli.target, cli.options, &cli.video)
        .map_err(|error| error.to_string())?;
    for file in converted {
        let relative = safe_relative_path(&file.name)?;
        let destination = cli.output.join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
        }
        let mut open = OpenOptions::new();
        open.write(true);
        if cli.overwrite {
            open.create(true).truncate(true);
        } else {
            open.create_new(true);
        }
        let mut output = open
            .open(&destination)
            .map_err(|error| format!("{}: {error}", destination.display()))?;
        output
            .write_all(&file.bytes)
            .map_err(|error| format!("{}: {error}", destination.display()))?;
        println!("{}", destination.display());
    }
    // Say which audio path was taken, since the output is predictable only if
    // the user is told what the setting actually did.
    let audio = inputs.iter().find_map(|(path, _)| {
        let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
        let (_, extension) = name.rsplit_once('.')?;
        audio_container_path(cli.target, extension, cli.options.audio_container_codec)
    });
    if let Some(path) = audio {
        println!("Audio: {}", path.label());
    }
    Ok(())
}

fn safe_relative_path(path: &Path) -> Result<PathBuf, String> {
    let mut safe = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => safe.push(part),
            _ => {
                return Err(format!(
                    "output path {} must be relative and cannot contain parent components",
                    path.display()
                ))
            }
        }
    }
    if safe.as_os_str().is_empty() {
        return Err("output path cannot be empty".to_owned());
    }
    Ok(safe)
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Cli>, String> {
    let mut args = args.peekable();
    let mut inputs = Vec::new();
    let mut target = None;
    let mut output = PathBuf::from(".");
    let mut options = ConversionOptions::default();
    let mut video = VideoToolConfig::default();
    let mut overwrite = false;

    while let Some(argument) = args.next() {
        let (flag, inline_value) = match argument.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value.to_owned())),
            _ => (argument.as_str(), None),
        };
        let mut value = || -> Result<String, String> {
            if let Some(value) = inline_value.clone() {
                return Ok(value);
            }
            args.next()
                .ok_or_else(|| format!("{flag} requires a value"))
        };

        match flag {
            "-h" | "--help" => return Ok(None),
            "-f" | "--format" => {
                let name = value()?;
                target = Some(
                    OutputFormat::from_extension(&name)
                        .ok_or_else(|| format!("unknown output format {name:?}"))?,
                );
            }
            "-o" | "--output" => output = PathBuf::from(value()?),
            "--overwrite" => overwrite = true,
            "--jpeg-quality" => {
                let quality = parse_u8(value()?, "JPEG quality")?;
                if !(1..=100).contains(&quality) {
                    return Err("JPEG quality must be between 1 and 100".to_owned());
                }
                options.jpeg_quality = Some(quality);
            }
            "--png-compression" => {
                options.png_compression = Some(parse_level(value()?, "PNG compression")?);
            }
            "--webp-quality" => {
                let quality = parse_u8(value()?, "WebP quality")?;
                if !(1..=100).contains(&quality) {
                    return Err("WebP quality must be between 1 and 100".to_owned());
                }
                options.webp_quality = Some(quality);
            }
            "--webp-lossless" => options.webp_lossless = true,
            "--archive-compression" => {
                options.archive_compression = Some(parse_level(value()?, "archive compression")?);
            }
            "--audio-sample-rate" => {
                let rate = value()?
                    .parse::<u32>()
                    .map_err(|_| "audio sample rate must be a number".to_owned())?;
                if !(ConversionOptions::MIN_AUDIO_SAMPLE_RATE
                    ..=ConversionOptions::MAX_AUDIO_SAMPLE_RATE)
                    .contains(&rate)
                {
                    return Err(format!(
                        "audio sample rate must be between {} and {}",
                        ConversionOptions::MIN_AUDIO_SAMPLE_RATE,
                        ConversionOptions::MAX_AUDIO_SAMPLE_RATE
                    ));
                }
                options.audio_sample_rate = Some(rate);
            }
            "--audio-channels" => {
                options.audio_channels = Some(match value()?.to_ascii_lowercase().as_str() {
                    "mono" | "1" => AudioChannels::Mono,
                    "stereo" | "2" => AudioChannels::Stereo,
                    other => return Err(format!("unknown channel layout {other:?}")),
                });
            }
            "--audio-track" => {
                options.audio_track = Some(
                    value()?
                        .parse::<usize>()
                        .map_err(|_| "audio track must be a non-negative number".to_owned())?,
                );
            }
            "--audio-bit-depth" => {
                options.audio_bit_depth = match value()?.to_ascii_lowercase().as_str() {
                    "16" | "16-bit" => AudioBitDepth::Bit16,
                    "24" | "24-bit" => AudioBitDepth::Bit24,
                    "32" | "float32" | "32-bit-float" => AudioBitDepth::Float32,
                    other => return Err(format!("unknown audio bit depth {other:?}")),
                };
            }
            "--mp3-bitrate" => {
                options.mp3_bitrate = match value()?.as_str() {
                    "128" => Mp3Bitrate::Kbps128,
                    "192" => Mp3Bitrate::Kbps192,
                    "256" => Mp3Bitrate::Kbps256,
                    "320" => Mp3Bitrate::Kbps320,
                    other => return Err(format!("unknown MP3 bitrate {other:?}")),
                };
            }
            "--image-background" => {
                let value = value()?;
                options.image_background = parse_rgb(&value)?;
            }
            "--no-exif-orientation" => options.image_apply_exif_orientation = false,
            "--pdf-page-size" => {
                options.pdf_page_size = match value()?.to_ascii_lowercase().as_str() {
                    "a3" => PdfPageSize::A3,
                    "a4" => PdfPageSize::A4,
                    "a5" => PdfPageSize::A5,
                    "letter" => PdfPageSize::Letter,
                    "legal" => PdfPageSize::Legal,
                    other => return Err(format!("unknown PDF page size {other:?}")),
                };
            }
            "--pdf-orientation" => {
                options.pdf_orientation = match value()?.to_ascii_lowercase().as_str() {
                    "portrait" => PdfOrientation::Portrait,
                    "landscape" => PdfOrientation::Landscape,
                    other => return Err(format!("unknown PDF orientation {other:?}")),
                };
            }
            "--pdf-image-fit" => {
                options.pdf_image_fit = match value()?.to_ascii_lowercase().as_str() {
                    "contain" => PdfImageFit::Contain,
                    "cover" => PdfImageFit::Cover,
                    other => return Err(format!("unknown PDF image fit {other:?}")),
                };
            }
            "--pdf-font-size" => {
                let size = value()?
                    .parse::<u32>()
                    .map_err(|_| "PDF font size must be a number".to_owned())?;
                if !(ConversionOptions::MIN_PDF_FONT_SIZE..=ConversionOptions::MAX_PDF_FONT_SIZE)
                    .contains(&size)
                {
                    return Err("PDF font size is out of range".to_owned());
                }
                options.pdf_font_size = size;
            }
            "--video-frame-ms" => {
                let frame = value()?
                    .parse::<u32>()
                    .map_err(|_| "video frame time must be a number".to_owned())?;
                if frame > ConversionOptions::MAX_VIDEO_FRAME_TIME_MS {
                    return Err("video frame time is out of range".to_owned());
                }
                options.video_frame_time_ms = frame;
            }
            "--thumbnail-width" => {
                let width = value()?
                    .parse::<u32>()
                    .map_err(|_| "thumbnail width must be a number".to_owned())?;
                if width > ConversionOptions::MAX_VIDEO_THUMBNAIL_WIDTH {
                    return Err("thumbnail width is out of range".to_owned());
                }
                options.video_thumbnail_width = width;
            }
            "--audio-container" => {
                options.audio_container_codec = match value()?.to_ascii_lowercase().as_str() {
                    "auto" => AudioContainerCodec::Auto,
                    "copy" => AudioContainerCodec::Copy,
                    "aac" => AudioContainerCodec::Aac,
                    other => return Err(format!("unknown audio container setting {other:?}")),
                };
            }
            "--trace-preset" => {
                let name = value()?;
                options.trace_preset = TracePreset::from_name(&name)
                    .ok_or_else(|| format!("unknown trace preset {name:?}"))?;
            }
            "--trace-colors" => {
                let colors = value()?
                    .parse::<u16>()
                    .map_err(|_| "trace colours must be a number".to_owned())?;
                if !(ConversionOptions::MIN_TRACE_COLORS..=ConversionOptions::MAX_TRACE_COLORS)
                    .contains(&colors)
                {
                    return Err(format!(
                        "trace colours must be between {} and {}",
                        ConversionOptions::MIN_TRACE_COLORS,
                        ConversionOptions::MAX_TRACE_COLORS
                    ));
                }
                options.trace_colors = Some(colors);
            }
            "--ffmpeg" => video = VideoToolConfig::with_ffmpeg(value()?),
            "--pdf-margin" => {
                let margin = value()?
                    .parse::<u32>()
                    .map_err(|_| "PDF margin must be a number".to_owned())?;
                if !(ConversionOptions::MIN_PDF_MARGIN..=ConversionOptions::MAX_PDF_MARGIN)
                    .contains(&margin)
                {
                    return Err("PDF margin is out of range".to_owned());
                }
                options.pdf_margin = margin;
            }
            "--epub-toc" => options.epub_toc = true,
            "--" => {
                inputs.extend(args.map(PathBuf::from));
                break;
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag:?}")),
            input => inputs.push(PathBuf::from(input)),
        }
    }

    let target = target.ok_or_else(|| "--format is required".to_owned())?;
    if inputs.is_empty() {
        return Err("at least one input file is required".to_owned());
    }
    Ok(Some(Cli {
        inputs,
        target,
        output,
        options,
        video,
        overwrite,
    }))
}

fn parse_u8(value: String, label: &str) -> Result<u8, String> {
    value
        .parse::<u8>()
        .map_err(|_| format!("{label} must be a number"))
}

fn parse_level(value: String, label: &str) -> Result<u8, String> {
    let level = parse_u8(value, label)?;
    if !(1..=9).contains(&level) {
        return Err(format!("{label} must be between 1 and 9"));
    }
    Ok(level)
}

fn parse_rgb(value: &str) -> Result<[u8; 3], String> {
    let value = value.trim_start_matches('#');
    if value.len() != 6 {
        return Err("image background must be RRGGBB".to_owned());
    }
    let red = u8::from_str_radix(&value[0..2], 16)
        .map_err(|_| "image background must be RRGGBB".to_owned())?;
    let green = u8::from_str_radix(&value[2..4], 16)
        .map_err(|_| "image background must be RRGGBB".to_owned())?;
    let blue = u8::from_str_radix(&value[4..6], 16)
        .map_err(|_| "image background must be RRGGBB".to_owned())?;
    Ok([red, green, blue])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn ffmpeg_stub() -> &'static Path {
        static STUB: OnceLock<PathBuf> = OnceLock::new();
        STUB.get_or_init(|| {
            let directory = std::env::temp_dir()
                .join(format!("convert2it-cli-ffmpeg-stub-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let source = directory.join("ffmpeg_stub.rs");
            std::fs::write(
                &source,
                r#"
use std::{env, fs, io::{self, Write}, process};
fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if let Ok(log) = env::var("STUB_LOG") {
        let _ = fs::write(log, args.join("\n"));
    }
    if let Ok(code) = env::var("STUB_EXIT") {
        if let Ok(stderr) = env::var("STUB_STDERR") { eprintln!("{stderr}"); }
        process::exit(code.parse().unwrap_or(1));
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

    struct EnvGuard(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl EnvGuard {
        fn new() -> Self {
            Self(Vec::new())
        }
        fn set(&mut self, key: &'static str, value: impl AsRef<std::ffi::OsStr>) -> &mut Self {
            self.0.push((key, std::env::var_os(key)));
            std::env::set_var(key, value);
            self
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

    fn parse(args: &[&str]) -> Result<Option<Cli>, String> {
        parse_args(args.iter().map(|argument| (*argument).to_owned()))
    }

    #[test]
    fn parses_formats_options_and_inputs() {
        let cli = parse(&[
            "--format",
            "mp3",
            "--output",
            "out",
            "--audio-channels",
            "mono",
            "--mp3-bitrate",
            "320",
            "--epub-toc",
            "--overwrite",
            "one.wav",
            "two.wav",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.target, OutputFormat::Mp3);
        assert_eq!(cli.output, PathBuf::from("out"));
        assert_eq!(cli.options.audio_channels, Some(AudioChannels::Mono));
        assert_eq!(cli.options.mp3_bitrate, Mp3Bitrate::Kbps320);
        assert!(cli.options.epub_toc);
        assert!(cli.overwrite);
        assert_eq!(
            cli.inputs,
            [PathBuf::from("one.wav"), PathBuf::from("two.wav")]
        );
    }

    #[test]
    fn cli_converts_pdf_to_epub_and_epub_to_pdf() {
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-ebook-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let output_text = output.to_string_lossy().into_owned();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        let pdf = fixture.join("sample-chrome.pdf");

        let cli = parse(&[
            "--format",
            "epub",
            "--epub-toc",
            "--output",
            output_text.as_str(),
            pdf.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        let epub = output.join("sample-chrome.epub");
        let bytes = std::fs::read(&epub).unwrap();
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert!(archive.by_name("mimetype").is_ok());
        assert!(archive.by_name("OEBPS/contents.xhtml").is_ok());

        let pdf_output = directory.join("pdf-out");
        std::fs::create_dir_all(&pdf_output).unwrap();
        let pdf_output_text = pdf_output.to_string_lossy().into_owned();
        let cli = parse(&[
            "--format",
            "pdf",
            "--output",
            pdf_output_text.as_str(),
            epub.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        let converted = std::fs::read(pdf_output.join("sample-chrome.pdf")).unwrap();
        assert!(converted.starts_with(b"%PDF-"));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn svg_format_routes_by_input_kind() {
        for name in ["photo.png", "photo.jpg", "photo.jpeg", "icon.webp"] {
            let cli = parse(&["--format", "svg", name]).unwrap().unwrap();
            assert_eq!(cli.target, OutputFormat::Svg, "{name}");
        }
        let font = parse(&["--format", "svg", "font.ttf"]).unwrap().unwrap();
        assert_eq!(font.target, OutputFormat::Svg);
        let pdf = parse(&["--format", "svg", "report.pdf"]).unwrap().unwrap();
        assert_eq!(pdf.target, OutputFormat::Svg);
        let svgz = parse(&["--format", "svgz", "photo.png"]).unwrap().unwrap();
        assert_eq!(svgz.target, OutputFormat::Svgz);
        let batch = parse(&["--format", "svg", "one.png", "two.jpg"])
            .unwrap()
            .unwrap();
        assert_eq!(batch.target, OutputFormat::Svg);
        // The invented pseudo-formats no longer parse.
        for name in ["svg-trace", "svg-page", "files"] {
            let error = parse(&["--format", name, "photo.png"]).unwrap_err();
            assert!(error.contains("unknown output format"), "{name}: {error}");
        }
    }

    #[test]
    fn cli_svg_traces_rasters_and_keeps_fonts() {
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-svg-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        let raster = directory.join("logo.png");
        std::fs::copy(fixture.join("trace-logo.png"), &raster).unwrap();
        let font = directory.join("font.ttf");
        std::fs::copy(fixture.join("abel-regular.ttf"), &font).unwrap();
        let pdf = directory.join("report.pdf");
        std::fs::copy(fixture.join("sample-chrome.pdf"), &pdf).unwrap();
        let output = directory.join("out");
        let output_text = output.to_string_lossy().into_owned();

        let cli = parse(&[
            "--format",
            "svg",
            "--output",
            output_text.as_str(),
            raster.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.target, OutputFormat::Svg);
        run(cli).unwrap();
        let traced = std::fs::read_to_string(output.join("logo.svg")).unwrap();
        assert!(traced.starts_with("<?xml"), "{traced}");
        assert!(traced.contains("<svg"), "{traced}");
        assert!(traced.contains("<path"), "{traced}");

        let cli = parse(&[
            "--format",
            "svg",
            "--output",
            output_text.as_str(),
            font.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.target, OutputFormat::Svg);
        run(cli).unwrap();
        let specimen = std::fs::read_to_string(output.join("font.svg")).unwrap();
        assert!(specimen.contains("<glyph "), "{specimen}");
        assert!(specimen.contains("<path d=\""), "{specimen}");
        assert!(!specimen.contains("<text"), "{specimen}");

        let cli = parse(&[
            "--format",
            "svg",
            "--output",
            output_text.as_str(),
            pdf.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.target, OutputFormat::Svg);
        run(cli).unwrap();
        let page = std::fs::read_to_string(output.join("report_0.svg")).unwrap();
        assert!(page.starts_with("<svg"), "{page}");
        assert!(page.contains("viewBox="), "{page}");

        let cli = parse(&[
            "--format",
            "svgz",
            "--output",
            output_text.as_str(),
            raster.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.target, OutputFormat::Svgz);
        run(cli).unwrap();
        let compressed = std::fs::read(output.join("logo.svgz")).unwrap();
        assert_eq!(&compressed[..2], &[0x1f, 0x8b]);
        let mut decoder = flate2::read::GzDecoder::new(compressed.as_slice());
        let mut decompressed = String::new();
        std::io::Read::read_to_string(&mut decoder, &mut decompressed).unwrap();
        assert!(decompressed.contains("<svg"), "{decompressed}");

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn parses_trace_options() {
        let cli = parse(&[
            "--format",
            "svg",
            "--trace-preset",
            "detailed",
            "--trace-colors",
            "32",
            "photo.png",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.options.trace_preset, TracePreset::Detailed);
        assert_eq!(cli.options.trace_colors, Some(32));
        assert!(parse(&["--format", "svg", "--trace-preset", "bogus", "photo.png"]).is_err());
        assert!(parse(&["--format", "svg", "--trace-colors", "1", "photo.png"]).is_err());
        assert!(parse(&["--format", "svg", "--trace-colors", "257", "photo.png"]).is_err());
    }

    #[test]
    fn parses_webp_quality_and_lossless() {
        let default = parse(&["--format", "webp", "photo.png"]).unwrap().unwrap();
        assert_eq!(default.options.webp_quality, None);
        assert!(!default.options.webp_lossless);
        let cli = parse(&[
            "--format",
            "webp",
            "--webp-quality",
            "90",
            "--webp-lossless",
            "photo.png",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.options.webp_quality, Some(90));
        assert!(cli.options.webp_lossless);
        assert!(parse(&["--format", "webp", "--webp-quality", "0", "photo.png"]).is_err());
        assert!(parse(&["--format", "webp", "--webp-quality", "101", "photo.png"]).is_err());
    }

    #[test]
    fn cli_webp_is_lossy_by_default_with_a_lossless_toggle() {
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-webp-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let input = directory.join("noise.png");
        let mut pixels = image::RgbImage::new(64, 64);
        let mut state = 0x9e37_79b9u32;
        for pixel in pixels.pixels_mut() {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *pixel = image::Rgb([(state >> 16) as u8, (state >> 8) as u8, state as u8]);
        }
        image::DynamicImage::ImageRgb8(pixels)
            .write_to(
                &mut std::fs::File::create(&input).unwrap(),
                image::ImageFormat::Png,
            )
            .unwrap();
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let input_text = input.to_string_lossy().into_owned();
        let output_text = output.to_string_lossy().into_owned();

        let default = parse(&[
            "--format",
            "webp",
            "--overwrite",
            "--output",
            output_text.as_str(),
            input_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(default).unwrap();
        let lossy = std::fs::read(output.join("noise.webp")).unwrap();
        assert!(lossy.windows(4).any(|window| window == b"VP8 "));
        assert!(!lossy.windows(4).any(|window| window == b"VP8L"));

        let lossless = parse(&[
            "--format",
            "webp",
            "--webp-lossless",
            "--overwrite",
            "--output",
            output_text.as_str(),
            input_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(lossless).unwrap();
        let lossless_bytes = std::fs::read(output.join("noise.webp")).unwrap();
        assert!(lossless_bytes.windows(4).any(|window| window == b"VP8L"));
        assert!(lossy.len() < lossless_bytes.len());

        let low = parse(&[
            "--format",
            "webp",
            "--webp-quality",
            "10",
            "--overwrite",
            "--output",
            output_text.as_str(),
            input_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(low).unwrap();
        let low_bytes = std::fs::read(output.join("noise.webp")).unwrap();
        let high = parse(&[
            "--format",
            "webp",
            "--webp-quality",
            "95",
            "--overwrite",
            "--output",
            output_text.as_str(),
            input_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(high).unwrap();
        let high_bytes = std::fs::read(output.join("noise.webp")).unwrap();
        assert!(low_bytes.len() < high_bytes.len());

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn accepts_inline_values_and_gzip() {
        let cli = parse(&["--format=gzip", "--output=out", "note.txt"])
            .unwrap()
            .unwrap();
        assert_eq!(cli.target, OutputFormat::Gzip);
        assert_eq!(cli.options, ConversionOptions::default());
        assert_eq!(
            parse(&["--format", "gzip", "note.txt"])
                .unwrap()
                .unwrap()
                .target,
            OutputFormat::Gzip
        );
        assert!(parse(&["--format=files", "--output=out", "bundle.zip"]).is_err());
    }

    #[test]
    fn parses_the_audio_container_setting() {
        let default = parse(&["--format", "mp4", "song.mp3"]).unwrap().unwrap();
        assert_eq!(
            default.options.audio_container_codec,
            AudioContainerCodec::Auto
        );
        for (token, expected) in [
            ("auto", AudioContainerCodec::Auto),
            ("copy", AudioContainerCodec::Copy),
            ("aac", AudioContainerCodec::Aac),
        ] {
            let cli = parse(&["--format", "mp4", "--audio-container", token, "song.mp3"])
                .unwrap()
                .unwrap();
            assert_eq!(cli.options.audio_container_codec, expected, "{token}");
        }
        assert!(parse(&["--format", "mp4", "--audio-container", "flac", "song.mp3"]).is_err());
    }

    #[test]
    fn parses_ogg_mov_and_avi_targets() {
        for (name, expected) in [
            ("ogg", OutputFormat::Ogg),
            ("mov", OutputFormat::Mov),
            ("avi", OutputFormat::Avi),
        ] {
            let cli = parse(&["--format", name, "input.bin"]).unwrap().unwrap();
            assert_eq!(cli.target, expected, "{name}");
        }
    }

    #[test]
    fn parses_the_new_ffmpeg_video_targets() {
        for (name, expected) in [
            ("wmv", OutputFormat::Wmv),
            ("flv", OutputFormat::Flv),
            ("mpg", OutputFormat::Mpg),
            ("mpeg", OutputFormat::Mpg),
            ("ts", OutputFormat::Ts),
            ("mpegts", OutputFormat::Ts),
            ("ogv", OutputFormat::Ogv),
            ("3gp", OutputFormat::ThreeGp),
            ("3g2", OutputFormat::ThreeG2),
            ("hevc", OutputFormat::Hevc),
            ("h264", OutputFormat::H264),
            ("m4v", OutputFormat::M4v),
            ("vob", OutputFormat::Vob),
            ("mxf", OutputFormat::Mxf),
            ("asf", OutputFormat::Asf),
            ("wtv", OutputFormat::Wtv),
            ("f4v", OutputFormat::F4v),
            ("dv", OutputFormat::Dv),
            ("mjpg", OutputFormat::Mjpg),
            ("mpeg2video", OutputFormat::Mpeg2Video),
            ("vc1", OutputFormat::Vc1),
            ("vvc", OutputFormat::Vvc),
            ("avs2", OutputFormat::Avs2),
            ("avs3", OutputFormat::Avs3),
            ("cavsvideo", OutputFormat::CavsVideo),
            ("dirac", OutputFormat::Dirac),
            ("dnxhd", OutputFormat::Dnxhd),
            ("evc", OutputFormat::Evc),
            ("h261", OutputFormat::H261),
            ("h263", OutputFormat::H263),
            ("nut", OutputFormat::Nut),
            ("rm", OutputFormat::Rm),
            ("roq", OutputFormat::Roq),
            ("swf", OutputFormat::Swf),
            ("yuv4mpegpipe", OutputFormat::Yuv4MpegPipe),
            ("gxf", OutputFormat::Gxf),
            ("mxf_d10", OutputFormat::MxfD10),
            ("amv", OutputFormat::Amv),
        ] {
            let cli = parse(&["--format", name, "input.bin"]).unwrap().unwrap();
            assert_eq!(cli.target, expected, "{name}");
        }
    }

    #[test]
    fn parses_the_remaining_ffmpeg_targets() {
        use convert_to_it_native::FfmpegFormat;
        for (name, expected) in [
            ("a64", FfmpegFormat::A64),
            ("filmstrip", FfmpegFormat::Filmstrip),
            ("film_cpk", FfmpegFormat::FilmCpk),
            ("fits", FfmpegFormat::Fits),
            ("ivf", FfmpegFormat::Ivf),
            ("obu", FfmpegFormat::Obu),
            ("psp", FfmpegFormat::Psp),
            ("smjpeg", FfmpegFormat::Smjpeg),
            ("vc1test", FfmpegFormat::Vc1test),
            ("alp", FfmpegFormat::Alp),
            ("daud", FfmpegFormat::Daud),
            ("gsm", FfmpegFormat::Gsm),
            ("s16le", FfmpegFormat::S16le),
            ("spx", FfmpegFormat::Spx),
            ("latm", FfmpegFormat::Latm),
            ("qta", FfmpegFormat::Qta),
            ("oga", FfmpegFormat::Oga),
            ("tco", FfmpegFormat::Tco),
            ("lrc", FfmpegFormat::Lrc),
            ("mcc", FfmpegFormat::Mcc),
            ("scc", FfmpegFormat::Scc),
            ("rcwt", FfmpegFormat::Rcwt),
        ] {
            let cli = parse(&["--format", name, "input.bin"]).unwrap().unwrap();
            assert_eq!(cli.target, OutputFormat::Ffmpeg(expected), "{name}");
        }
    }

    #[test]
    fn cli_converts_mp3_to_ogg_without_ffmpeg() {
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-ogg-{}", std::process::id()));
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let input = directory.join("metadata-tone.mp3");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join("metadata-tone.mp3"),
            &input,
        )
        .unwrap();
        let cli = parse(&[
            "--format",
            "ogg",
            "--output",
            output.to_str().unwrap(),
            input.to_str().unwrap(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        let bytes = std::fs::read(output.join("metadata-tone.ogg")).unwrap();
        assert!(bytes.starts_with(b"OggS"));
        assert!(bytes.windows(8).any(|window| window == b"OpusHead"));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn parses_video_options_and_ffmpeg_override() {
        let cli = parse(&[
            "--format",
            "webm",
            "--ffmpeg",
            "/tmp/ffmpeg-stub",
            "--video-frame-ms",
            "1500",
            "--thumbnail-width",
            "640",
            "movie.mp4",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(cli.target, OutputFormat::Webm);
        assert_eq!(cli.options.video_frame_time_ms, 1500);
        assert_eq!(cli.options.video_thumbnail_width, 640);
        assert_eq!(cli.video.ffmpeg, Some(PathBuf::from("/tmp/ffmpeg-stub")));
    }

    #[test]
    fn cli_video_remux_and_thumbnail_use_the_stub_and_overwrite_policy() {
        let _lock = ENV_LOCK.lock().unwrap();
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-video-test-{}", std::process::id()));
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let input = directory.join("sample-vp9-opus.mp4");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join("sample-vp9-opus.mp4"),
            &input,
        )
        .unwrap();
        let prepared = directory.join("prepared.webm");
        std::fs::write(&prepared, b"\x1aE\xdf\xa3stub-webm").unwrap();
        let log = directory.join("args.log");
        let png = directory.join("thumb.png");
        let image = image::RgbImage::from_pixel(2, 2, image::Rgb([10, 20, 30]));
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&png, png_bytes.into_inner()).unwrap();

        let mut env = EnvGuard::new();
        env.set("STUB_OUTPUT", &prepared)
            .set("STUB_LOG", &log)
            .set("STUB_PNG", &png);

        let make_cli = |overwrite| Cli {
            inputs: vec![input.clone()],
            target: OutputFormat::Webm,
            output: output.clone(),
            options: ConversionOptions::default(),
            video: VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            overwrite,
        };
        run(make_cli(false)).unwrap();
        let remuxed = output.join("sample-vp9-opus.webm");
        assert_eq!(std::fs::read(&remuxed).unwrap(), b"\x1aE\xdf\xa3stub-webm");
        assert!(
            run(make_cli(false)).is_err(),
            "existing output must be refused"
        );
        run(make_cli(true)).unwrap();

        let thumbnail = Cli {
            inputs: vec![input.clone()],
            target: OutputFormat::Png,
            output: output.clone(),
            options: ConversionOptions {
                video_frame_time_ms: 1_500,
                video_thumbnail_width: 64,
                ..Default::default()
            },
            video: VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            overwrite: false,
        };
        run(thumbnail).unwrap();
        let thumbnail_bytes = std::fs::read(output.join("sample-vp9-opus.png")).unwrap();
        assert_eq!(
            image::load_from_memory(&thumbnail_bytes).unwrap().width(),
            2
        );
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.contains("image2pipe"));
        assert!(args.contains("1.500"));

        env.set("STUB_EXIT", "9").set("STUB_STDERR", "cli boom");
        let error = run(Cli {
            inputs: vec![input.clone()],
            target: OutputFormat::Webm,
            output: output.clone(),
            options: ConversionOptions::default(),
            video: VideoToolConfig::with_ffmpeg(ffmpeg_stub()),
            overwrite: true,
        })
        .unwrap_err();
        assert!(error.contains("ffmpeg exited with 9"), "{error}");
        assert!(error.contains("cli boom"), "{error}");

        let error = run(Cli {
            inputs: vec![input],
            target: OutputFormat::Webm,
            output,
            options: ConversionOptions::default(),
            video: VideoToolConfig::with_ffmpeg(directory.join("missing-ffmpeg")),
            overwrite: true,
        })
        .unwrap_err();
        assert!(error.contains("ffmpeg was not found"), "{error}");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_cli_video_when_available() {
        let _lock = ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("CLI test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-real-video-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let input = directory.join("synthetic.mp4");
        generate_real_video(&ffmpeg, &input);
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let ffmpeg_text = ffmpeg.to_string_lossy().into_owned();
        let output_text = output.to_string_lossy().into_owned();
        let input_text = input.to_string_lossy().into_owned();

        let cli = parse(&[
            "--format",
            "webm",
            "--ffmpeg",
            ffmpeg_text.as_str(),
            "--output",
            output_text.as_str(),
            input_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        let webm = std::fs::read(output.join("synthetic.webm")).unwrap();
        assert!(!webm.is_empty());
        assert!(webm.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));

        let back_output = directory.join("back");
        std::fs::create_dir_all(&back_output).unwrap();
        let webm_text = output.join("synthetic.webm").to_string_lossy().into_owned();
        let back_output_text = back_output.to_string_lossy().into_owned();
        let cli = parse(&[
            "--format",
            "mp4",
            "--ffmpeg",
            ffmpeg_text.as_str(),
            "--output",
            back_output_text.as_str(),
            webm_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        let back = std::fs::read(back_output.join("synthetic.mp4")).unwrap();
        assert_eq!(back.get(4..8), Some(b"ftyp".as_slice()));

        for (name, format) in [
            ("png", image::ImageFormat::Png),
            ("jpg", image::ImageFormat::Jpeg),
            ("webp", image::ImageFormat::WebP),
        ] {
            let cli = parse(&[
                "--format",
                name,
                "--ffmpeg",
                ffmpeg_text.as_str(),
                "--video-frame-ms",
                "500",
                "--thumbnail-width",
                "160",
                "--output",
                output_text.as_str(),
                input_text.as_str(),
            ])
            .unwrap()
            .unwrap();
            run(cli).unwrap();
            let bytes = std::fs::read(output.join(format!("synthetic.{name}"))).unwrap();
            assert!(!bytes.is_empty());
            assert_eq!(image::guess_format(&bytes).unwrap(), format);
            let decoded = image::load_from_memory(&bytes).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (160, 120));
        }

        let empty_output = directory.join("empty-out");
        std::fs::create_dir_all(&empty_output).unwrap();
        let empty_output_text = empty_output.to_string_lossy().into_owned();
        let cli = parse(&[
            "--format",
            "png",
            "--ffmpeg",
            ffmpeg_text.as_str(),
            "--video-frame-ms",
            "10000",
            "--thumbnail-width",
            "160",
            "--output",
            empty_output_text.as_str(),
            input_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        let error = run(cli).unwrap_err();
        assert!(error.contains("ffmpeg produced no output"), "{error}");
        assert!(std::fs::read_dir(&empty_output).unwrap().next().is_none());

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_cli_converts_new_ffmpeg_targets_and_inputs_when_available() {
        let _lock = ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("CLI new FFmpeg format test") else {
            return;
        };
        let directory =
            std::env::temp_dir().join(format!("convert2it-cli-new-ffmpeg-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let input = directory.join("synthetic.mp4");
        generate_real_video(&ffmpeg, &input);
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let ffmpeg_text = ffmpeg.to_string_lossy().into_owned();
        let output_text = output.to_string_lossy().into_owned();
        let input_text = input.to_string_lossy().into_owned();
        for (name, magic) in [
            ("a64", b"\x00\x00\x00\x00".as_slice()),
            ("filmstrip", b"\x00\x00\x00\x00".as_slice()),
            ("ivf", b"DKIF".as_slice()),
            ("psp", b"\x00\x00\x00\x00".as_slice()),
            ("smjpeg", b"\x00\x00\x00\x00".as_slice()),
        ] {
            let cli = parse(&[
                "--format",
                name,
                "--ffmpeg",
                ffmpeg_text.as_str(),
                "--output",
                output_text.as_str(),
                input_text.as_str(),
            ])
            .unwrap()
            .unwrap();
            run(cli).unwrap();
            let bytes = std::fs::read(output.join(format!("synthetic.{name}"))).unwrap();
            assert!(!bytes.is_empty(), "{name}");
            if name == "ivf" {
                assert_eq!(bytes.get(..4), Some(magic), "{name}");
            }
        }
        let audio = directory.join("tone.wav");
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
            .arg(&audio)
            .status()
            .unwrap();
        assert!(status.success());
        let raw = directory.join("tone.s16le");
        let status = std::process::Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&audio)
            .args(["-c:a", "pcm_s16le", "-f", "s16le"])
            .arg(&raw)
            .status()
            .unwrap();
        assert!(status.success());
        let raw_output = directory.join("raw-out");
        std::fs::create_dir_all(&raw_output).unwrap();
        let raw_text = raw.to_string_lossy().into_owned();
        let raw_output_text = raw_output.to_string_lossy().into_owned();
        let cli = parse(&[
            "--format",
            "wav",
            "--ffmpeg",
            ffmpeg_text.as_str(),
            "--output",
            raw_output_text.as_str(),
            raw_text.as_str(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        let wav = std::fs::read(raw_output.join("tone.wav")).unwrap();
        assert!(wav.starts_with(b"RIFF") && wav.get(8..12) == Some(b"WAVE".as_slice()));
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn real_ffmpeg_cli_wraps_audio_and_encodes_a_gif_when_available() {
        let _lock = ENV_LOCK.lock().unwrap();
        let Some(ffmpeg) = ffmpeg_for_real_test("CLI container-source test") else {
            return;
        };
        let directory = std::env::temp_dir().join(format!(
            "convert2it-cli-container-source-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let output = directory.join("out");
        std::fs::create_dir_all(&output).unwrap();
        let ffmpeg_text = ffmpeg.to_string_lossy().into_owned();
        let output_text = output.to_string_lossy().into_owned();

        let mp3 = directory.join("tone.mp3");
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join("metadata-tone.mp3"),
            &mp3,
        )
        .unwrap();
        let gif = directory.join("animation.gif");
        let generated = std::process::Command::new(&ffmpeg)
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
            .arg(&gif)
            .output()
            .unwrap();
        assert!(
            generated.status.success(),
            "ffmpeg could not generate the GIF sample: {}",
            String::from_utf8_lossy(&generated.stderr)
        );

        for input in [&mp3, &gif] {
            let cli = parse(&[
                "--format",
                "mp4",
                "--ffmpeg",
                ffmpeg_text.as_str(),
                "--output",
                output_text.as_str(),
                input.to_string_lossy().as_ref(),
            ])
            .unwrap()
            .unwrap();
            run(cli).unwrap();
        }

        let wrapped = std::fs::read(output.join("tone.mp4")).unwrap();
        assert_eq!(wrapped.get(4..8), Some(b"ftyp".as_slice()));
        let animated = std::fs::read(output.join("animation.mp4")).unwrap();
        assert_eq!(animated.get(4..8), Some(b"ftyp".as_slice()));

        let hash = |input: &Path| {
            let hashed = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(input)
                .args(["-map", "0:a", "-c", "copy", "-f", "md5", "-"])
                .output()
                .unwrap();
            assert!(hashed.status.success());
            String::from_utf8_lossy(&hashed.stdout).trim().to_owned()
        };
        let codec = |path: &Path| {
            let probed = std::process::Command::new(&ffmpeg)
                .args(["-v", "error", "-i"])
                .arg(path)
                .args(["-map", "0:a", "-c", "copy", "-f", "null", "-"])
                .output()
                .unwrap();
            assert!(probed.status.success());
            let details = std::process::Command::new(ffmpeg.with_file_name(if cfg!(windows) {
                "ffprobe.exe"
            } else {
                "ffprobe"
            }))
            .args([
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=codec_name",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(path)
            .output();
            match details {
                Ok(details) if details.status.success() => {
                    String::from_utf8_lossy(&details.stdout).trim().to_owned()
                }
                _ => "<no ffprobe>".to_owned(),
            }
        };

        // The default (Auto) encodes MP3 audio into AAC, because MP4 players do
        // not all take MP3.
        assert_ne!(
            hash(&mp3),
            hash(&output.join("tone.mp4")),
            "Auto should have re-encoded the MP3 stream"
        );
        assert_eq!(codec(&output.join("tone.mp4")), "aac");

        // --audio-container copy keeps the stream as it is.
        let copied_output = directory.join("copied");
        std::fs::create_dir_all(&copied_output).unwrap();
        let cli = parse(&[
            "--format",
            "mp4",
            "--audio-container",
            "copy",
            "--ffmpeg",
            ffmpeg_text.as_str(),
            "--output",
            copied_output.to_string_lossy().as_ref(),
            mp3.to_string_lossy().as_ref(),
        ])
        .unwrap()
        .unwrap();
        run(cli).unwrap();
        assert_eq!(
            hash(&mp3),
            hash(&copied_output.join("tone.mp4")),
            "the CLI's Copy setting does not carry the source audio intact"
        );
        assert_eq!(codec(&copied_output.join("tone.mp4")), "mp3");

        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn rejects_unknown_formats_and_options() {
        assert!(parse(&["--format", "nope", "file.txt"]).is_err());
        assert!(parse(&["--format", "png", "--nope", "file.png"]).is_err());
        assert!(parse(&["file.png"]).is_err());
    }

    #[test]
    fn rejects_escaping_output_paths() {
        assert!(safe_relative_path(Path::new("../evil.txt")).is_err());
        assert_eq!(
            safe_relative_path(Path::new("nested/one.txt")).unwrap(),
            PathBuf::from("nested/one.txt")
        );
    }
}

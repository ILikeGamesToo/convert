// SPDX-License-Identifier: GPL-2.0-or-later

//! Output formats and the native format registry.

use crate::ffmpeg_formats::{FfmpegFormat, FfmpegKind};
use crate::input_format;
use crate::shared::{
    file_extension, is_archive_name, is_audio_extension, is_data_extension, is_database_extension,
    is_ebook_extension, is_epub_extension, is_font_extension, is_html_extension,
    is_image_input_extension, is_latex_extension, is_markdown_extension, is_markup_extension,
    is_mobi_extension, is_office_extension, is_pdf_extension, is_rtf_extension,
    is_video_input_extension,
};
use crate::video::{native_video_routes, video_container_source, VideoRouteInfo};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum OutputFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Tiff,
    Ico,
    Ppm,
    Pbm,
    Pgm,
    Pam,
    Tga,
    Qoi,
    Hdr,
    Farbfeld,
    Pdf,
    /// PCLm printer raster document, a PDF 1.4 subset of image strips.
    Pclm,
    /// PWG raster printer document, a multi-page CUPS raster stream.
    Pwg,
    Text,
    TextUtf8NoBom,
    TextUtf8Bom,
    TextUtf16Le,
    TextUtf16Be,
    TextUtf32Le,
    TextUtf32Be,
    TextUtf1,
    TextUtf7,
    TextUtf8Mod,
    TextUtfEBCDIC,
    Csv,
    Json,
    Xml,
    Yaml,
    Toml,
    Wav,
    Flac,
    Aiff,
    Au,
    Opus,
    Mp3,
    /// Ogg audio, written as Ogg Opus.
    Ogg,
    /// M4A audio: an MP4 container holding an AAC track, encoded with ffmpeg.
    M4a,
    /// Raw AAC audio in an ADTS stream, encoded with ffmpeg.
    Aac,
    /// Dolby AC-3 audio.
    Ac3,
    /// Remux a compatible video into an MP4 container without re-encoding.
    Mp4,
    /// Remux a compatible video into WebM without re-encoding. Incompatible
    /// codec/container pairs are rejected.
    Webm,
    /// Remux a compatible video into a QuickTime MOV container, re-encoding
    /// streams the container cannot hold.
    Mov,
    /// Encode a video into an AVI container (MPEG-4 Part 2 video, MP3 audio).
    Avi,
    /// Remux or encode a video into a Matroska container.
    Mkv,
    Zip,
    Tar,
    TarGz,
    Gzip,
    /// The same ZIP container as [`Self::Zip`] written with the `.cbz`
    /// extension every comic reader opens, so a CBR or CB7 can be re-packed
    /// into a CBZ.
    Cbz,
    /// 7z archive written with LZMA2 compression.
    SevenZip,
    /// A TAR archive compressed with bzip2, written as `.bz2`.
    Bz2,
    /// A TAR archive compressed with XZ, written as `.xz`.
    Xz,
    Ttf,
    Otf,
    Woff,
    Woff2,
    /// Scalable Vector Graphics. The route is chosen by the input kind: a
    /// raster is traced, a PDF page is written as vector geometry, and a font
    /// becomes the web handler's glyph specimen.
    Svg,
    /// The same SVG document gzip-compressed, as `.svgz`.
    Svgz,
    /// Write the document as an EPUB 3 ebook, one content document per chapter,
    /// with a navigation document and an NCX.
    Epub,
    /// Write the document as a classic MOBI 6 ebook (PalmDOC-compressed HTML
    /// with embedded image records and EXTH metadata).
    Mobi,
    /// Write the document as a Kindle Format 8 (AZW3) ebook.
    Azw3,
    /// Write the document as one self-contained HTML file.
    Html,
    /// Write the document as CommonMark.
    Markdown,
    /// Animated PNG: every frame, delay and loop count, written as an APNG.
    Apng,
    /// JPEG XL image.
    Jxl,
    /// AVIF image, still or animated.
    Avif,
    /// GIF87a: a still GIF with no extensions.
    Gif87,
    /// JPEG Network Graphics.
    Jng,
    /// DirectDraw Surface texture, written as uncompressed BGRA8.
    Dds,
    /// Photoshop PSD image, written as a flat raw RGB or RGBA document.
    Psd,
    /// Apple icon image, written as a set of PNG chunks.
    Icns,
    /// Windows cursor, written as an ICO with a zero hotspot.
    Cur,
    /// A PDF written as a Word document with one SVG page image per page.
    Docx,
    /// A PDF written as a PowerPoint presentation with one PNG page per slide.
    Pptx,
    /// An Excel workbook written from tabular data or office tables.
    Xlsx,
    /// Adobe Illustrator file written as PDF-compatible AI.
    Ai,
    /// Encapsulated PostScript with a raster RGB image.
    Eps,
    /// PostScript document with a raster RGB image.
    Ps,
    /// Encapsulated PostScript Interchange with a raster RGB image and preview.
    Epi,
    /// PCL 5e raster graphics.
    Pcl,
    /// ImageMagick pixel cache header; the pixels live in a companion `.cache`.
    Mpc,
    /// LaTeX source document.
    Latex,
    /// Rich Text Format document.
    Rtf,
    /// BBCode markup.
    Bbcode,
    /// roff man page.
    Man,
    /// AsciiDoc document.
    AsciiDoc,
    /// ANSI terminal text.
    Ansi,
    /// BibTeX bibliography.
    Bibtex,
    /// Djot markup.
    Djot,
    /// DokuWiki markup.
    DokuWiki,
    /// FictionBook2 ebook.
    Fb2,
    /// Flat OpenDocument text.
    Fodt,
    /// Haddock markup.
    Haddock,
    /// InDesign ICML.
    Icml,
    /// Jupyter notebook.
    Ipynb,
    /// Jira wiki markup.
    Jira,
    /// Markua markup.
    Markua,
    /// MathML document, written as HTML with MathML math like the site.
    Mathml,
    /// roff ms document.
    Ms,
    /// Muse markup.
    Muse,
    /// OpenDocument text.
    Odt,
    /// OPML outline.
    Opml,
    /// Org mode document.
    Org,
    /// reStructuredText.
    Rst,
    /// txt2tags.
    T2t,
    /// Texinfo.
    Texi,
    /// Textile markup.
    Textile,
    /// Typst document.
    Typst,
    /// MediaWiki markup.
    Wiki,
    /// XWiki markup.
    Xwiki,
    /// ZimWiki markup.
    Zimwiki,
    /// JSON5 data.
    Json5,
    /// JSON with comments.
    Jsonc,
    /// Initialization file.
    Ini,
    /// JSON Lines.
    Jsonl,
    /// Binary JSON.
    Bson,
    /// Token-Oriented Object Notation.
    Toon,
    /// Protobuf binary format.
    Pbf,
    /// Minecraft language localisation file.
    Lang,
    /// CSS stylesheet.
    Css,
    /// SQLite database.
    Sqlite,
    /// Windows batch script.
    Bat,
    /// C source file.
    C,
    /// C++ source file.
    Cpp,
    /// C# source file.
    Cs,
    /// Go source file.
    Go,
    /// JavaScript source file.
    Js,
    /// Python script.
    Py,
    /// Rust source file.
    Rs,
    /// Shell script.
    Sh,
    /// Assembly source file, compiled from C or C++ or passed through.
    Asm,
    /// Windows Media Video (ASF container, MS-MPEG4 v3 + WMA2).
    Wmv,
    /// Flash Video (Sorenson Spark + MP3).
    Flv,
    /// MPEG-1 program stream (MPEG-1 video + MP2).
    Mpg,
    /// MPEG transport stream (MPEG-2 video + MP2).
    Ts,
    /// Ogg video (Theora + Vorbis).
    Ogv,
    /// 3GPP multimedia container (H.263 + AAC).
    ThreeGp,
    /// 3GPP2 multimedia container (H.263 + AAC).
    ThreeG2,
    /// Raw HEVC bitstream (H.265).
    Hevc,
    /// Raw H.264 bitstream.
    H264,
    /// Raw MPEG-4 Part 2 video.
    M4v,
    /// MPEG-2 program stream (VOB).
    Vob,
    /// MXF container (MPEG-2 video + PCM).
    Mxf,
    /// ASF container (MS-MPEG4 v3 + WMA2).
    Asf,
    /// Windows Television container (MPEG-2 video + AC-3).
    Wtv,
    /// F4V container (H.264 + AAC).
    F4v,
    /// DV video (DV video + PCM).
    Dv,
    /// Raw Motion JPEG video.
    Mjpg,
    /// Raw MPEG-2 video.
    Mpeg2Video,
    /// Raw VC-1 video.
    Vc1,
    /// Raw VVC video.
    Vvc,
    /// Raw AVS2 video.
    Avs2,
    /// Raw AVS3 video.
    Avs3,
    /// Raw CAVS video.
    CavsVideo,
    /// Raw Dirac video.
    Dirac,
    /// Raw DNxHD video.
    Dnxhd,
    /// Raw EVC video.
    Evc,
    /// Raw H.261 video.
    H261,
    /// Raw H.263 video.
    H263,
    /// NUT container (MPEG-4 Part 2 + Vorbis).
    Nut,
    /// RealMedia container (RealVideo 1.0 + AC-3).
    Rm,
    /// id RoQ video.
    Roq,
    /// SWF video (Sorenson Spark + MP3).
    Swf,
    /// Raw YUV4MPEG2 video.
    Yuv4MpegPipe,
    /// GXF container (MPEG-2 video + PCM).
    Gxf,
    /// MXF D-10 container (MPEG-2 video + PCM).
    MxfD10,
    /// AMV video.
    Amv,
    /// One of the remaining real FFmpeg output formats from the site's
    /// FFmpeg handler; the spec table names the muxer and codec arguments.
    Ffmpeg(FfmpegFormat),
    Exr,
    Jp2,
    J2k,
    J2c,
    Jpc,
    Jpm,
    Jpt,
    Jps,
    Pcx,
    Xpm,
    Xbm,
    Wbmp,
    Vst,
    Sgi,
    Sf3,
    Rgb,
    Ras,
    Ptif,
    Psb,
    Pfm,
    Pdb,
    Pct,
    G3,
    Group4,
    Dpx,
    Aseprite,
    Ase,
    Fits,
    Ani,
    Pnm,
    /// Portable arbitrary map in CMYK (MuPDF's PKM).
    Pkm,
    /// Minecraft Bedrock archive.
    Brarchive,
    /// Comic book archive in a TAR container.
    Cbt,
    /// Comic book archive in a 7z container.
    Cb7,
    /// Windows Imaging Format archive.
    Wim,
    /// Raw RGBA samples.
    Rgba,
    /// Aperture Picture Format.
    Apf,
    /// Over The Air bitmap.
    Otb,
    /// Minecraft Named Binary Tag.
    Nbt,
    /// Minecraft String Named Binary Tag.
    Snbt,
    /// Minecraft classic schematic.
    Schematic,
    /// Sponge schematic.
    Schem,
    /// Litematica schematic.
    Litematic,
    /// Minecraft map file.
    Mcmap,
    /// MIDI.
    Mid,
    /// Nokia ringtone text.
    Rtttl,
    /// GRUB init tune.
    Grub,
    /// Portable Game Notation.
    Pgn,
    /// Forsyth-Edwards Notation.
    Fen,
    /// WebAssembly binary.
    Wasm,
    /// WebAssembly text.
    Wat,
    /// Geometry Dash level.
    Gmd,
    /// Geometry Dash level archive.
    Gmd2,
    /// Geometry Dash compressed level.
    Gdlvl,
    /// Doom WAD archive.
    Wad,
    /// Infinite Craft save.
    Ic,
    /// ULTRAKILL CyberGrind pattern.
    Cgp,
    /// iCalendar file.
    Ics,
    /// Quite OK Audio.
    Qoa,
    /// Stereolithography triangle mesh.
    Stl,
    /// Wavefront OBJ mesh.
    Obj,
    /// Binary glTF 2.0 scene.
    Glb,
    /// Polygon File Format mesh.
    Ply,
    /// Editable Celaria map.
    Ecmap,
    /// Opus Magnum puzzle.
    Puzzle,
    /// Opus Magnum molecule.
    Molecule,
    /// Flo audio.
    Flo,
    /// Scratch 3 project archive.
    Sb3,
    /// Windows executable wrapping a batch script.
    Exe,
    /// Linux executable wrapping a shell script.
    Elf,
    /// LZH/LHA archive.
    Lzh,
    /// Master Boot Record partition table.
    Mbr,
    /// GUID Partition Table.
    Gpt,
    /// Microsoft Virtual Hard Disk.
    Vhd,
    /// Hyper-V Virtual Hard Disk v2.
    Vhdx,
    /// VMware Virtual Machine Disk.
    Vmdk,
    /// VirtualBox Virtual Disk Image.
    Vdi,
    /// QEMU Copy-On-Write v2 disk image.
    Qcow,
    /// Apple Disk Image (UDIF).
    Dmg,
    /// BRUH image.
    Bruh,
    /// GoldSrc texture (Half-Life, Counter-Strike 1.6).
    GoldSrcBmp,
    /// JSON Shareable Playlist Format.
    Jspf,
    /// PuTTY private key.
    Ppk,
}

impl OutputFormat {
    pub const ALL: [Self; 341] = [
        Self::Png,
        Self::Jpeg,
        Self::Webp,
        Self::Gif,
        Self::Bmp,
        Self::Tiff,
        Self::Ico,
        Self::Ppm,
        Self::Pbm,
        Self::Pgm,
        Self::Pam,
        Self::Tga,
        Self::Qoi,
        Self::Hdr,
        Self::Farbfeld,
        Self::Pdf,
        Self::Pclm,
        Self::Pwg,
        Self::Text,
        Self::TextUtf8NoBom,
        Self::TextUtf8Bom,
        Self::TextUtf16Le,
        Self::TextUtf16Be,
        Self::TextUtf32Le,
        Self::TextUtf32Be,
        Self::TextUtf1,
        Self::TextUtf7,
        Self::TextUtf8Mod,
        Self::TextUtfEBCDIC,
        Self::Csv,
        Self::Json,
        Self::Xml,
        Self::Yaml,
        Self::Toml,
        Self::Wav,
        Self::Flac,
        Self::Aiff,
        Self::Au,
        Self::Opus,
        Self::Mp3,
        Self::Ogg,
        Self::M4a,
        Self::Aac,
        Self::Ac3,
        Self::Mp4,
        Self::Webm,
        Self::Mov,
        Self::Avi,
        Self::Mkv,
        Self::Zip,
        Self::Tar,
        Self::TarGz,
        Self::Gzip,
        Self::Cbz,
        Self::SevenZip,
        Self::Bz2,
        Self::Xz,
        Self::Ttf,
        Self::Otf,
        Self::Woff,
        Self::Woff2,
        Self::Svg,
        Self::Svgz,
        Self::Epub,
        Self::Mobi,
        Self::Azw3,
        Self::Html,
        Self::Markdown,
        Self::Apng,
        Self::Jxl,
        Self::Avif,
        Self::Gif87,
        Self::Jng,
        Self::Dds,
        Self::Psd,
        Self::Icns,
        Self::Cur,
        Self::Docx,
        Self::Pptx,
        Self::Xlsx,
        Self::Ai,
        Self::Eps,
        Self::Ps,
        Self::Epi,
        Self::Pcl,
        Self::Mpc,
        Self::Latex,
        Self::Rtf,
        Self::Bbcode,
        Self::Man,
        Self::AsciiDoc,
        Self::Ansi,
        Self::Bibtex,
        Self::Djot,
        Self::DokuWiki,
        Self::Fb2,
        Self::Fodt,
        Self::Haddock,
        Self::Icml,
        Self::Ipynb,
        Self::Jira,
        Self::Markua,
        Self::Mathml,
        Self::Ms,
        Self::Muse,
        Self::Odt,
        Self::Opml,
        Self::Org,
        Self::Rst,
        Self::T2t,
        Self::Texi,
        Self::Textile,
        Self::Typst,
        Self::Wiki,
        Self::Xwiki,
        Self::Zimwiki,
        Self::Json5,
        Self::Jsonc,
        Self::Ini,
        Self::Jsonl,
        Self::Bson,
        Self::Toon,
        Self::Pbf,
        Self::Lang,
        Self::Css,
        Self::Sqlite,
        Self::Bat,
        Self::C,
        Self::Cpp,
        Self::Cs,
        Self::Go,
        Self::Js,
        Self::Py,
        Self::Rs,
        Self::Sh,
        Self::Wmv,
        Self::Flv,
        Self::Mpg,
        Self::Ts,
        Self::Ogv,
        Self::ThreeGp,
        Self::ThreeG2,
        Self::Hevc,
        Self::H264,
        Self::M4v,
        Self::Vob,
        Self::Mxf,
        Self::Asf,
        Self::Wtv,
        Self::F4v,
        Self::Dv,
        Self::Mjpg,
        Self::Mpeg2Video,
        Self::Vc1,
        Self::Vvc,
        Self::Avs2,
        Self::Avs3,
        Self::CavsVideo,
        Self::Dirac,
        Self::Dnxhd,
        Self::Evc,
        Self::H261,
        Self::H263,
        Self::Nut,
        Self::Rm,
        Self::Roq,
        Self::Swf,
        Self::Yuv4MpegPipe,
        Self::Gxf,
        Self::MxfD10,
        Self::Amv,
        Self::Ffmpeg(FfmpegFormat::A64),
        Self::Ffmpeg(FfmpegFormat::Ac4),
        Self::Ffmpeg(FfmpegFormat::Adx),
        Self::Ffmpeg(FfmpegFormat::Aea),
        Self::Ffmpeg(FfmpegFormat::Alaw),
        Self::Ffmpeg(FfmpegFormat::Alp),
        Self::Ffmpeg(FfmpegFormat::Amr),
        Self::Ffmpeg(FfmpegFormat::Apm),
        Self::Ffmpeg(FfmpegFormat::Aptx),
        Self::Ffmpeg(FfmpegFormat::AptxHd),
        Self::Ffmpeg(FfmpegFormat::Apv),
        Self::Ffmpeg(FfmpegFormat::ArgoAsf),
        Self::Ffmpeg(FfmpegFormat::ArgoCvg),
        Self::Ffmpeg(FfmpegFormat::Ast),
        Self::Ffmpeg(FfmpegFormat::Avm2),
        Self::Ffmpeg(FfmpegFormat::Bit),
        Self::Ffmpeg(FfmpegFormat::Caf),
        Self::Ffmpeg(FfmpegFormat::Codec2),
        Self::Ffmpeg(FfmpegFormat::Codec2Raw),
        Self::Ffmpeg(FfmpegFormat::Daud),
        Self::Ffmpeg(FfmpegFormat::Dfpwm),
        Self::Ffmpeg(FfmpegFormat::Dts),
        Self::Ffmpeg(FfmpegFormat::Eac3),
        Self::Ffmpeg(FfmpegFormat::F32be),
        Self::Ffmpeg(FfmpegFormat::F32le),
        Self::Ffmpeg(FfmpegFormat::F64be),
        Self::Ffmpeg(FfmpegFormat::F64le),
        Self::Ffmpeg(FfmpegFormat::FilmCpk),
        Self::Ffmpeg(FfmpegFormat::Filmstrip),
        Self::Ffmpeg(FfmpegFormat::Fits),
        Self::Ffmpeg(FfmpegFormat::G722),
        Self::Ffmpeg(FfmpegFormat::G726),
        Self::Ffmpeg(FfmpegFormat::G726le),
        Self::Ffmpeg(FfmpegFormat::Gsm),
        Self::Ffmpeg(FfmpegFormat::Iamf),
        Self::Ffmpeg(FfmpegFormat::Ircam),
        Self::Ffmpeg(FfmpegFormat::Ismv),
        Self::Ffmpeg(FfmpegFormat::Ivf),
        Self::Ffmpeg(FfmpegFormat::Kvag),
        Self::Ffmpeg(FfmpegFormat::Latm),
        Self::Ffmpeg(FfmpegFormat::Lbc),
        Self::Ffmpeg(FfmpegFormat::Lc3),
        Self::Ffmpeg(FfmpegFormat::Lrc),
        Self::Ffmpeg(FfmpegFormat::Mcc),
        Self::Ffmpeg(FfmpegFormat::Mlp),
        Self::Ffmpeg(FfmpegFormat::Mmf),
        Self::Ffmpeg(FfmpegFormat::Mp2),
        Self::Ffmpeg(FfmpegFormat::Mulaw),
        Self::Ffmpeg(FfmpegFormat::Obu),
        Self::Ffmpeg(FfmpegFormat::Oga),
        Self::Ffmpeg(FfmpegFormat::Oma),
        Self::Ffmpeg(FfmpegFormat::Pdv),
        Self::Ffmpeg(FfmpegFormat::Psp),
        Self::Ffmpeg(FfmpegFormat::Qta),
        Self::Ffmpeg(FfmpegFormat::Rawvideo),
        Self::Ffmpeg(FfmpegFormat::Rcwt),
        Self::Ffmpeg(FfmpegFormat::Rso),
        Self::Ffmpeg(FfmpegFormat::S16be),
        Self::Ffmpeg(FfmpegFormat::S16le),
        Self::Ffmpeg(FfmpegFormat::S24be),
        Self::Ffmpeg(FfmpegFormat::S24le),
        Self::Ffmpeg(FfmpegFormat::S32be),
        Self::Ffmpeg(FfmpegFormat::S32le),
        Self::Ffmpeg(FfmpegFormat::S8),
        Self::Ffmpeg(FfmpegFormat::Sbc),
        Self::Ffmpeg(FfmpegFormat::Scc),
        Self::Ffmpeg(FfmpegFormat::Smjpeg),
        Self::Ffmpeg(FfmpegFormat::Sox),
        Self::Ffmpeg(FfmpegFormat::Spdif),
        Self::Ffmpeg(FfmpegFormat::Spx),
        Self::Ffmpeg(FfmpegFormat::Tco),
        Self::Ffmpeg(FfmpegFormat::Truehd),
        Self::Ffmpeg(FfmpegFormat::Tta),
        Self::Ffmpeg(FfmpegFormat::U16be),
        Self::Ffmpeg(FfmpegFormat::U16le),
        Self::Ffmpeg(FfmpegFormat::U24be),
        Self::Ffmpeg(FfmpegFormat::U24le),
        Self::Ffmpeg(FfmpegFormat::U32be),
        Self::Ffmpeg(FfmpegFormat::U32le),
        Self::Ffmpeg(FfmpegFormat::U8),
        Self::Ffmpeg(FfmpegFormat::Vc1test),
        Self::Ffmpeg(FfmpegFormat::Vidc),
        Self::Ffmpeg(FfmpegFormat::Voc),
        Self::Ffmpeg(FfmpegFormat::W64),
        Self::Ffmpeg(FfmpegFormat::Wsaud),
        Self::Ffmpeg(FfmpegFormat::Wv),
        Self::Exr,
        Self::Jp2,
        Self::J2k,
        Self::J2c,
        Self::Jpc,
        Self::Jpm,
        Self::Jpt,
        Self::Jps,
        Self::Pcx,
        Self::Xpm,
        Self::Xbm,
        Self::Wbmp,
        Self::Vst,
        Self::Sgi,
        Self::Sf3,
        Self::Rgb,
        Self::Ras,
        Self::Ptif,
        Self::Psb,
        Self::Pfm,
        Self::Pdb,
        Self::Pct,
        Self::G3,
        Self::Group4,
        Self::Dpx,
        Self::Aseprite,
        Self::Ase,
        Self::Fits,
        Self::Ani,
        Self::Pnm,
        Self::Pkm,
        Self::Brarchive,
        Self::Cbt,
        Self::Cb7,
        Self::Wim,
        Self::Rgba,
        Self::Apf,
        Self::Otb,
        Self::Nbt,
        Self::Snbt,
        Self::Schematic,
        Self::Schem,
        Self::Litematic,
        Self::Mcmap,
        Self::Mid,
        Self::Rtttl,
        Self::Grub,
        Self::Pgn,
        Self::Fen,
        Self::Wasm,
        Self::Wat,
        Self::Gmd,
        Self::Gmd2,
        Self::Gdlvl,
        Self::Wad,
        Self::Ic,
        Self::Cgp,
        Self::Ics,
        Self::Qoa,
        Self::Stl,
        Self::Obj,
        Self::Glb,
        Self::Ply,
        Self::Ecmap,
        Self::Puzzle,
        Self::Molecule,
        Self::Flo,
        Self::Sb3,
        Self::Exe,
        Self::Elf,
        Self::Lzh,
        Self::Asm,
        Self::Mbr,
        Self::Gpt,
        Self::Vhd,
        Self::Vhdx,
        Self::Vmdk,
        Self::Vdi,
        Self::Qcow,
        Self::Dmg,
        Self::Bruh,
        Self::GoldSrcBmp,
        Self::Jspf,
        Self::Ppk,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "Portable Network Graphics",
            Self::Jpeg => "Joint Photographic Experts Group JFIF",
            Self::Webp => "WebP",
            Self::Gif => "CompuServe Graphics Interchange Format (GIF)",
            Self::Bmp => "Microsoft Windows bitmap image",
            Self::Tiff => "Tagged Image File Format",
            Self::Ico => "Microsoft Windows ICO",
            Self::Ppm => "Portable pixmap format (color)",
            Self::Pbm => "Portable bitmap format (black and white)",
            Self::Pgm => "Portable graymap format (gray scale)",
            Self::Pam => "Common 2-dimensional bitmap format",
            Self::Tga => "Truevision Targa image",
            Self::Qoi => "Quite OK Image",
            Self::Hdr => "Radiance HDR image",
            Self::Farbfeld => "Farbfeld image",
            Self::Pdf => "Portable Document Format",
            Self::Pclm => "PCLm raster",
            Self::Pwg => "PWG raster",
            Self::Text => "Plain Text",
            Self::TextUtf8NoBom => "Plain Text (UTF-8 without BOM)",
            Self::TextUtf8Bom => "Plain Text (UTF-8 with BOM)",
            Self::TextUtf16Le => "Plain Text (UTF-16 LE)",
            Self::TextUtf16Be => "Plain Text (UTF-16 BE)",
            Self::TextUtf32Le => "Plain Text (UTF-32 LE)",
            Self::TextUtf32Be => "Plain Text (UTF-32 BE)",
            Self::TextUtf1 => "Plain Text (UTF-1)",
            Self::TextUtf7 => "Plain Text (UTF-7)",
            Self::TextUtf8Mod => "Plain Text (UTF-8-Mod)",
            Self::TextUtfEBCDIC => "Plain Text (UTF-EBCDIC)",
            Self::Csv => "Comma Separated Values",
            Self::Json => "JavaScript Object Notation",
            Self::Xml => "Extensible Markup Language",
            Self::Yaml => "YAML Ain't Markup Language",
            Self::Toml => "Tom's Obvious, Minimal Language",
            Self::Wav => "Waveform Audio File Format",
            Self::Flac => "Free Lossless Audio Codec",
            Self::Aiff => "Audio IFF",
            Self::Au => "Sun AU",
            Self::Opus => "Ogg Opus",
            Self::Mp3 => "MP3 Audio",
            Self::Ogg => "Ogg Audio",
            Self::M4a => "MPEG-4 Audio",
            Self::Aac => "raw ADTS AAC (Advanced Audio Coding)",
            Self::Ac3 => "raw AC-3",
            Self::Mp4 => "MPEG-4 Part 14",
            Self::Webm => "Matroska / WebM / webm",
            Self::Mov => "QuickTime / MOV",
            Self::Avi => "AVI (Audio Video Interleaved)",
            Self::Mkv => "Matroska / WebM",
            Self::Zip => "ZIP Archive",
            Self::Tar => "Tape Archive",
            Self::TarGz => "gzip compressed tar archive",
            Self::Gzip => "GZIP compressed file",
            Self::Cbz => "Comic Book Archive (ZIP)",
            Self::Ttf => "TrueType Font",
            Self::Otf => "OpenType Font",
            Self::Woff => "Web Open Font Format",
            Self::Woff2 => "Web Open Font Format 2.0",
            Self::Svg => "Scalable Vector Graphics",
            Self::Svgz => "Compressed Scalable Vector Graphics",
            Self::Epub => "Electronic Publication",
            Self::Mobi => "Mobipocket e-book",
            Self::Azw3 => "Amazon Kindle Format 8",
            Self::Html => "Hypertext Markup Language",
            Self::Markdown => "Markdown Document",
            Self::Apng => "Animated Portable Network Graphics",
            Self::Jxl => "JPEG XL (ISO/IEC 18181)",
            Self::Avif => "AV1 Image File Format",
            Self::Gif87 => "CompuServe Graphics Interchange Format (GIF)",
            Self::Jng => "JPEG Network Graphics",
            Self::Dds => "Microsoft DirectDraw Surface",
            Self::Psd => "Adobe Photoshop bitmap",
            Self::Icns => "Apple Icon Image",
            Self::Cur => "Microsoft Windows CUR",
            Self::Docx => "WordprocessingML Document",
            Self::Pptx => "PresentationML Presentation",
            Self::Xlsx => "SpreadsheetML Workbook",
            Self::Ai => "Adobe Illustrator CS2",
            Self::SevenZip => "7z archive",
            Self::Bz2 => "Bzip2-compressed TAR archive",
            Self::Xz => "XZ-compressed TAR archive",
            Self::Eps => "Encapsulated PostScript",
            Self::Ps => "PostScript",
            Self::Epi => "Encapsulated PostScript Interchange format",
            Self::Pcl => "Printer Control Language",
            Self::Mpc => "Magick Pixel Cache image format",
            Self::Latex => "LaTeX",
            Self::Rtf => "Rich Text Format",
            Self::Bbcode => "BBCode",
            Self::Man => "roff man page",
            Self::AsciiDoc => "AsciiDoc document",
            Self::Ansi => "ANSI terminal text",
            Self::Bibtex => "BibTeX bibliography",
            Self::Djot => "Djot markup",
            Self::DokuWiki => "DokuWiki markup",
            Self::Fb2 => "FictionBook2 ebook",
            Self::Fodt => "Flat OpenDocument text",
            Self::Haddock => "Haddock markup",
            Self::Icml => "InDesign ICML",
            Self::Ipynb => "Jupyter notebook",
            Self::Jira => "Jira wiki markup",
            Self::Markua => "Markua markup",
            Self::Mathml => "MathML document",
            Self::Ms => "roff ms document",
            Self::Muse => "Muse markup",
            Self::Odt => "OpenDocument text",
            Self::Opml => "OPML outline",
            Self::Org => "Org mode document",
            Self::Rst => "reStructuredText",
            Self::T2t => "txt2tags",
            Self::Texi => "Texinfo",
            Self::Textile => "Textile markup",
            Self::Typst => "Typst document",
            Self::Wiki => "MediaWiki markup",
            Self::Xwiki => "XWiki markup",
            Self::Zimwiki => "ZimWiki markup",
            Self::Json5 => "JSON5",
            Self::Jsonc => "JSON Comments",
            Self::Ini => "Initialization file",
            Self::Jsonl => "JSON Lines",
            Self::Bson => "Binary JSON",
            Self::Toon => "Token-Oriented Object Notation",
            Self::Pbf => "Protobuf Binary Format",
            Self::Lang => "Minecraft Language Localization File",
            Self::Css => "CSS Stylesheet",
            Self::Sqlite => "SQLite3",
            Self::Bat => "Windows Batch file",
            Self::C => "C Source File",
            Self::Cpp => "C++ Source File",
            Self::Cs => "C# Source File",
            Self::Go => "Go Source File",
            Self::Js => "Javascript Source File",
            Self::Py => "Python Script",
            Self::Rs => "Rust Source File",
            Self::Sh => "Shell Script",
            Self::Asm => "Assembly Source File",
            Self::Wmv => "Windows Media Video",
            Self::Flv => "FLV (Flash Video)",
            Self::Mpg => "MPEG-1 Systems / MPEG program stream",
            Self::Ts => "MPEG-TS (MPEG-2 Transport Stream)",
            Self::Ogv => "Ogg Video",
            Self::ThreeGp => "3GPP Multimedia Container",
            Self::ThreeG2 => "3GPP2 Multimedia Container",
            Self::Hevc => "raw HEVC video",
            Self::H264 => "raw H.264 video",
            Self::M4v => "raw MPEG-4 video",
            Self::Vob => "MPEG-2 PS (VOB)",
            Self::Mxf => "MXF (Material eXchange Format)",
            Self::Asf => "Windows Media Video (WMV)",
            Self::Wtv => "Windows Television (WTV)",
            Self::F4v => "F4V Adobe Flash Video",
            Self::Dv => "DV (Digital Video)",
            Self::Mjpg => "raw MJPEG video",
            Self::Mpeg2Video => "raw MPEG-2 video",
            Self::Vc1 => "raw VC-1 video",
            Self::Vvc => "raw H.266/VVC video",
            Self::Avs2 => "raw AVS2-P2/IEEE1857.4 video",
            Self::Avs3 => "AVS3-P2/IEEE1857.10",
            Self::CavsVideo => "raw Chinese AVS (Audio Video Standard) video",
            Self::Dirac => "raw Dirac",
            Self::Dnxhd => "raw DNxHD (SMPTE VC-3)",
            Self::Evc => "raw EVC video",
            Self::H261 => "raw H.261",
            Self::H263 => "raw H.263",
            Self::Nut => "NUT",
            Self::Rm => "RealMedia",
            Self::Roq => "raw id RoQ",
            Self::Swf => "SWF (ShockWave Flash)",
            Self::Yuv4MpegPipe => "YUV4MPEG pipe",
            Self::Gxf => "GXF (General eXchange Format)",
            Self::MxfD10 => "MXF (Material eXchange Format) D-10 Mapping",
            Self::Amv => "AMV",
            Self::Ffmpeg(format) => format.spec().label,
            Self::Exr => "High Dynamic-range (HDR)",
            Self::Jp2 => "JPEG-2000 File Format Syntax",
            Self::J2k => "JPEG-2000 Code Stream Syntax",
            Self::J2c => "JPEG-2000 Code Stream Syntax",
            Self::Jpc => "JPEG-2000 Code Stream Syntax",
            Self::Jpm => "JPEG-2000 File Format Syntax",
            Self::Jpt => "JPEG-2000 File Format Syntax",
            Self::Jps => "Joint Photographic Experts Group JFIF",
            Self::Pcx => "ZSoft IBM PC Paintbrush",
            Self::Xpm => "X Windows system pixmap (color)",
            Self::Xbm => "X Windows system bitmap (black and white)",
            Self::Wbmp => "Wireless Bitmap (level 0) image",
            Self::Vst => "Microsoft Visio Template",
            Self::Sgi => "Irix RGB image",
            Self::Sf3 => "Simple File Format Family Images",
            Self::Rgb => "Raw red, green, and blue samples",
            Self::Ras => "SUN Rasterfile",
            Self::Ptif => "Pyramid encoded TIFF",
            Self::Psb => "Adobe Large Document Format",
            Self::Pfm => "Portable float format",
            Self::Pdb => "Palm Database ImageViewer Format",
            Self::Pct => "Apple Macintosh QuickDraw/PICT",
            Self::G3 => "Group 3 FAX",
            Self::Group4 => "Raw CCITT Group4",
            Self::Dpx => "SMPTE 268M-2003 (DPX 2.0)",
            Self::Aseprite => "Aseprite Sprite Format",
            Self::Ase => "Aseprite Sprite Format",
            Self::Fits => "Flexible Image Transport System",
            Self::Ani => "Microsoft Windows ANI",
            Self::Pnm => "Portable anymap",
            Self::Pkm => "Portable arbitrary map (CMYK)",
            Self::Brarchive => "Minecraft Bedrock archive",
            Self::Cbt => "Comic book archive (CBT)",
            Self::Cb7 => "Comic book archive (CB7)",
            Self::Wim => "WIM archive",
            Self::Rgba => "Raw RGBA image",
            Self::Apf => "Aperture Picture Format",
            Self::Otb => "Over The Air bitmap",
            Self::Nbt => "Minecraft NBT",
            Self::Snbt => "Minecraft SNBT",
            Self::Schematic => "Minecraft schematic",
            Self::Schem => "Sponge schematic",
            Self::Litematic => "Litematica schematic",
            Self::Mcmap => "Minecraft map",
            Self::Mid => "MIDI",
            Self::Rtttl => "RTTTL ringtone",
            Self::Grub => "GRUB init tune",
            Self::Pgn => "Portable Game Notation",
            Self::Fen => "Forsyth-Edwards Notation",
            Self::Wasm => "WebAssembly binary",
            Self::Wat => "WebAssembly text",
            Self::Gmd => "Geometry Dash level",
            Self::Gmd2 => "Geometry Dash level archive",
            Self::Gdlvl => "Geometry Dash compressed level",
            Self::Wad => "Doom WAD archive",
            Self::Ic => "Infinite Craft save",
            Self::Cgp => "ULTRAKILL CyberGrind pattern",
            Self::Ics => "iCalendar file",
            Self::Qoa => "Quite OK Audio",
            Self::Stl => "Stereolithography",
            Self::Obj => "Wavefront OBJ",
            Self::Glb => "GL Transmission Format Binary",
            Self::Ply => "Polygon File Format",
            Self::Ecmap => "Editable Celaria Map",
            Self::Puzzle => "Opus Magnum puzzle",
            Self::Molecule => "Opus Magnum molecule",
            Self::Flo => "Flo Audio",
            Self::Sb3 => "Scratch 3 Project",
            Self::Exe => "x86-64 Windows Portable Executable",
            Self::Elf => "x86-64 Linux Executable and Linkable Format",
            Self::Lzh => "LZH/LHA Archive",
            Self::Mbr => "Master Boot Record",
            Self::Gpt => "GUID Partition Table",
            Self::Vhd => "Virtual Hard Disk",
            Self::Vhdx => "Hyper-V Virtual Hard Disk v2",
            Self::Vmdk => "VMware Virtual Machine Disk",
            Self::Vdi => "VirtualBox Virtual Disk Image",
            Self::Qcow => "QEMU QCOW2 Disk Image",
            Self::Dmg => "Apple Disk Image",
            Self::Bruh => "BRUH Image",
            Self::GoldSrcBmp => "GoldSrc texture (Half-Life, Counter-Strike 1.6)",
            Self::Jspf => "JSON Shareable Playlist Format",
            Self::Ppk => "PuTTY private key",
        }
    }

    /// Whether this target is an image format. JXL is encoded by its own
    /// module rather than `image`, so it is not in [`Self::image_format`] but
    /// is still an image target.
    pub fn is_image_target(self) -> bool {
        self.image_format().is_some()
            || matches!(
                self,
                Self::Jxl
                    | Self::Avif
                    | Self::Gif87
                    | Self::Jng
                    | Self::Dds
                    | Self::Psd
                    | Self::Icns
                    | Self::Cur
                    | Self::Eps
                    | Self::Ps
                    | Self::Epi
                    | Self::Pcl
                    | Self::Mpc
                    | Self::Exr
                    | Self::Jp2
                    | Self::J2k
                    | Self::J2c
                    | Self::Jpc
                    | Self::Jpm
                    | Self::Jpt
                    | Self::Jps
                    | Self::Pcx
                    | Self::Xpm
                    | Self::Xbm
                    | Self::Wbmp
                    | Self::Vst
                    | Self::Sgi
                    | Self::Sf3
                    | Self::Rgb
                    | Self::Ras
                    | Self::Ptif
                    | Self::Psb
                    | Self::Pfm
                    | Self::Pdb
                    | Self::Pct
                    | Self::G3
                    | Self::Group4
                    | Self::Dpx
                    | Self::Aseprite
                    | Self::Ase
                    | Self::Fits
                    | Self::Ani
                    | Self::Pnm
                    | Self::Pkm
                    | Self::Rgba
                    | Self::Apf
                    | Self::Otb
                    | Self::Bruh
                    | Self::GoldSrcBmp
            )
            || matches!(self, Self::Ffmpeg(format) if format.spec().kind == FfmpegKind::Image)
    }

    pub(crate) fn image_format(self) -> Option<image::ImageFormat> {
        match self {
            Self::Png | Self::Apng => Some(image::ImageFormat::Png),
            Self::Jpeg => Some(image::ImageFormat::Jpeg),
            Self::Webp => Some(image::ImageFormat::WebP),
            Self::Gif => Some(image::ImageFormat::Gif),
            Self::Bmp => Some(image::ImageFormat::Bmp),
            Self::Tiff => Some(image::ImageFormat::Tiff),
            Self::Ico => Some(image::ImageFormat::Ico),
            Self::Ppm | Self::Pbm | Self::Pgm | Self::Pam | Self::Pnm => {
                Some(image::ImageFormat::Pnm)
            }
            Self::Tga => Some(image::ImageFormat::Tga),
            Self::Qoi => Some(image::ImageFormat::Qoi),
            Self::Hdr => Some(image::ImageFormat::Hdr),
            Self::Farbfeld => Some(image::ImageFormat::Farbfeld),
            _ => None,
        }
    }

    /// Whether this target is a font container. SVG is not a font target: it
    /// is one format whose route depends on the input kind, and a font input
    /// reaches the specimen through that route.
    pub fn is_font_target(self) -> bool {
        matches!(self, Self::Ttf | Self::Otf | Self::Woff | Self::Woff2)
    }

    /// Whether this target is a 3D mesh format.
    pub fn is_model_target(self) -> bool {
        matches!(self, Self::Stl | Self::Obj | Self::Glb | Self::Ply)
    }

    /// Whether this target is an audio format.
    pub fn is_audio_target(self) -> bool {
        matches!(
            self,
            Self::Wav
                | Self::Flac
                | Self::Aiff
                | Self::Au
                | Self::Opus
                | Self::Mp3
                | Self::Ogg
                | Self::M4a
                | Self::Aac
                | Self::Ac3
                | Self::Flo
        ) || matches!(self, Self::Ffmpeg(format) if format.spec().kind == FfmpegKind::Audio)
    }

    /// Whether this target is a video container handled by the external
    /// ffmpeg stream-copy remux path.
    pub fn is_video_target(self) -> bool {
        matches!(
            self,
            Self::Mp4
                | Self::Webm
                | Self::Mov
                | Self::Avi
                | Self::Mkv
                | Self::Wmv
                | Self::Flv
                | Self::Mpg
                | Self::Ts
                | Self::Ogv
                | Self::ThreeGp
                | Self::ThreeG2
                | Self::Hevc
                | Self::H264
                | Self::M4v
                | Self::Vob
                | Self::Mxf
                | Self::Asf
                | Self::Wtv
                | Self::F4v
                | Self::Dv
                | Self::Mjpg
                | Self::Mpeg2Video
                | Self::Vc1
                | Self::Vvc
                | Self::Avs2
                | Self::Avs3
                | Self::CavsVideo
                | Self::Dirac
                | Self::Dnxhd
                | Self::Evc
                | Self::H261
                | Self::H263
                | Self::Nut
                | Self::Rm
                | Self::Roq
                | Self::Swf
                | Self::Yuv4MpegPipe
                | Self::Gxf
                | Self::MxfD10
                | Self::Amv
        ) || matches!(self, Self::Ffmpeg(format) if matches!(format.spec().kind, FfmpegKind::Video | FfmpegKind::Subtitle))
    }

    /// Whether this target needs transparency composited onto
    /// `ConversionOptions::image_background` instead of preserving alpha.
    pub fn uses_image_background(self) -> bool {
        matches!(
            self,
            Self::Jpeg
                | Self::Bmp
                | Self::Hdr
                | Self::Ppm
                | Self::Pbm
                | Self::Pgm
                | Self::Pdf
                | Self::Gif87
                | Self::Eps
                | Self::Ps
                | Self::Epi
                | Self::Pcl
                | Self::Pnm
                | Self::G3
                | Self::Group4
                | Self::Xbm
                | Self::Wbmp
                | Self::Pdb
                | Self::Pfm
                | Self::Fits
                | Self::Rgb
                | Self::Pct
                | Self::Pcx
                | Self::Jps
                | Self::Pkm
                | Self::Apf
                | Self::Otb
        )
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Ico => "ico",
            Self::Ppm => "ppm",
            Self::Pbm => "pbm",
            Self::Pgm => "pgm",
            Self::Pam => "pam",
            Self::Tga => "tga",
            Self::Qoi => "qoi",
            Self::Hdr => "hdr",
            Self::Farbfeld => "ff",
            Self::Pdf => "pdf",
            Self::Pclm => "pclm",
            Self::Pwg => "pwg",
            Self::Text => "txt",
            Self::TextUtf8NoBom
            | Self::TextUtf8Bom
            | Self::TextUtf16Le
            | Self::TextUtf16Be
            | Self::TextUtf32Le
            | Self::TextUtf32Be
            | Self::TextUtf1
            | Self::TextUtf7
            | Self::TextUtf8Mod
            | Self::TextUtfEBCDIC => "txt",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xml => "xml",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Aiff => "aif",
            Self::Au => "au",
            Self::Opus => "opus",
            Self::Mp3 => "mp3",
            Self::Ogg => "ogg",
            Self::M4a => "m4a",
            Self::Aac => "aac",
            Self::Ac3 => "ac3",
            Self::Mp4 => "mp4",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Avi => "avi",
            Self::Mkv => "mkv",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::Gzip => "gz",
            Self::Cbz => "cbz",
            Self::Cbt => "cbt",
            Self::Cb7 => "cb7",
            Self::Brarchive => "brarchive",
            Self::Wim => "wim",
            Self::SevenZip => "7z",
            Self::Bz2 => "bz2",
            Self::Xz => "xz",
            Self::Ttf => "ttf",
            Self::Otf => "otf",
            Self::Woff => "woff",
            Self::Woff2 => "woff2",
            Self::Svg => "svg",
            Self::Svgz => "svgz",
            Self::Apng => "apng",
            Self::Jxl => "jxl",
            Self::Avif => "avif",
            Self::Gif87 => "gif87",
            Self::Jng => "jng",
            Self::Dds => "dds",
            Self::Psd => "psd",
            Self::Icns => "icns",
            Self::Cur => "cur",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Xlsx => "xlsx",
            Self::Ai => "ai",
            Self::Eps => "eps",
            Self::Ps => "ps",
            Self::Epi => "epi",
            Self::Pcl => "pcl",
            Self::Mpc => "mpc",
            Self::Latex => "tex",
            Self::Rtf => "rtf",
            Self::Bbcode => "bbcode",
            Self::Man => "1",
            Self::AsciiDoc => "adoc",
            Self::Ansi => "ansi",
            Self::Bibtex => "bib",
            Self::Djot => "dj",
            Self::DokuWiki => "dokuwiki",
            Self::Fb2 => "fb2",
            Self::Fodt => "fodt",
            Self::Haddock => "haddock",
            Self::Icml => "icml",
            Self::Ipynb => "ipynb",
            Self::Jira => "jira",
            Self::Markua => "markua",
            Self::Mathml => "mml",
            Self::Ms => "ms",
            Self::Muse => "muse",
            Self::Odt => "odt",
            Self::Opml => "opml",
            Self::Org => "org",
            Self::Rst => "rst",
            Self::T2t => "t2t",
            Self::Texi => "texi",
            Self::Textile => "textile",
            Self::Typst => "typ",
            Self::Wiki => "wiki",
            Self::Xwiki => "xwiki",
            Self::Zimwiki => "zimwiki",
            Self::Json5 => "json5",
            Self::Jsonc => "jsonc",
            Self::Ini => "ini",
            Self::Jsonl => "jsonl",
            Self::Bson => "bson",
            Self::Toon => "toon",
            Self::Pbf => "pbf",
            Self::Lang => "lang",
            Self::Css => "css",
            Self::Sqlite => "db",
            Self::Bat => "bat",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::Cs => "cs",
            Self::Go => "go",
            Self::Js => "js",
            Self::Py => "py",
            Self::Rs => "rs",
            Self::Sh => "sh",
            Self::Asm => "s",
            Self::Exr => "exr",
            Self::Jp2 => "jp2",
            Self::J2k => "j2k",
            Self::J2c => "j2c",
            Self::Jpc => "jpc",
            Self::Jpm => "jpm",
            Self::Jpt => "jpt",
            Self::Jps => "jps",
            Self::Pcx => "pcx",
            Self::Xpm => "xpm",
            Self::Xbm => "xbm",
            Self::Wbmp => "wbmp",
            Self::Vst => "vst",
            Self::Sgi => "sgi",
            Self::Sf3 => "sf3",
            Self::Rgb => "rgb",
            Self::Ras => "ras",
            Self::Ptif => "ptif",
            Self::Psb => "psb",
            Self::Pfm => "pfm",
            Self::Pdb => "pdb",
            Self::Pct => "pct",
            Self::G3 => "g3",
            Self::Group4 => "group4",
            Self::Dpx => "dpx",
            Self::Aseprite => "aseprite",
            Self::Ase => "ase",
            Self::Fits => "fits",
            Self::Ani => "ani",
            Self::Pnm => "pnm",
            Self::Pkm => "pkm",
            Self::Rgba => "rgba",
            Self::Apf => "apf",
            Self::Otb => "otb",
            Self::Nbt => "nbt",
            Self::Snbt => "snbt",
            Self::Schematic => "schematic",
            Self::Schem => "schem",
            Self::Litematic => "litematic",
            Self::Mcmap => "dat",
            Self::Mid => "mid",
            Self::Rtttl => "rtttl",
            Self::Grub => "grub",
            Self::Pgn => "pgn",
            Self::Fen => "fen",
            Self::Wasm => "wasm",
            Self::Wat => "wat",
            Self::Gmd => "gmd",
            Self::Gmd2 => "gmd2",
            Self::Gdlvl => "gdlvl",
            Self::Wad => "wad",
            Self::Ic => "ic",
            Self::Cgp => "cgp",
            Self::Ics => "ics",
            Self::Qoa => "qoa",
            Self::Stl => "stl",
            Self::Obj => "obj",
            Self::Glb => "glb",
            Self::Ply => "ply",
            Self::Ecmap => "ecmap",
            Self::Puzzle => "puzzle",
            Self::Molecule => "molecule",
            Self::Flo => "flo",
            Self::Sb3 => "sb3",
            Self::Exe => "exe",
            Self::Elf => "elf",
            Self::Lzh => "lzh",
            Self::Mbr => "mbr",
            Self::Gpt => "gpt",
            Self::Vhd => "vhd",
            Self::Vhdx => "vhdx",
            Self::Vmdk => "vmdk",
            Self::Vdi => "vdi",
            Self::Qcow => "qcow",
            Self::Dmg => "dmg",
            Self::Bruh => "bruh",
            Self::GoldSrcBmp => "bmp",
            Self::Jspf => "jspf",
            Self::Ppk => "ppk",
            Self::Epub => "epub",
            Self::Mobi => "mobi",
            Self::Azw3 => "azw3",
            Self::Html => "html",
            Self::Markdown => "md",
            Self::Wmv => "wmv",
            Self::Flv => "flv",
            Self::Mpg => "mpg",
            Self::Ts => "ts",
            Self::Ogv => "ogv",
            Self::ThreeGp => "3gp",
            Self::ThreeG2 => "3g2",
            Self::Hevc => "hevc",
            Self::H264 => "h264",
            Self::M4v => "m4v",
            Self::Vob => "vob",
            Self::Mxf => "mxf",
            Self::Asf => "asf",
            Self::Wtv => "wtv",
            Self::F4v => "f4v",
            Self::Dv => "dv",
            Self::Mjpg => "mjpg",
            Self::Mpeg2Video => "mpeg2video",
            Self::Vc1 => "vc1",
            Self::Vvc => "vvc",
            Self::Avs2 => "avs2",
            Self::Avs3 => "avs3",
            Self::CavsVideo => "cavsvideo",
            Self::Dirac => "dirac",
            Self::Dnxhd => "dnxhd",
            Self::Evc => "evc",
            Self::H261 => "h261",
            Self::H263 => "h263",
            Self::Nut => "nut",
            Self::Rm => "rm",
            Self::Roq => "roq",
            Self::Swf => "swf",
            Self::Yuv4MpegPipe => "yuv4mpegpipe",
            Self::Gxf => "gxf",
            Self::MxfD10 => "mxf_d10",
            Self::Amv => "amv",
            Self::Ffmpeg(format) => format.spec().extension,
        }
    }

    /// Resolves a user-facing extension such as `png`, `.jpg`, `tar.gz` or
    /// `tgz` to an output format. Common aliases are accepted so the CLI and
    /// GUI agree on names.
    pub fn from_extension(extension: &str) -> Option<Self> {
        let extension = extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        match extension.as_str() {
            "utf1" | "utf-1" => return Some(Self::TextUtf1),
            "utf7" | "utf-7" => return Some(Self::TextUtf7),
            "utf8mod" | "utf-8-mod" => return Some(Self::TextUtf8Mod),
            "utfebcdic" | "utf-ebcdic" => return Some(Self::TextUtfEBCDIC),
            "goldsrc-bmp" => return Some(Self::GoldSrcBmp),
            _ => {}
        }
        let normalized = match extension.as_str() {
            "jpeg" => "jpg",
            "tif" => "tiff",
            "aiff" | "aif" => "aif",
            "adts" => "aac",
            "matroska" => "mkv",
            "mpeg" | "mpeg1video" => "mpg",
            "mpegts" => "ts",
            "mjpeg" => "mjpg",
            "mxf_opatom" => "mxf",
            "latex" | "ltx" => "tex",
            "yml" => "yaml",
            "tgz" => "tar.gz",
            "gzip" => "gz",
            "tbz2" => "bz2",
            "txz" => "xz",
            "text" => "txt",
            "htm" | "xhtml" => "html",
            "markdown" => "md",
            "batch" => "bat",
            "python" => "py",
            "javascript" => "js",
            "rust" => "rs",
            "csharp" => "cs",
            "shell" => "sh",
            "c++" => "cpp",
            "sqlite3" | "sqlite" => "db",
            "man" => "1",
            "asciidoc" => "adoc",
            "bibtex" => "bib",
            "djot" => "dj",
            "mathml" => "mml",
            "texinfo" => "texi",
            "typst" => "typ",
            "mediawiki" => "wiki",
            "ota" => "otb",
            "mcmap" => "dat",
            "midi" => "mid",
            "nokring" => "rtttl",
            "lha" => "lzh",
            _ => extension.as_str(),
        };
        Self::ALL
            .iter()
            .copied()
            .find(|format| format.extension() == normalized)
    }

    /// Whether this target is one of the text-to-source code generators.
    pub fn is_text_source(self) -> bool {
        matches!(
            self,
            Self::Bat
                | Self::C
                | Self::Cpp
                | Self::Cs
                | Self::Go
                | Self::Js
                | Self::Py
                | Self::Rs
                | Self::Sh
        )
    }

    /// Whether files with this name can be used as input for the format.
    pub fn supports_input(self, file_name: &str) -> bool {
        let extension = file_extension(file_name);
        if extension == "hwpx" {
            return self.supports_input("sample.txt");
        }
        if extension == "wld" {
            return (self.is_image_target() && !self.is_ffmpeg_target())
                || self.supports_input("sample.bin");
        }
        if extension == "bsor" {
            return matches!(self, Self::Png | Self::Jpeg) || self.supports_input("sample.bin");
        }
        if is_markup_extension(&extension) && self.supports_markup_input() {
            return true;
        }
        if extension == "dem"
            && matches!(
                self,
                Self::Json
                    | Self::Text
                    | Self::Svg
                    | Self::Svgz
                    | Self::Png
                    | Self::Jpeg
                    | Self::Webp
                    | Self::Gif
                    | Self::Bmp
                    | Self::Tiff
            )
        {
            return true;
        }
        match self {
            Self::Png | Self::Jpeg | Self::Webp | Self::Gif => {
                is_image_input_extension(&extension)
                    || is_video_input_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_data_extension(&extension)
                    || extension == "txt"
                    || (self == Self::Png
                        && matches!(
                            extension.as_str(),
                            "dat" | "mid" | "rtttl" | "grub" | "musicxml" | "mxl" | "level"
                        ))
            }
            // APNG is an image target that also holds a video's frames, so a
            // video source is offered the animated encoder rather than a still.
            Self::Apng => {
                is_image_input_extension(&extension)
                    || is_video_input_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_data_extension(&extension)
                    || extension == "txt"
            }
            Self::Avif => {
                is_image_input_extension(&extension)
                    || is_video_input_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_data_extension(&extension)
                    || extension == "txt"
            }
            Self::Jxl
            | Self::Gif87
            | Self::Jng
            | Self::Dds
            | Self::Psd
            | Self::Icns
            | Self::Cur => {
                is_image_input_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_data_extension(&extension)
                    || extension == "txt"
            }
            Self::Bmp
            | Self::Tiff
            | Self::Ico
            | Self::Ppm
            | Self::Pbm
            | Self::Pgm
            | Self::Pam
            | Self::Tga
            | Self::Qoi
            | Self::Hdr
            | Self::Farbfeld
            | Self::Exr
            | Self::Jp2
            | Self::J2k
            | Self::J2c
            | Self::Jpc
            | Self::Jpm
            | Self::Jpt
            | Self::Jps
            | Self::Pcx
            | Self::Xpm
            | Self::Xbm
            | Self::Wbmp
            | Self::Vst
            | Self::Sgi
            | Self::Sf3
            | Self::Rgb
            | Self::Ras
            | Self::Ptif
            | Self::Psb
            | Self::Pfm
            | Self::Pdb
            | Self::Pct
            | Self::G3
            | Self::Group4
            | Self::Dpx
            | Self::Aseprite
            | Self::Ase
            | Self::Fits
            | Self::Ani
            | Self::Pnm
            | Self::Pkm
            | Self::Rgba
            | Self::Apf
            | Self::Otb
            | Self::Ps
            | Self::Epi
            | Self::Pcl
            | Self::Mpc => {
                is_image_input_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || extension == "txt"
            }
            Self::Pdf => {
                is_data_extension(&extension)
                    || is_image_input_extension(&extension)
                    || is_video_input_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || crate::office_pdf::supports_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
            }
            Self::Pclm | Self::Pwg => {
                is_pdf_extension(&extension)
                    || is_data_extension(&extension)
                    || is_image_input_extension(&extension)
                    || is_video_input_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || crate::office_pdf::supports_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
            }
            Self::Text => {
                is_data_extension(&extension)
                    || extension == "lrc"
                    || extension == "pdf"
                    || is_office_extension(&extension)
                    || is_ebook_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_image_input_extension(&extension)
                    || matches!(extension.as_str(), "pgn" | "fen")
            }
            Self::Csv => {
                is_data_extension(&extension)
                    || is_database_extension(&extension)
                    || is_office_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_rtf_extension(&extension)
            }
            Self::Json => {
                is_data_extension(&extension)
                    || is_office_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_rtf_extension(&extension)
                    || matches!(
                        extension.as_str(),
                        "nbt" | "snbt" | "schematic" | "schem" | "litematic"
                    )
            }
            Self::Xml => {
                is_data_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_rtf_extension(&extension)
            }
            Self::Yaml | Self::Toml => is_data_extension(&extension),
            Self::Json5
            | Self::Jsonc
            | Self::Ini
            | Self::Jsonl
            | Self::Bson
            | Self::Toon
            | Self::Pbf
            | Self::Lang => is_data_extension(&extension),
            Self::Css => crate::shared::is_style_extension(&extension),
            Self::Sqlite => {
                matches!(extension.as_str(), "csv" | "tsv") || is_database_extension(&extension)
            }
            Self::Bat
            | Self::C
            | Self::Cpp
            | Self::Cs
            | Self::Go
            | Self::Js
            | Self::Py
            | Self::Rs
            | Self::Sh => extension == "txt" || (self == Self::Bat && extension == "exe"),
            Self::Asm => matches!(extension.as_str(), "c" | "cpp" | "s"),
            Self::TextUtf8NoBom
            | Self::TextUtf8Bom
            | Self::TextUtf16Le
            | Self::TextUtf16Be
            | Self::TextUtf32Le
            | Self::TextUtf32Be => {
                extension == "txt"
                    || extension == "pdf"
                    || is_office_extension(&extension)
                    || is_ebook_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
            }
            Self::TextUtf1 | Self::TextUtf7 | Self::TextUtf8Mod | Self::TextUtfEBCDIC => {
                extension == "txt"
            }
            Self::Wav
            | Self::Flac
            | Self::Aiff
            | Self::Au
            | Self::Opus
            | Self::Mp3
            | Self::Ogg
            | Self::M4a
            | Self::Aac
            | Self::Ac3 => {
                is_audio_extension(&extension) || (self == Self::Wav && extension == "qoa")
            }
            // A GIF's frames and an audio-only stream fill an MP4 as well, so
            // the container targets accept them; see
            // [`crate::video::video_container_source`].
            Self::Mp4 | Self::Webm | Self::Mkv => {
                is_video_input_extension(&extension)
                    || video_container_source(self, &extension).is_some()
                    || crate::shared::is_document_video_source(&extension)
            }
            Self::Mov | Self::Avi => {
                is_video_input_extension(&extension)
                    || video_container_source(self, &extension).is_some()
                    || crate::shared::is_document_video_source(&extension)
            }
            Self::Wmv
            | Self::Flv
            | Self::Mpg
            | Self::Ts
            | Self::Ogv
            | Self::ThreeGp
            | Self::ThreeG2
            | Self::Hevc
            | Self::H264
            | Self::M4v
            | Self::Vob
            | Self::Mxf
            | Self::Asf
            | Self::Wtv
            | Self::F4v
            | Self::Dv
            | Self::Mjpg
            | Self::Mpeg2Video
            | Self::Vc1
            | Self::Vvc
            | Self::Avs2
            | Self::Avs3
            | Self::CavsVideo
            | Self::Dirac
            | Self::Dnxhd
            | Self::Evc
            | Self::H261
            | Self::H263
            | Self::Nut
            | Self::Rm
            | Self::Roq
            | Self::Swf
            | Self::Yuv4MpegPipe
            | Self::Gxf
            | Self::MxfD10
            | Self::Amv => is_video_input_extension(&extension),
            Self::Zip
            | Self::Tar
            | Self::TarGz
            | Self::Gzip
            | Self::SevenZip
            | Self::Bz2
            | Self::Xz
            | Self::Brarchive
            | Self::Wim => true,
            Self::Cbz | Self::Cbt | Self::Cb7 => {
                is_archive_name(file_name)
                    || is_pdf_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || extension == "txt"
            }
            Self::Ttf | Self::Otf | Self::Woff | Self::Woff2 => is_font_extension(&extension),
            Self::Svg | Self::Svgz => {
                is_font_extension(&extension)
                    || is_pdf_extension(&extension)
                    || crate::trace::is_traceable_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_data_extension(&extension)
                    || extension == "txt"
                    || extension == "svg"
                    || extension == "svgz"
                    || matches!(extension.as_str(), "molecule" | "puzzle")
            }
            Self::Docx => {
                is_pdf_extension(&extension)
                    || is_image_input_extension(&extension)
                    || is_data_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_office_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
            }
            Self::Pptx => {
                is_pdf_extension(&extension)
                    || matches!(extension.as_str(), "docx" | "pptx" | "xlsx")
                    || crate::office_pdf::supports_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || extension == "txt"
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_image_input_extension(&extension)
                    || is_video_input_extension(&extension)
            }
            Self::Xlsx => {
                is_data_extension(&extension)
                    || matches!(
                        extension.as_str(),
                        "docx" | "xlsx" | "xls" | "ods" | "odt" | "pptx"
                    )
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
            }
            Self::Ai => {
                is_pdf_extension(&extension)
                    || is_image_input_extension(&extension)
                    || matches!(
                        extension.as_str(),
                        "docx" | "pptx" | "html" | "htm" | "xhtml"
                    )
            }
            Self::Eps => {
                is_pdf_extension(&extension)
                    || is_image_input_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_latex_extension(&extension)
                    || extension == "txt"
            }
            Self::Latex => {
                is_pdf_extension(&extension)
                    || is_data_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
            }
            Self::Rtf => {
                is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || extension == "txt"
            }
            Self::Bbcode => {
                is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || extension == "txt"
            }
            Self::Epub => {
                extension == "txt"
                    || is_mobi_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_html_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_image_input_extension(&extension)
            }
            Self::Mobi | Self::Azw3 => {
                is_epub_extension(&extension)
                    || extension == "txt"
                    || is_mobi_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_html_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_office_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_image_input_extension(&extension)
            }
            Self::Html => {
                is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_office_extension(&extension)
                    || is_data_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_image_input_extension(&extension)
                    || is_audio_extension(&extension)
                    || is_video_input_extension(&extension)
            }
            Self::Markdown => {
                is_epub_extension(&extension)
                    || is_mobi_extension(&extension)
                    || is_html_extension(&extension)
                    || is_office_extension(&extension)
                    || is_data_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
            }
            Self::Man
            | Self::AsciiDoc
            | Self::Ansi
            | Self::Bibtex
            | Self::Djot
            | Self::DokuWiki
            | Self::Fb2
            | Self::Fodt
            | Self::Haddock
            | Self::Icml
            | Self::Ipynb
            | Self::Jira
            | Self::Markua
            | Self::Mathml
            | Self::Ms
            | Self::Muse
            | Self::Odt
            | Self::Opml
            | Self::Org
            | Self::Rst
            | Self::T2t
            | Self::Texi
            | Self::Textile
            | Self::Typst
            | Self::Wiki
            | Self::Xwiki
            | Self::Zimwiki => {
                is_html_extension(&extension)
                    || is_markdown_extension(&extension)
                    || is_rtf_extension(&extension)
                    || is_latex_extension(&extension)
                    || is_epub_extension(&extension)
                    || is_office_extension(&extension)
                    || is_data_extension(&extension)
                    || is_pdf_extension(&extension)
                    || is_markup_extension(&extension)
                    || extension == "txt"
            }
            Self::Nbt => matches!(
                extension.as_str(),
                "nbt" | "snbt" | "json" | "schematic" | "schem" | "litematic"
            ),
            Self::Snbt => matches!(extension.as_str(), "nbt" | "snbt" | "json"),
            Self::Schematic | Self::Schem | Self::Litematic => matches!(
                extension.as_str(),
                "nbt" | "schematic" | "schem" | "litematic" | "json"
            ),
            Self::Mcmap => is_image_input_extension(&extension) || extension == "dat",
            Self::Mid => matches!(
                extension.as_str(),
                "mid" | "rtttl" | "grub" | "musicxml" | "mxl" | "png"
            ),
            Self::Rtttl | Self::Grub => {
                matches!(extension.as_str(), "mid" | "rtttl" | "grub" | "png")
            }
            Self::Pgn | Self::Fen => matches!(extension.as_str(), "pgn" | "fen"),
            Self::Wasm | Self::Wat => matches!(extension.as_str(), "wasm" | "wat"),
            Self::Gmd | Self::Gmd2 | Self::Gdlvl => {
                matches!(extension.as_str(), "gmd" | "gmd2" | "gdlvl")
            }
            Self::Wad => extension == "wad",
            Self::Ic => extension == "txt",
            Self::Cgp | Self::Ics => extension == "png",
            Self::Qoa => matches!(extension.as_str(), "qoa" | "wav"),
            Self::Stl | Self::Glb | Self::Ply => crate::shared::is_model_extension(&extension),
            Self::Obj => {
                crate::shared::is_model_extension(&extension)
                    || matches!(extension.as_str(), "bbmodel" | "ecmap")
            }
            Self::Ecmap => matches!(extension.as_str(), "ecmap" | "cmap"),
            Self::Puzzle => matches!(extension.as_str(), "puzzle" | "molecule"),
            Self::Molecule => matches!(extension.as_str(), "molecule" | "puzzle"),
            Self::Flo => is_audio_extension(&extension),
            Self::Sb3 => {
                is_html_extension(&extension) || matches!(extension.as_str(), "sb3" | "zip")
            }
            Self::Exe => extension == "bat" || is_html_extension(&extension),
            Self::Elf => extension == "sh",
            Self::Lzh => true,
            Self::Mbr | Self::Gpt => matches!(extension.as_str(), "mbr" | "gpt"),
            Self::Bruh | Self::GoldSrcBmp => extension == "png",
            Self::Jspf => extension == "xspf",
            Self::Ppk => extension == "key",
            Self::Vhd | Self::Vhdx | Self::Vmdk | Self::Vdi | Self::Qcow | Self::Dmg => {
                crate::disks::is_disk_container_extension(&extension)
            }
            Self::Ffmpeg(format) => match format.spec().kind {
                FfmpegKind::Audio => is_audio_extension(&extension),
                FfmpegKind::Video => {
                    is_video_input_extension(&extension)
                        || video_container_source(self, &extension).is_some()
                }
                FfmpegKind::Subtitle => is_video_input_extension(&extension),
                FfmpegKind::Image => {
                    is_image_input_extension(&extension) || is_video_input_extension(&extension)
                }
            },
        }
    }

    /// Whether a markup input can reach this target through the HTML
    /// document pipeline.
    fn supports_markup_input(self) -> bool {
        (self.is_image_target() && !self.is_ffmpeg_target())
            || matches!(
                self,
                Self::Pdf
                    | Self::Text
                    | Self::TextUtf8NoBom
                    | Self::TextUtf8Bom
                    | Self::TextUtf16Le
                    | Self::TextUtf16Be
                    | Self::TextUtf32Le
                    | Self::TextUtf32Be
                    | Self::Csv
                    | Self::Json
                    | Self::Xml
                    | Self::Svg
                    | Self::Svgz
                    | Self::Epub
                    | Self::Mobi
                    | Self::Azw3
                    | Self::Html
                    | Self::Markdown
                    | Self::Docx
                    | Self::Pptx
                    | Self::Xlsx
                    | Self::Eps
                    | Self::Latex
                    | Self::Rtf
                    | Self::Bbcode
                    | Self::Cbz
            )
            || crate::markup::is_markup_output(self)
    }

    /// Whether this target is one of the FFmpeg formats in the dynamic table.
    pub fn is_ffmpeg_target(self) -> bool {
        matches!(self, Self::Ffmpeg(_))
    }

    /// The FFmpeg format behind this target, if it is one.
    pub fn ffmpeg_format(self) -> Option<FfmpegFormat> {
        match self {
            Self::Ffmpeg(format) => Some(format),
            _ => None,
        }
    }
}

/// One native input handler as exposed to the CLI, the GUI and parity tooling.
///
/// The web app has a much wider handler set; this registry is the native
/// source of truth so gaps can be reported without scraping UI code.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FormatHandler {
    pub input: input_format::InputFormat,
    pub canonical_extension: Option<&'static str>,
    pub outputs: Vec<OutputFormat>,
    pub video_routes: Vec<VideoRouteInfo>,
}

/// Returns every selectable native input format and the outputs it accepts.
///
/// `Any` and `Mixed` are internal states (unknown and mixed inputs), not
/// selectable formats, so every handler here has a real canonical extension.
pub fn native_format_registry() -> Vec<FormatHandler> {
    input_format::InputFormat::SELECTABLE
        .iter()
        .copied()
        .map(|input| {
            let canonical_extension = input.canonical_extension();
            let sample = canonical_extension
                .map(|extension| format!("sample.{extension}"))
                .unwrap_or_else(|| "sample.bin".to_owned());
            let outputs = OutputFormat::ALL
                .iter()
                .copied()
                .filter(|target| target.supports_input(&sample))
                .collect();
            let video_routes = if input == input_format::InputFormat::Video {
                native_video_routes()
            } else {
                Vec::new()
            };
            FormatHandler {
                input,
                canonical_extension,
                outputs,
                video_routes,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input_extensions::supported_input_extensions;
    use crate::input_format;

    #[test]
    fn native_registry_lists_pdf_archive_and_media_handlers() {
        let registry = native_format_registry();
        assert_eq!(registry.len(), input_format::InputFormat::SELECTABLE.len());
        assert!(registry.iter().all(|handler| !handler.outputs.is_empty()));

        let pdf = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Pdf)
            .unwrap();
        assert!(pdf.outputs.contains(&OutputFormat::Text));
        assert!(pdf.outputs.contains(&OutputFormat::TextUtf16Le));
        assert!(pdf.outputs.contains(&OutputFormat::Png));
        assert!(pdf.outputs.contains(&OutputFormat::Jpeg));
        assert!(pdf.outputs.contains(&OutputFormat::Webp));
        assert!(pdf.outputs.contains(&OutputFormat::Svg));
        assert!(pdf.outputs.contains(&OutputFormat::Svgz));
        assert!(pdf.outputs.contains(&OutputFormat::Epub));

        let archive = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Archive)
            .unwrap();
        assert!(archive.outputs.contains(&OutputFormat::Zip));

        let odt = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Odt)
            .unwrap();
        assert!(odt.outputs.contains(&OutputFormat::Pdf));
        assert!(odt.outputs.contains(&OutputFormat::Png));

        let ai = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Ai)
            .unwrap();
        for target in [
            OutputFormat::Png,
            OutputFormat::Jpeg,
            OutputFormat::Svg,
            OutputFormat::Pdf,
            OutputFormat::Psd,
            OutputFormat::Eps,
            OutputFormat::Html,
            OutputFormat::Pptx,
            OutputFormat::Ico,
        ] {
            assert!(
                ai.outputs.contains(&target),
                "AI should offer {} output",
                target.label()
            );
        }

        let video = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Video)
            .unwrap();
        assert!(video.outputs.contains(&OutputFormat::Png));
        assert!(video.outputs.contains(&OutputFormat::Jpeg));
        assert!(video.outputs.contains(&OutputFormat::Webp));
        assert!(video.outputs.contains(&OutputFormat::Mp4));
        assert!(video.outputs.contains(&OutputFormat::Webm));
        assert!(video.outputs.contains(&OutputFormat::Gif));

        assert!(registry.iter().all(|handler| !matches!(
            handler.input,
            input_format::InputFormat::Any | input_format::InputFormat::Mixed
        )));
        assert!(registry
            .iter()
            .all(|handler| handler.canonical_extension.is_some()));
    }
    #[test]
    fn registers_postscript_pcl_and_mpc_formats() {
        assert_eq!(OutputFormat::Ps.extension(), "ps");
        assert_eq!(OutputFormat::Epi.extension(), "epi");
        assert_eq!(OutputFormat::Pcl.extension(), "pcl");
        assert_eq!(OutputFormat::Mpc.extension(), "mpc");
        assert_eq!(OutputFormat::from_extension("ps"), Some(OutputFormat::Ps));
        assert_eq!(OutputFormat::from_extension("epi"), Some(OutputFormat::Epi));
        assert_eq!(OutputFormat::from_extension("pcl"), Some(OutputFormat::Pcl));
        assert_eq!(OutputFormat::from_extension("mpc"), Some(OutputFormat::Mpc));
        for target in [
            OutputFormat::Ps,
            OutputFormat::Epi,
            OutputFormat::Pcl,
            OutputFormat::Mpc,
        ] {
            assert!(target.is_image_target(), "{}", target.label());
            assert!(target.supports_input("photo.png"), "{}", target.label());
            assert!(target.supports_input("report.pdf"), "{}", target.label());
            assert!(target.supports_input("notes.txt"), "{}", target.label());
            assert!(!target.supports_input("song.mp3"), "{}", target.label());
        }
        let registry = native_format_registry();
        for (input, extension) in [
            (input_format::InputFormat::Eps, "eps"),
            (input_format::InputFormat::Ps, "ps"),
            (input_format::InputFormat::Epi, "epi"),
            (input_format::InputFormat::Xps, "xps"),
            (input_format::InputFormat::Pcl, "pcl"),
            (input_format::InputFormat::Pfa, "pfa"),
            (input_format::InputFormat::Pfb, "pfb"),
        ] {
            let handler = registry
                .iter()
                .find(|handler| handler.input == input)
                .unwrap_or_else(|| panic!("{extension} is missing from the registry"));
            assert_eq!(handler.canonical_extension, Some(extension));
            for target in [
                OutputFormat::Png,
                OutputFormat::Pdf,
                OutputFormat::Ps,
                OutputFormat::Epi,
                OutputFormat::Pcl,
                OutputFormat::Mpc,
            ] {
                assert!(
                    handler.outputs.contains(&target),
                    "{extension} does not offer {}",
                    target.label()
                );
            }
        }
    }

    #[test]
    fn recognizes_the_new_input_formats() {
        assert!(OutputFormat::Png.supports_input("icon.svg"));
        assert!(OutputFormat::Ico.supports_input("icon.ico"));
        assert!(OutputFormat::Hdr.supports_input("photo.dds"));
        assert!(OutputFormat::Wav.supports_input("song.mp3"));
        assert!(OutputFormat::Flac.supports_input("song.m4a"));
        assert!(OutputFormat::Aiff.supports_input("song.aiff"));
        assert!(OutputFormat::Opus.supports_input("song.wav"));
        assert!(OutputFormat::Mp3.supports_input("song.wav"));
        assert!(OutputFormat::Mp3.supports_input("movie.mkv"));
        assert!(OutputFormat::Wav.supports_input("movie.mkv"));
        assert!(OutputFormat::Pbm.supports_input("photo.png"));
        assert!(OutputFormat::Yaml.supports_input("config.toml"));
        for name in ["clip.ts", "clip.m2ts", "clip.flv", "clip.3gp", "clip.hevc"] {
            assert!(OutputFormat::Mp4.supports_input(name), "{name}");
            assert!(OutputFormat::Mkv.supports_input(name), "{name}");
        }
        assert!(OutputFormat::Mkv.supports_input("song.mp3"));
        assert!(OutputFormat::Mkv.supports_input("clip.mp4"));
        for name in [
            "clip.amr", "clip.aax", "clip.caf", "clip.flv", "clip.ts", "clip.3gp",
        ] {
            assert!(OutputFormat::Mp3.supports_input(name), "{name}");
            assert!(OutputFormat::M4a.supports_input(name), "{name}");
        }
    }
    #[test]
    fn raw_av1_extensions_are_video_inputs() {
        for name in ["movie.av1", "movie.ivf", "movie.obu"] {
            assert!(OutputFormat::Mp4.supports_input(name), "{name}");
            assert!(OutputFormat::Webm.supports_input(name), "{name}");
            assert!(OutputFormat::Gif.supports_input(name), "{name}");
            assert!(OutputFormat::Png.supports_input(name), "{name}");
            assert!(!OutputFormat::Wav.supports_input(name), "{name}");
        }
        let registry = native_format_registry();
        let video = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Video)
            .unwrap();
        for source in ["av1", "ivf", "obu"] {
            assert!(
                video.video_routes.iter().any(|route| {
                    route.source_extension == source
                        && route.target == OutputFormat::Mp4
                        && route.route == crate::video::VideoRoute::Transcode
                }),
                "missing MP4 transcode route for {source}"
            );
        }
    }
    #[test]
    fn epub_html_and_markdown_route_between_the_text_formats() {
        assert_eq!(OutputFormat::Epub.extension(), "epub");
        assert_eq!(OutputFormat::Epub.label(), "Electronic Publication");
        assert_eq!(OutputFormat::Html.extension(), "html");
        assert_eq!(OutputFormat::Html.label(), "Hypertext Markup Language");
        assert_eq!(OutputFormat::Markdown.extension(), "md");
        assert_eq!(OutputFormat::Markdown.label(), "Markdown Document");

        assert!(OutputFormat::Epub.supports_input("notes.txt"));
        assert!(OutputFormat::Epub.supports_input("page.html"));
        assert!(OutputFormat::Epub.supports_input("book.md"));
        assert!(OutputFormat::Epub.supports_input("book.pdf"));
        assert!(OutputFormat::Epub.supports_input("photo.png"));
        for target in [OutputFormat::Mobi, OutputFormat::Azw3] {
            assert_eq!(
                target.extension(),
                match target {
                    OutputFormat::Mobi => "mobi",
                    OutputFormat::Azw3 => "azw3",
                    _ => unreachable!(),
                }
            );
            assert_eq!(
                OutputFormat::from_extension(target.extension()),
                Some(target)
            );
            assert!(target.supports_input("book.epub"));
            assert!(target.supports_input("book.mobi"));
            assert!(target.supports_input("notes.txt"));
            assert!(target.supports_input("page.html"));
            assert!(target.supports_input("book.md"));
            assert!(target.supports_input("book.pdf"));
            assert!(target.supports_input("photo.png"));
            assert!(!target.supports_input("song.mp3"));
        }
        assert!(OutputFormat::Pdf.supports_input("book.epub"));
        assert!(OutputFormat::Html.supports_input("book.epub"));
        assert!(OutputFormat::Html.supports_input("page.md"));
        assert!(OutputFormat::Markdown.supports_input("book.epub"));
        assert!(OutputFormat::Markdown.supports_input("page.html"));
        assert!(OutputFormat::Text.supports_input("book.epub"));
        assert!(OutputFormat::TextUtf16Le.supports_input("page.md"));
        assert!(!OutputFormat::Csv.supports_input("book.epub"));

        assert_eq!(
            OutputFormat::from_extension("htm"),
            Some(OutputFormat::Html)
        );
        assert_eq!(
            OutputFormat::from_extension("markdown"),
            Some(OutputFormat::Markdown)
        );
        assert_eq!(
            OutputFormat::from_extension(".epub"),
            Some(OutputFormat::Epub)
        );

        let registry = native_format_registry();
        let epub = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Epub)
            .unwrap();
        assert_eq!(epub.canonical_extension, Some("epub"));
        assert!(epub.outputs.contains(&OutputFormat::Text));
        assert!(epub.outputs.contains(&OutputFormat::Markdown));
        assert!(epub.outputs.contains(&OutputFormat::Html));
        assert!(epub.outputs.contains(&OutputFormat::Pdf));
        assert!(epub.outputs.contains(&OutputFormat::Mobi));
        assert!(epub.outputs.contains(&OutputFormat::Azw3));
        assert!(!epub.outputs.contains(&OutputFormat::Epub));
        assert!(!epub.outputs.contains(&OutputFormat::Csv));

        let html = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Html)
            .unwrap();
        assert!(html.outputs.contains(&OutputFormat::Epub));
        assert!(html.outputs.contains(&OutputFormat::Markdown));
    }

    #[test]
    fn html_and_markdown_offer_pdf() {
        for name in [
            "page.html",
            "page.htm",
            "page.xhtml",
            "notes.md",
            "notes.markdown",
        ] {
            assert!(OutputFormat::Pdf.supports_input(name), "{name}");
        }
        let registry = native_format_registry();
        for input in [
            input_format::InputFormat::Html,
            input_format::InputFormat::Markdown,
        ] {
            let handler = registry
                .iter()
                .find(|handler| handler.input == input)
                .unwrap();
            assert!(
                handler.outputs.contains(&OutputFormat::Pdf),
                "{} does not offer PDF",
                input.label()
            );
        }
    }

    #[test]
    fn cbz_is_a_zip_comic_target_for_archives_and_documents() {
        assert_eq!(OutputFormat::Cbz.extension(), "cbz");
        assert_eq!(OutputFormat::Cbz.label(), "Comic Book Archive (ZIP)");
        assert!(OutputFormat::Cbz.supports_input("comic.cbr"));
        assert!(OutputFormat::Cbz.supports_input("comic.cb7"));
        assert!(OutputFormat::Cbz.supports_input("comic.cbz"));
        assert!(OutputFormat::Cbz.supports_input("comic.pdf"));
        assert!(OutputFormat::Cbz.supports_input("notes.txt"));
        assert!(!OutputFormat::Cbz.supports_input("page.png"));
        assert!(OutputFormat::ALL.contains(&OutputFormat::Cbz));
    }
    #[test]
    fn registry_lists_avif_and_heic_as_image_inputs() {
        assert!(OutputFormat::Png.supports_input("photo.avif"));
        assert!(OutputFormat::Pdf.supports_input("photo.avif"));
        assert!(!OutputFormat::Wav.supports_input("photo.avif"));
        assert!(OutputFormat::Png.supports_input("photo.heic"));
        assert!(OutputFormat::Jpeg.supports_input("photo.heif"));
        assert!(OutputFormat::Pdf.supports_input("photo.heic"));
        assert!(!OutputFormat::Wav.supports_input("photo.heic"));

        for (input, extension) in [
            (input_format::InputFormat::Avif, "avif"),
            (input_format::InputFormat::Heic, "heic"),
        ] {
            let registry = native_format_registry();
            let handler = registry
                .iter()
                .find(|handler| handler.input == input)
                .unwrap();
            assert_eq!(handler.canonical_extension, Some(extension));
            assert!(handler.outputs.contains(&OutputFormat::Png));
            assert!(handler.outputs.contains(&OutputFormat::Jpeg));
            assert!(handler.outputs.contains(&OutputFormat::Pdf));
            assert!(!handler.outputs.contains(&OutputFormat::Wav));
        }
    }
    #[test]
    fn a_gif_and_the_audio_kinds_reach_the_mp4_container() {
        // The GIF kind keeps every image target and gains every video
        // container, which encodes its frames.
        assert!(OutputFormat::Gif.supports_input("animation.gif"));
        assert!(OutputFormat::Mp4.supports_input("animation.gif"));
        assert!(OutputFormat::Webm.supports_input("animation.gif"));
        // Only the audio kinds MP4 holds without re-encoding.
        assert!(OutputFormat::Mp4.supports_input("song.mp3"));
        assert!(OutputFormat::Mp4.supports_input("song.m4a"));
        assert!(!OutputFormat::Mp4.supports_input("song.flac"));
        assert!(!OutputFormat::Webm.supports_input("song.mp3"));
        // The route must not leak into the image targets.
        assert!(!OutputFormat::Png.supports_input("song.mp3"));
        assert!(!OutputFormat::Gif.supports_input("song.mp3"));

        let registry = native_format_registry();
        let handler = |input| {
            registry
                .iter()
                .find(|handler| handler.input == input)
                .unwrap()
        };
        for input in [
            input_format::InputFormat::Gif,
            input_format::InputFormat::Mp3,
            input_format::InputFormat::M4a,
        ] {
            assert!(
                handler(input).outputs.contains(&OutputFormat::Mp4),
                "{} does not offer MP4",
                input.label()
            );
        }
        assert!(handler(input_format::InputFormat::Gif)
            .outputs
            .contains(&OutputFormat::Webm));
        for input in [
            input_format::InputFormat::Mp3,
            input_format::InputFormat::M4a,
        ] {
            assert!(
                !handler(input).outputs.contains(&OutputFormat::Webm),
                "{} must not offer WebM",
                input.label()
            );
        }
    }

    #[test]
    fn svg_and_svgz_are_one_format_each_with_routes_by_input_kind() {
        assert_eq!(OutputFormat::Svg.extension(), "svg");
        assert_eq!(OutputFormat::Svg.label(), "Scalable Vector Graphics");
        assert_eq!(OutputFormat::Svgz.extension(), "svgz");
        assert_eq!(
            OutputFormat::Svgz.label(),
            "Compressed Scalable Vector Graphics"
        );
        assert_eq!(OutputFormat::from_extension("svg"), Some(OutputFormat::Svg));
        assert_eq!(
            OutputFormat::from_extension("svgz"),
            Some(OutputFormat::Svgz)
        );
        // The invented pseudo-formats are gone, and the GUI output list has
        // one real SVG and one real SVGZ entry.
        assert_eq!(OutputFormat::from_extension("svg-trace"), None);
        assert_eq!(OutputFormat::from_extension("svg-page"), None);
        assert_eq!(OutputFormat::from_extension("files"), None);
        assert_eq!(
            OutputFormat::ALL
                .iter()
                .filter(|format| format.extension() == "svg")
                .count(),
            1
        );
        assert_eq!(
            OutputFormat::ALL
                .iter()
                .filter(|format| format.extension() == "svgz")
                .count(),
            1
        );
        assert!(!OutputFormat::ALL
            .iter()
            .any(|format| matches!(format.label(), "SVG Trace" | "SVG Page")));

        for extension in [
            "png", "jpg", "webp", "gif", "bmp", "tiff", "ico", "tga", "qoi", "hdr", "ff", "dds",
            "avif", "heic",
        ] {
            for target in [OutputFormat::Svg, OutputFormat::Svgz] {
                assert!(
                    target.supports_input(&format!("sample.{extension}")),
                    ".{extension} should reach {target:?}"
                );
            }
        }
        for target in [OutputFormat::Svg, OutputFormat::Svgz] {
            assert!(target.supports_input("report.pdf"));
            assert!(target.supports_input("font.ttf"));
            assert!(target.supports_input("icon.svg"));
            assert!(target.supports_input("icon.svgz"));
            assert!(!target.supports_input("song.mp3"));
            assert!(!target.supports_input("archive.zip"));
        }
    }

    #[test]
    fn file_picker_extensions_stay_in_sync_with_conversion_inputs() {
        let extensions = supported_input_extensions();
        let unique: std::collections::HashSet<_> = extensions.iter().copied().collect();
        assert_eq!(
            unique.len(),
            extensions.len(),
            "the file picker lists a duplicate extension"
        );

        for extension in &extensions {
            assert_eq!(
                *extension,
                extension.to_ascii_lowercase().as_str(),
                "file picker extensions must be lowercase"
            );
            assert!(
                OutputFormat::ALL
                    .iter()
                    .any(|format| format.supports_input(&format!("sample.{extension}"))),
                "the file picker offers .{extension}, but no output format accepts it"
            );
        }

        for format in OutputFormat::ALL.iter() {
            if matches!(
                *format,
                OutputFormat::Zip | OutputFormat::Tar | OutputFormat::TarGz | OutputFormat::Gzip
            ) {
                continue;
            }
            assert!(
                extensions
                    .iter()
                    .any(|extension| format.supports_input(&format!("sample.{extension}"))),
                "{} has no input extension in the file picker",
                format.label()
            );
        }

        for extension in ["zip", "tar", "tgz", "gz"] {
            assert!(
                extensions.contains(&extension),
                "archives must be selectable so they can be re-packed"
            );
        }

        for extension in ["ogg", "m4a", "svg", "svgz"] {
            assert!(
                extensions.contains(&extension),
                "the file picker is missing .{extension}"
            );
        }
    }

    #[test]
    fn module_music_inputs_reach_the_existing_audio_targets() {
        for extension in crate::input_extensions::MODULE_INPUT_EXTENSIONS {
            let name = format!("song.{extension}");
            for target in [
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
            ] {
                assert!(
                    target.supports_input(&name),
                    "{extension} should reach {target:?}"
                );
            }
            assert!(
                OutputFormat::from_extension("mp2")
                    .unwrap()
                    .supports_input(&name),
                "{extension} should reach the ffmpeg audio targets"
            );
            if *extension != "mod" {
                assert!(!OutputFormat::Png.supports_input(&name), "{extension}");
                assert!(!OutputFormat::Mp4.supports_input(&name), "{extension}");
            }
        }
    }

    #[test]
    fn apng_is_an_animated_png_target_for_image_inputs() {
        assert_eq!(OutputFormat::Apng.extension(), "apng");
        assert_eq!(
            OutputFormat::Apng.label(),
            "Animated Portable Network Graphics"
        );
        assert_eq!(
            OutputFormat::from_extension("apng"),
            Some(OutputFormat::Apng)
        );
        assert!(OutputFormat::Apng.supports_input("animation.gif"));
        assert!(OutputFormat::Apng.supports_input("animation.webp"));
        assert!(OutputFormat::Apng.supports_input("animation.apng"));
        assert!(OutputFormat::Apng.supports_input("photo.png"));
        assert!(OutputFormat::Png.supports_input("animation.apng"));
        assert!(OutputFormat::Gif.supports_input("animation.apng"));
        assert!(OutputFormat::Webp.supports_input("animation.apng"));
        assert!(!OutputFormat::Apng.supports_input("song.mp3"));

        let registry = native_format_registry();
        let apng = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Apng)
            .unwrap();
        assert_eq!(apng.canonical_extension, Some("apng"));
        assert!(apng.outputs.contains(&OutputFormat::Apng));
        assert!(apng.outputs.contains(&OutputFormat::Png));
        assert!(apng.outputs.contains(&OutputFormat::Gif));
        assert!(apng.outputs.contains(&OutputFormat::Webp));
    }

    #[test]
    fn jxl_is_an_image_target_for_image_inputs() {
        assert_eq!(OutputFormat::Jxl.extension(), "jxl");
        assert_eq!(OutputFormat::Jxl.label(), "JPEG XL (ISO/IEC 18181)");
        assert_eq!(OutputFormat::from_extension("jxl"), Some(OutputFormat::Jxl));
        assert!(OutputFormat::Jxl.supports_input("photo.png"));
        assert!(OutputFormat::Jxl.supports_input("animation.gif"));
        assert!(OutputFormat::Jxl.supports_input("photo.jxl"));
        assert!(!OutputFormat::Jxl.supports_input("movie.mp4"));
        assert!(!OutputFormat::Jxl.supports_input("song.mp3"));
        assert!(OutputFormat::Png.supports_input("photo.jxl"));
        assert!(OutputFormat::Gif.supports_input("photo.jxl"));

        let registry = native_format_registry();
        let jxl = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Jxl)
            .unwrap();
        assert_eq!(jxl.canonical_extension, Some("jxl"));
        assert!(jxl.outputs.contains(&OutputFormat::Jxl));
        assert!(jxl.outputs.contains(&OutputFormat::Png));
        assert!(jxl.outputs.contains(&OutputFormat::Gif));
        assert!(jxl.outputs.contains(&OutputFormat::Webp));
    }

    #[test]
    fn avif_is_an_image_target_for_image_inputs() {
        assert_eq!(OutputFormat::Avif.extension(), "avif");
        assert_eq!(OutputFormat::Avif.label(), "AV1 Image File Format");
        assert_eq!(
            OutputFormat::from_extension("avif"),
            Some(OutputFormat::Avif)
        );
        assert!(OutputFormat::Avif.supports_input("photo.png"));
        assert!(OutputFormat::Avif.supports_input("animation.gif"));
        assert!(OutputFormat::Avif.supports_input("photo.avif"));
        assert!(OutputFormat::Avif.supports_input("movie.mp4"));
        assert!(!OutputFormat::Avif.supports_input("song.mp3"));
        assert!(OutputFormat::Png.supports_input("photo.avif"));
        assert!(OutputFormat::Gif.supports_input("photo.avif"));

        let registry = native_format_registry();
        let avif = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Avif)
            .unwrap();
        assert_eq!(avif.canonical_extension, Some("avif"));
        assert!(avif.outputs.contains(&OutputFormat::Avif));
        assert!(avif.outputs.contains(&OutputFormat::Png));
        assert!(avif.outputs.contains(&OutputFormat::Gif));
        assert!(avif.outputs.contains(&OutputFormat::Webp));
    }

    #[test]
    fn gif87_is_a_still_gif_target_for_image_inputs() {
        assert_eq!(OutputFormat::Gif87.extension(), "gif87");
        assert_eq!(
            OutputFormat::Gif87.label(),
            "CompuServe Graphics Interchange Format (GIF)"
        );
        assert_eq!(
            OutputFormat::from_extension("gif87"),
            Some(OutputFormat::Gif87)
        );
        assert!(OutputFormat::Gif87.supports_input("photo.png"));
        assert!(OutputFormat::Gif87.supports_input("animation.gif"));
        assert!(OutputFormat::Gif87.supports_input("photo.gif87"));
        assert!(!OutputFormat::Gif87.supports_input("movie.mp4"));
        assert!(!OutputFormat::Gif87.supports_input("song.mp3"));
        assert!(OutputFormat::Png.supports_input("photo.gif87"));

        let registry = native_format_registry();
        let gif = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Gif)
            .unwrap();
        assert!(gif.outputs.contains(&OutputFormat::Gif87));
    }

    #[test]
    fn jng_is_an_image_target_for_image_inputs() {
        assert_eq!(OutputFormat::Jng.extension(), "jng");
        assert_eq!(OutputFormat::Jng.label(), "JPEG Network Graphics");
        assert_eq!(OutputFormat::from_extension("jng"), Some(OutputFormat::Jng));
        assert!(OutputFormat::Jng.supports_input("photo.png"));
        assert!(OutputFormat::Jng.supports_input("animation.gif"));
        assert!(OutputFormat::Jng.supports_input("photo.jng"));
        assert!(!OutputFormat::Jng.supports_input("movie.mp4"));
        assert!(!OutputFormat::Jng.supports_input("song.mp3"));
        assert!(OutputFormat::Png.supports_input("photo.jng"));
        assert!(OutputFormat::Gif.supports_input("photo.jng"));

        let registry = native_format_registry();
        let jng = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Jng)
            .unwrap();
        assert_eq!(jng.canonical_extension, Some("jng"));
        assert!(jng.outputs.contains(&OutputFormat::Jng));
        assert!(jng.outputs.contains(&OutputFormat::Png));
        assert!(jng.outputs.contains(&OutputFormat::Gif));
        assert!(jng.outputs.contains(&OutputFormat::Webp));
    }

    #[test]
    fn docx_is_a_page_image_target_for_pdf_inputs() {
        assert_eq!(OutputFormat::Docx.extension(), "docx");
        assert_eq!(OutputFormat::Docx.label(), "WordprocessingML Document");
        assert_eq!(
            OutputFormat::from_extension("docx"),
            Some(OutputFormat::Docx)
        );
        assert!(OutputFormat::Docx.supports_input("report.pdf"));
        assert!(OutputFormat::Docx.supports_input("report.docx"));
        assert!(OutputFormat::Docx.supports_input("photo.png"));
        assert!(OutputFormat::Docx.supports_input("page.html"));
        assert!(OutputFormat::Docx.supports_input("book.epub"));
        assert!(!OutputFormat::Docx.supports_input("song.mp3"));

        let registry = native_format_registry();
        let pdf = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Pdf)
            .unwrap();
        assert!(pdf.outputs.contains(&OutputFormat::Docx));
    }

    #[test]
    fn html_embeds_images_audio_and_video_as_data_urls() {
        let png = crate::test_support::png_fixture();
        let files = crate::convert::convert_bytes("photo.png", &png, OutputFormat::Html).unwrap();
        let html = String::from_utf8_lossy(&files[0].bytes);
        assert!(html.contains("<img src=\"data:image/png;base64,"), "{html}");

        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>";
        let files = crate::convert::convert_bytes("icon.svg", svg, OutputFormat::Html).unwrap();
        let html = String::from_utf8_lossy(&files[0].bytes);
        assert!(html.contains("shadowrootmode=\"open\""), "{html}");

        let mp3 = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/metadata-tone.mp3"),
        )
        .unwrap();
        let files = crate::convert::convert_bytes("tone.mp3", &mp3, OutputFormat::Html).unwrap();
        let html = String::from_utf8_lossy(&files[0].bytes);
        assert!(html.contains("<audio controls>"), "{html}");
        assert!(html.contains("data:audio/mpeg;base64,"), "{html}");

        let mp4 = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-video.mp4"),
        )
        .unwrap();
        let files = crate::convert::convert_bytes("clip.mp4", &mp4, OutputFormat::Html).unwrap();
        let html = String::from_utf8_lossy(&files[0].bytes);
        assert!(html.contains("<video controls>"), "{html}");
        assert!(html.contains("data:video/mp4;base64,"), "{html}");
    }

    #[test]
    fn ai_is_a_pdf_compatible_document_target() {
        assert_eq!(OutputFormat::Ai.extension(), "ai");
        assert_eq!(OutputFormat::Ai.label(), "Adobe Illustrator CS2");
        assert_eq!(OutputFormat::from_extension("ai"), Some(OutputFormat::Ai));
        assert!(OutputFormat::Ai.supports_input("report.pdf"));
        assert!(OutputFormat::Ai.supports_input("photo.png"));
        assert!(OutputFormat::Ai.supports_input("icon.svg"));
        assert!(OutputFormat::Ai.supports_input("report.docx"));
        assert!(OutputFormat::Ai.supports_input("page.html"));
        assert!(!OutputFormat::Ai.supports_input("notes.odt"));
        assert!(!OutputFormat::Ai.supports_input("song.mp3"));

        let pdf =
            crate::document::text_to_pdf(b"hello", crate::options::ConversionOptions::default())
                .unwrap();
        let files = crate::convert::convert_bytes("report.pdf", &pdf, OutputFormat::Ai).unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("report.ai"));
        assert!(files[0].bytes.starts_with(b"%PDF-"));

        let png = crate::test_support::png_fixture();
        let files = crate::convert::convert_bytes("photo.png", &png, OutputFormat::Ai).unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("photo.ai"));
        assert!(files[0].bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn pptx_is_a_page_image_target_for_pdf_inputs() {
        assert_eq!(OutputFormat::Pptx.extension(), "pptx");
        assert_eq!(OutputFormat::Pptx.label(), "PresentationML Presentation");
        assert_eq!(
            OutputFormat::from_extension("pptx"),
            Some(OutputFormat::Pptx)
        );
        assert!(OutputFormat::Pptx.supports_input("report.pdf"));
        assert!(OutputFormat::Pptx.supports_input("report.docx"));
        assert!(OutputFormat::Pptx.supports_input("page.html"));
        assert!(OutputFormat::Pptx.supports_input("note.rtf"));
        assert!(OutputFormat::Pptx.supports_input("book.epub"));
        assert!(OutputFormat::Pptx.supports_input("photo.png"));
        assert!(!OutputFormat::Pptx.supports_input("song.mp3"));

        let registry = native_format_registry();
        let pdf = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Pdf)
            .unwrap();
        assert!(pdf.outputs.contains(&OutputFormat::Pptx));

        let docx = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-office.docx"),
        )
        .unwrap();
        let files =
            crate::convert::convert_bytes("report.docx", &docx, OutputFormat::Pptx).unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("report.pptx"));
        assert!(files[0].bytes.starts_with(b"PK"));
    }
    #[test]
    fn ogg_mov_and_avi_are_audio_and_video_targets() {
        assert_eq!(OutputFormat::Ogg.extension(), "ogg");
        assert_eq!(OutputFormat::Ogg.label(), "Ogg Audio");
        assert_eq!(OutputFormat::from_extension("ogg"), Some(OutputFormat::Ogg));
        assert_eq!(OutputFormat::Mov.extension(), "mov");
        assert_eq!(OutputFormat::Mov.label(), "QuickTime / MOV");
        assert_eq!(OutputFormat::from_extension("mov"), Some(OutputFormat::Mov));
        assert_eq!(OutputFormat::Avi.extension(), "avi");
        assert_eq!(OutputFormat::Avi.label(), "AVI (Audio Video Interleaved)");
        assert_eq!(OutputFormat::from_extension("avi"), Some(OutputFormat::Avi));

        assert!(OutputFormat::Ogg.supports_input("song.mp3"));
        assert!(OutputFormat::Ogg.supports_input("song.wav"));
        assert!(OutputFormat::Ogg.supports_input("movie.mp4"));
        assert!(!OutputFormat::Ogg.supports_input("photo.png"));
        assert!(!OutputFormat::Ogg.supports_input("movie.avi"));

        for target in [OutputFormat::Mov, OutputFormat::Avi] {
            assert!(target.supports_input("movie.mp4"), "{target:?}");
            assert!(target.supports_input("movie.mov"), "{target:?}");
            assert!(target.supports_input("movie.mkv"), "{target:?}");
            assert!(target.supports_input("movie.avi"), "{target:?}");
            assert!(target.supports_input("movie.av1"), "{target:?}");
            assert!(!target.supports_input("song.mp3"), "{target:?}");
            assert!(target.supports_input("photo.png"), "{target:?}");
        }

        let registry = native_format_registry();
        let handler = |input| {
            registry
                .iter()
                .find(|handler| handler.input == input)
                .unwrap()
        };
        let video = handler(input_format::InputFormat::Video);
        assert!(video.outputs.contains(&OutputFormat::Mov));
        assert!(video.outputs.contains(&OutputFormat::Avi));
        assert!(handler(input_format::InputFormat::Mp3)
            .outputs
            .contains(&OutputFormat::Ogg));
        assert!(handler(input_format::InputFormat::Ogg)
            .outputs
            .contains(&OutputFormat::Ogg));
        assert!(!handler(input_format::InputFormat::Mp3)
            .outputs
            .contains(&OutputFormat::Mov));
        assert!(!handler(input_format::InputFormat::Mp3)
            .outputs
            .contains(&OutputFormat::Avi));

        let mov = video
            .video_routes
            .iter()
            .find(|route| route.source_extension == "mp4" && route.target == OutputFormat::Mov)
            .expect("the MP4 to MOV route is advertised");
        assert_eq!(mov.route, crate::video::VideoRoute::Remux);
        assert_eq!(mov.video_codecs, &["h264", "hevc"]);
        assert_eq!(mov.audio_codecs, &["aac", "mp3", "ac3", "eac3", "vorbis"]);
        assert_eq!(mov.fallback, Some(crate::video::VideoRoute::Transcode));
        let avi = video
            .video_routes
            .iter()
            .find(|route| route.source_extension == "mp4" && route.target == OutputFormat::Avi)
            .expect("the MP4 to AVI route is advertised");
        assert_eq!(avi.route, crate::video::VideoRoute::Transcode);
        assert!(avi.video_codecs.is_empty());
        assert!(avi.audio_codecs.is_empty());
        assert_eq!(avi.fallback, None);
    }

    #[test]
    fn data_database_and_source_formats_are_registered() {
        assert_eq!(OutputFormat::Sqlite.extension(), "db");
        assert_eq!(
            OutputFormat::from_extension("sqlite3"),
            Some(OutputFormat::Sqlite)
        );
        assert!(OutputFormat::Sqlite.supports_input("people.csv"));
        assert!(OutputFormat::Sqlite.supports_input("people.tsv"));
        assert!(OutputFormat::Sqlite.supports_input("people.db"));
        assert!(OutputFormat::Sqlite.supports_input("library.itdb"));
        assert!(!OutputFormat::Sqlite.supports_input("people.json"));
        assert!(OutputFormat::Csv.supports_input("people.db"));
        assert!(OutputFormat::Csv.supports_input("library.itdb"));
        assert!(!OutputFormat::Json.supports_input("people.db"));

        for (extension, format) in [
            ("bat", OutputFormat::Bat),
            ("c", OutputFormat::C),
            ("cpp", OutputFormat::Cpp),
            ("cs", OutputFormat::Cs),
            ("go", OutputFormat::Go),
            ("js", OutputFormat::Js),
            ("py", OutputFormat::Py),
            ("rs", OutputFormat::Rs),
            ("sh", OutputFormat::Sh),
        ] {
            assert_eq!(OutputFormat::from_extension(extension), Some(format));
            assert!(format.supports_input("notes.txt"), "{extension}");
            assert!(!format.supports_input("data.json"), "{extension}");
            assert!(format.is_text_source());
        }
        assert_eq!(
            OutputFormat::from_extension("python"),
            Some(OutputFormat::Py)
        );
        assert_eq!(
            OutputFormat::from_extension("batch"),
            Some(OutputFormat::Bat)
        );
        assert_eq!(
            OutputFormat::from_extension("csharp"),
            Some(OutputFormat::Cs)
        );
        assert_eq!(
            OutputFormat::from_extension("javascript"),
            Some(OutputFormat::Js)
        );
        assert_eq!(OutputFormat::from_extension("rust"), Some(OutputFormat::Rs));
        assert_eq!(
            OutputFormat::from_extension("shell"),
            Some(OutputFormat::Sh)
        );
        assert_eq!(OutputFormat::from_extension("c++"), Some(OutputFormat::Cpp));

        let registry = native_format_registry();
        let handler = |input| {
            registry
                .iter()
                .find(|handler| handler.input == input)
                .unwrap()
        };
        let har = handler(input_format::InputFormat::Har);
        assert_eq!(har.canonical_extension, Some("har"));
        assert!(har.outputs.contains(&OutputFormat::Json));
        let sqlite = handler(input_format::InputFormat::Sqlite);
        assert_eq!(sqlite.canonical_extension, Some("db"));
        assert!(sqlite.outputs.contains(&OutputFormat::Csv));
        assert!(sqlite.outputs.contains(&OutputFormat::Sqlite));
        let itdb = handler(input_format::InputFormat::Itdb);
        assert_eq!(itdb.canonical_extension, Some("itdb"));
        assert!(itdb.outputs.contains(&OutputFormat::Csv));
        assert!(itdb.outputs.contains(&OutputFormat::Sqlite));
        let text = handler(input_format::InputFormat::Text);
        for target in [
            OutputFormat::Bat,
            OutputFormat::C,
            OutputFormat::Py,
            OutputFormat::Rs,
        ] {
            assert!(text.outputs.contains(&target));
        }
        assert!(!text.outputs.contains(&OutputFormat::Sqlite));
    }

    #[test]
    fn ffmpeg_video_formats_are_registered_with_site_extensions() {
        let outputs: [(OutputFormat, &str); 36] = [
            (OutputFormat::Wmv, "wmv"),
            (OutputFormat::Flv, "flv"),
            (OutputFormat::Mpg, "mpg"),
            (OutputFormat::Ts, "ts"),
            (OutputFormat::Ogv, "ogv"),
            (OutputFormat::ThreeGp, "3gp"),
            (OutputFormat::ThreeG2, "3g2"),
            (OutputFormat::Hevc, "hevc"),
            (OutputFormat::H264, "h264"),
            (OutputFormat::M4v, "m4v"),
            (OutputFormat::Vob, "vob"),
            (OutputFormat::Mxf, "mxf"),
            (OutputFormat::Asf, "asf"),
            (OutputFormat::Wtv, "wtv"),
            (OutputFormat::F4v, "f4v"),
            (OutputFormat::Dv, "dv"),
            (OutputFormat::Mjpg, "mjpg"),
            (OutputFormat::Mpeg2Video, "mpeg2video"),
            (OutputFormat::Vc1, "vc1"),
            (OutputFormat::Vvc, "vvc"),
            (OutputFormat::Avs2, "avs2"),
            (OutputFormat::Avs3, "avs3"),
            (OutputFormat::CavsVideo, "cavsvideo"),
            (OutputFormat::Dirac, "dirac"),
            (OutputFormat::Dnxhd, "dnxhd"),
            (OutputFormat::Evc, "evc"),
            (OutputFormat::H261, "h261"),
            (OutputFormat::H263, "h263"),
            (OutputFormat::Nut, "nut"),
            (OutputFormat::Rm, "rm"),
            (OutputFormat::Roq, "roq"),
            (OutputFormat::Swf, "swf"),
            (OutputFormat::Yuv4MpegPipe, "yuv4mpegpipe"),
            (OutputFormat::Gxf, "gxf"),
            (OutputFormat::MxfD10, "mxf_d10"),
            (OutputFormat::Amv, "amv"),
        ];
        assert_eq!(OutputFormat::ALL.len(), 341);
        for (format, extension) in outputs {
            assert_eq!(format.extension(), extension, "{format:?}");
            assert_eq!(OutputFormat::from_extension(extension), Some(format));
            assert!(format.is_video_target(), "{format:?}");
            assert!(format.supports_input("movie.mp4"), "{format:?}");
            assert!(format.supports_input("movie.mkv"), "{format:?}");
            assert!(!format.supports_input("song.mp3"), "{format:?}");
            assert!(!format.supports_input("photo.png"), "{format:?}");
            assert!(!format.supports_input("notes.txt"), "{format:?}");
        }
        for (alias, expected) in [
            ("mpeg", OutputFormat::Mpg),
            ("mpeg1video", OutputFormat::Mpg),
            ("mpegts", OutputFormat::Ts),
            ("mjpeg", OutputFormat::Mjpg),
            ("mxf_opatom", OutputFormat::Mxf),
        ] {
            assert_eq!(
                OutputFormat::from_extension(alias),
                Some(expected),
                "{alias}"
            );
        }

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
        let picker = supported_input_extensions();
        for extension in inputs {
            assert!(
                picker.contains(&extension),
                "{extension} is missing from the file picker"
            );
            assert!(
                OutputFormat::Mp4.supports_input(&format!("clip.{extension}")),
                "{extension} is not a video input"
            );
            assert!(
                OutputFormat::Wmv.supports_input(&format!("clip.{extension}")),
                "{extension} is not accepted by a new video target"
            );
        }

        let registry = native_format_registry();
        let video = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Video)
            .unwrap();
        for (format, _) in outputs {
            assert!(
                video.outputs.contains(&format),
                "{format:?} is missing from the Video row"
            );
            assert!(
                video
                    .video_routes
                    .iter()
                    .any(|route| { route.source_extension == "mp4" && route.target == format }),
                "{format:?} has no MP4 route"
            );
        }
    }
    #[test]
    fn ffmpeg_output_formats_are_registered_with_site_extensions() {
        let extensions: [&str; 86] = [
            "a64",
            "ac4",
            "adx",
            "aea",
            "alaw",
            "alp",
            "amr",
            "apm",
            "aptx",
            "aptx_hd",
            "apv",
            "argo_asf",
            "argo_cvg",
            "ast",
            "avm2",
            "bit",
            "caf",
            "codec2",
            "codec2raw",
            "daud",
            "dfpwm",
            "dts",
            "eac3",
            "f32be",
            "f32le",
            "f64be",
            "f64le",
            "film_cpk",
            "filmstrip",
            "fits",
            "g722",
            "g726",
            "g726le",
            "gsm",
            "iamf",
            "ircam",
            "ismv",
            "ivf",
            "kvag",
            "latm",
            "lbc",
            "lc3",
            "lrc",
            "mcc",
            "mlp",
            "mmf",
            "mp2",
            "mulaw",
            "obu",
            "oga",
            "oma",
            "pdv",
            "psp",
            "qta",
            "rawvideo",
            "rcwt",
            "rso",
            "s16be",
            "s16le",
            "s24be",
            "s24le",
            "s32be",
            "s32le",
            "s8",
            "sbc",
            "scc",
            "smjpeg",
            "sox",
            "spdif",
            "spx",
            "tco",
            "truehd",
            "tta",
            "u16be",
            "u16le",
            "u24be",
            "u24le",
            "u32be",
            "u32le",
            "u8",
            "vc1test",
            "vidc",
            "voc",
            "w64",
            "wsaud",
            "wv",
        ];
        assert_eq!(FfmpegFormat::ALL.len(), extensions.len());
        for (format, extension) in FfmpegFormat::ALL.iter().copied().zip(extensions) {
            let target = OutputFormat::Ffmpeg(format);
            assert_eq!(target.extension(), extension);
            assert_eq!(OutputFormat::from_extension(extension), Some(target));
            assert!(OutputFormat::ALL.contains(&target));
            assert!(!target.label().is_empty());
            let spec = format.spec();
            assert_eq!(spec.extension, extension);
            match spec.kind {
                FfmpegKind::Audio => {
                    assert!(target.is_audio_target(), "{target:?}");
                    assert!(!target.is_video_target(), "{target:?}");
                    assert!(target.supports_input("song.wav"), "{target:?}");
                    assert!(!target.supports_input("photo.png"), "{target:?}");
                }
                FfmpegKind::Video => {
                    assert!(target.is_video_target(), "{target:?}");
                    assert!(!target.is_audio_target(), "{target:?}");
                    assert!(target.supports_input("movie.mp4"), "{target:?}");
                    assert!(target.supports_input("photo.png"), "{target:?}");
                    assert!(!target.supports_input("song.wav"), "{target:?}");
                }
                FfmpegKind::Image => {
                    assert!(target.is_image_target(), "{target:?}");
                    assert!(target.supports_input("photo.png"), "{target:?}");
                    assert!(target.supports_input("movie.mp4"), "{target:?}");
                    assert!(!target.supports_input("song.wav"), "{target:?}");
                }
                FfmpegKind::Subtitle => {
                    assert!(target.is_video_target(), "{target:?}");
                    assert!(target.supports_input("movie.mkv"), "{target:?}");
                    assert!(!target.supports_input("photo.png"), "{target:?}");
                }
            }
        }
        let picker = supported_input_extensions();
        for extension in [
            "s16le",
            "adx",
            "w64",
            "caf",
            "g722",
            "voc",
            "ivf",
            "film_cpk",
            "smjpeg",
            "obu",
            "fits",
            "alias_pix",
            "3dostr",
            "lrc",
            "mcc",
            "scc",
            "rcwt",
            "qta",
            "au",
        ] {
            assert!(
                picker.contains(&extension),
                "{extension} is missing from the file picker"
            );
        }
        let registry = native_format_registry();
        let video = registry
            .iter()
            .find(|handler| handler.input == input_format::InputFormat::Video)
            .unwrap();
        for format in FfmpegFormat::ALL.iter().copied() {
            let target = OutputFormat::Ffmpeg(format);
            assert!(
                video.outputs.contains(&target),
                "{target:?} is missing from the Video row"
            );
        }
    }

    #[test]
    fn markup_outputs_are_registered_with_site_extensions() {
        let outputs = [
            (OutputFormat::Man, "1"),
            (OutputFormat::AsciiDoc, "adoc"),
            (OutputFormat::Ansi, "ansi"),
            (OutputFormat::Bibtex, "bib"),
            (OutputFormat::Djot, "dj"),
            (OutputFormat::DokuWiki, "dokuwiki"),
            (OutputFormat::Fb2, "fb2"),
            (OutputFormat::Fodt, "fodt"),
            (OutputFormat::Haddock, "haddock"),
            (OutputFormat::Icml, "icml"),
            (OutputFormat::Ipynb, "ipynb"),
            (OutputFormat::Jira, "jira"),
            (OutputFormat::Markua, "markua"),
            (OutputFormat::Mathml, "mml"),
            (OutputFormat::Ms, "ms"),
            (OutputFormat::Muse, "muse"),
            (OutputFormat::Odt, "odt"),
            (OutputFormat::Opml, "opml"),
            (OutputFormat::Org, "org"),
            (OutputFormat::Rst, "rst"),
            (OutputFormat::T2t, "t2t"),
            (OutputFormat::Texi, "texi"),
            (OutputFormat::Textile, "textile"),
            (OutputFormat::Typst, "typ"),
            (OutputFormat::Wiki, "wiki"),
            (OutputFormat::Xwiki, "xwiki"),
            (OutputFormat::Zimwiki, "zimwiki"),
        ];
        for (format, extension) in outputs {
            assert_eq!(format.extension(), extension, "{format:?}");
            assert_eq!(OutputFormat::from_extension(extension), Some(format));
            assert!(format.supports_input("note.wiki"), "{format:?}");
            assert!(format.supports_input("note.html"), "{format:?}");
            assert!(format.supports_input("note.pdf"), "{format:?}");
            assert!(!format.supports_input("photo.png"), "{format:?}");
        }
        for extension in [
            "1",
            "adoc",
            "bib",
            "bits",
            "creole",
            "dj",
            "dokuwiki",
            "endnotexml",
            "fb2",
            "fodt",
            "haddock",
            "ipynb",
            "jira",
            "mdoc",
            "muse",
            "opml",
            "org",
            "pod",
            "ris",
            "rst",
            "t2t",
            "textile",
            "tikiwiki",
            "twiki",
            "vimwiki",
            "wiki",
        ] {
            let name = format!("note.{extension}");
            assert!(OutputFormat::Html.supports_input(&name), "{name}");
            assert!(OutputFormat::Pdf.supports_input(&name), "{name}");
            assert!(OutputFormat::Docx.supports_input(&name), "{name}");
            assert!(OutputFormat::Markdown.supports_input(&name), "{name}");
            assert!(OutputFormat::Odt.supports_input(&name), "{name}");
            assert!(OutputFormat::Fb2.supports_input(&name), "{name}");
            assert!(!OutputFormat::Mp3.supports_input(&name), "{name}");
        }
    }
}

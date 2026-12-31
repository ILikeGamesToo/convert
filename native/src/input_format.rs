// SPDX-License-Identifier: GPL-2.0-or-later

use std::{fs::File, io::Read, path::Path};

const SNIFF_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
    Bmp,
    Tiff,
    Ico,
    Pnm,
    Tga,
    Qoi,
    Hdr,
    Farbfeld,
    Dds,
    Svg,
    Avif,
    Heic,
    /// Animated PNG, recognised by the `acTL` chunk before the first `IDAT`.
    Apng,
    /// JPEG XL, still or animated.
    Jxl,
    /// JPEG Network Graphics.
    Jng,
    /// Photoshop PSD, decoded from its composite image.
    Psd,
    /// RPG Maker MV encrypted PNG.
    Rpgmvp,
    Text,
    Csv,
    Json,
    Xml,
    Yaml,
    Toml,
    Pdf,
    Wav,
    Mp3,
    Flac,
    Ogg,
    Opus,
    M4a,
    Aac,
    Aiff,
    Ac3,
    /// Audio containers that only ffmpeg demuxes: AMR, AAX, CAF, APE, WV,
    /// TTA, DTS, MP2, MKA and AC-4.
    Audio,
    Video,
    Archive,
    /// RAR, including the CBR comic extension. Read-only: the native build
    /// extracts and re-packs it, but never writes one.
    Rar,
    /// 7z, including the CB7 comic extension. Readable and writable.
    SevenZip,
    Ttf,
    Otf,
    Woff,
    Woff2,
    /// Word, Excel, PowerPoint and OpenDocument files, read as data: their
    /// text, structure and cells go to the text, CSV and JSON targets.
    Docx,
    Xlsx,
    /// The legacy BIFF8 workbook, which is an OLE2 compound file rather than a
    /// ZIP package.
    Xls,
    Pptx,
    Odt,
    Ods,
    /// EPUB 2 or 3, recognised by the container's `mimetype` entry rather than
    /// by the extension.
    Epub,
    /// Rich Text Format document.
    Rtf,
    /// LaTeX source document.
    Latex,
    /// HTML or XHTML.
    Html,
    /// CommonMark or GitHub-flavoured Markdown.
    Markdown,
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
    /// CSS, LESS or SCSS stylesheet.
    Css,
    /// OpenDocument presentation.
    Odp,
    /// HTTP Archive (HAR) JSON document.
    Har,
    /// SQLite database file.
    Sqlite,
    /// iTunes library database (SQLite).
    Itdb,
    /// Unknown file kind. Internal-only: never selectable, and not a file type.
    Any,
    /// Inputs that mix several formats. Internal-only: never selectable.
    Mixed,
    Ase,
    Aseprite,
    Dcm,
    Dcr,
    Dng,
    Dpx,
    Exr,
    Fits,
    G3,
    Group4,
    J2c,
    J2k,
    Jp2,
    Jpc,
    Jpm,
    Jps,
    Jpt,
    Mpo,
    Pct,
    Pcx,
    Pdb,
    Pfm,
    Psb,
    Ptif,
    Ras,
    Rgb,
    Sf3,
    Sgi,
    Sti,
    Vst,
    Wbmp,
    Xbm,
    Xpm,
    Ani,
    Cur,
    Icns,
    Kra,
    Krz,
    Xcf,
    Eps,
    Ps,
    Epi,
    /// Adobe Illustrator artwork, PDF-compatible or PostScript.
    Ai,
    Xps,
    Pcl,
    Pfa,
    Pfb,
    Man,
    AsciiDoc,
    Bibtex,
    Bits,
    Creole,
    Djot,
    DokuWiki,
    EndNoteXml,
    Fb2,
    Fodt,
    Haddock,
    Ipynb,
    Jira,
    Mdoc,
    Muse,
    Opml,
    Org,
    Pod,
    Ris,
    Rst,
    T2t,
    Textile,
    TikiWiki,
    Twiki,
    Vimwiki,
    Wiki,
    Pkm,
    Piskel,
    Brarchive,
    /// Mobipocket e-book (PalmDOC container, MOBI 6 text).
    Mobi,
    /// Amazon Kindle Format 8 (KF8) e-book, including combo MOBI/KF8 files.
    Azw3,
    /// JBIG2 bi-level image (`.jb2`).
    Jb2,
    Vtf,
    Rgba,
    Apf,
    Otb,
    Nbt,
    Snbt,
    Schematic,
    Schem,
    Litematic,
    Mcmap,
    Mid,
    Rtttl,
    Grub,
    Musicxml,
    Mxl,
    Pgn,
    Fen,
    Wasm,
    Wat,
    Gmd,
    Gmd2,
    Gdlvl,
    Wad,
    Qoa,
    Exe,
    Level,
    /// 3D Manufacturing Format package.
    ThreeMf,
    /// Stereolithography triangle mesh.
    Stl,
    /// Binary glTF 2.0 scene.
    Glb,
    /// Wavefront OBJ mesh.
    Obj,
    /// Autodesk FBX scene, ASCII or binary.
    Fbx,
    /// glTF 2.0 JSON scene.
    Gltf,
    /// COLLADA XML scene.
    Dae,
    /// Polygon File Format mesh.
    Ply,
    Bbmodel,
    Ecmap,
    Cmap,
    Puzzle,
    Molecule,
    Flo,
    Wld,
    Bsor,
    Sb3,
    Hwpx,
    Jxr,
    Bat,
    Sh,
    /// C source file, compiled to assembly with an external compiler.
    C,
    /// C++ source file, compiled to assembly with an external compiler.
    Cpp,
    /// Assembly source file, passed through or assembled.
    Asm,
    /// Typst document, read as a structural markup subset.
    Typst,
    /// Portal 2 / Source engine demo file.
    Dem,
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
    /// QEMU QCOW2 disk image.
    Qcow,
    /// Apple Disk Image (UDIF).
    Dmg,
    /// BRUH image.
    Bruh,
    /// LRC lyrics.
    Lrc,
    /// XML Shareable Playlist Format.
    Xspf,
    /// OpenSSH private key.
    OpenSshKey,
}

impl InputFormat {
    pub const SELECTABLE: [Self; 213] = [
        Self::Png,
        Self::Jpeg,
        Self::Webp,
        Self::Gif,
        Self::Bmp,
        Self::Tiff,
        Self::Ico,
        Self::Pnm,
        Self::Tga,
        Self::Qoi,
        Self::Hdr,
        Self::Farbfeld,
        Self::Dds,
        Self::Svg,
        Self::Avif,
        Self::Heic,
        Self::Apng,
        Self::Jxl,
        Self::Jng,
        Self::Psd,
        Self::Rpgmvp,
        Self::Text,
        Self::Csv,
        Self::Json,
        Self::Xml,
        Self::Yaml,
        Self::Toml,
        Self::Pdf,
        Self::Wav,
        Self::Mp3,
        Self::Flac,
        Self::Ogg,
        Self::Opus,
        Self::M4a,
        Self::Aac,
        Self::Aiff,
        Self::Ac3,
        Self::Audio,
        Self::Video,
        Self::Archive,
        Self::Rar,
        Self::SevenZip,
        Self::Ttf,
        Self::Otf,
        Self::Woff,
        Self::Woff2,
        Self::Docx,
        Self::Xlsx,
        Self::Xls,
        Self::Pptx,
        Self::Odt,
        Self::Ods,
        Self::Epub,
        Self::Rtf,
        Self::Latex,
        Self::Html,
        Self::Markdown,
        Self::Json5,
        Self::Jsonc,
        Self::Ini,
        Self::Jsonl,
        Self::Bson,
        Self::Toon,
        Self::Pbf,
        Self::Lang,
        Self::Css,
        Self::Odp,
        Self::Har,
        Self::Sqlite,
        Self::Itdb,
        Self::Ase,
        Self::Aseprite,
        Self::Dcm,
        Self::Dcr,
        Self::Dng,
        Self::Dpx,
        Self::Exr,
        Self::Fits,
        Self::G3,
        Self::Group4,
        Self::J2c,
        Self::J2k,
        Self::Jp2,
        Self::Jpc,
        Self::Jpm,
        Self::Jps,
        Self::Jpt,
        Self::Mpo,
        Self::Pct,
        Self::Pcx,
        Self::Pdb,
        Self::Pfm,
        Self::Psb,
        Self::Ptif,
        Self::Ras,
        Self::Rgb,
        Self::Sf3,
        Self::Sgi,
        Self::Sti,
        Self::Vst,
        Self::Wbmp,
        Self::Xbm,
        Self::Xpm,
        Self::Ani,
        Self::Cur,
        Self::Icns,
        Self::Kra,
        Self::Krz,
        Self::Xcf,
        Self::Eps,
        Self::Ps,
        Self::Epi,
        Self::Ai,
        Self::Xps,
        Self::Pcl,
        Self::Pfa,
        Self::Pfb,
        Self::Man,
        Self::AsciiDoc,
        Self::Bibtex,
        Self::Bits,
        Self::Creole,
        Self::Djot,
        Self::DokuWiki,
        Self::EndNoteXml,
        Self::Fb2,
        Self::Fodt,
        Self::Haddock,
        Self::Ipynb,
        Self::Jira,
        Self::Mdoc,
        Self::Muse,
        Self::Opml,
        Self::Org,
        Self::Pod,
        Self::Ris,
        Self::Rst,
        Self::T2t,
        Self::Textile,
        Self::TikiWiki,
        Self::Twiki,
        Self::Vimwiki,
        Self::Wiki,
        Self::Pkm,
        Self::Piskel,
        Self::Brarchive,
        Self::Mobi,
        Self::Azw3,
        Self::Jb2,
        Self::Vtf,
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
        Self::Musicxml,
        Self::Mxl,
        Self::Pgn,
        Self::Fen,
        Self::Wasm,
        Self::Wat,
        Self::Gmd,
        Self::Gmd2,
        Self::Gdlvl,
        Self::Wad,
        Self::Qoa,
        Self::Exe,
        Self::Level,
        Self::ThreeMf,
        Self::Stl,
        Self::Glb,
        Self::Obj,
        Self::Fbx,
        Self::Gltf,
        Self::Dae,
        Self::Ply,
        Self::Bbmodel,
        Self::Ecmap,
        Self::Cmap,
        Self::Puzzle,
        Self::Molecule,
        Self::Flo,
        Self::Wld,
        Self::Bsor,
        Self::Sb3,
        Self::Hwpx,
        Self::Jxr,
        Self::Bat,
        Self::Sh,
        Self::C,
        Self::Cpp,
        Self::Asm,
        Self::Typst,
        Self::Dem,
        Self::Mbr,
        Self::Gpt,
        Self::Vhd,
        Self::Vhdx,
        Self::Vmdk,
        Self::Vdi,
        Self::Qcow,
        Self::Dmg,
        Self::Bruh,
        Self::Lrc,
        Self::Xspf,
        Self::OpenSshKey,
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
            Self::Pnm => "PNM image",
            Self::Tga => "Truevision Targa image",
            Self::Qoi => "Quite OK Image",
            Self::Hdr => "Radiance HDR image",
            Self::Farbfeld => "Farbfeld image",
            Self::Dds => "Microsoft DirectDraw Surface",
            Self::Svg => "Scalable Vector Graphics",
            Self::Avif => "AV1 Image File Format",
            Self::Heic => "High Efficiency Image Format",
            Self::Apng => "Animated Portable Network Graphics",
            Self::Jxl => "JPEG XL (ISO/IEC 18181)",
            Self::Jng => "JPEG Network Graphics",
            Self::Psd => "Adobe Photoshop bitmap",
            Self::Rpgmvp => "RPG Maker MV PNG (RPGMVP)",
            Self::Text => "Plain Text",
            Self::Csv => "Comma Separated Values",
            Self::Json => "JavaScript Object Notation",
            Self::Xml => "Extensible Markup Language",
            Self::Yaml => "YAML Ain't Markup Language",
            Self::Toml => "Tom's Obvious, Minimal Language",
            Self::Pdf => "Portable Document Format",
            Self::Wav => "Waveform Audio File Format",
            Self::Mp3 => "MP3 Audio",
            Self::Flac => "Free Lossless Audio Codec",
            Self::Ogg => "Ogg Audio",
            Self::Opus => "Ogg Opus",
            Self::M4a => "MPEG-4 Audio",
            Self::Aac => "raw ADTS AAC (Advanced Audio Coding)",
            Self::Aiff => "Audio IFF",
            Self::Ac3 => "raw AC-3",
            Self::Audio => "Audio file",
            Self::Video => "Video",
            Self::Archive => "Archive file",
            Self::Rar => "RAR archive",
            Self::SevenZip => "7z archive",
            Self::Ttf => "TrueType Font",
            Self::Otf => "OpenType Font",
            Self::Woff => "Web Open Font Format",
            Self::Woff2 => "Web Open Font Format 2.0",
            Self::Docx => "WordprocessingML Document",
            Self::Xlsx => "SpreadsheetML Workbook",
            Self::Xls => "Excel 97 workbook",
            Self::Pptx => "PresentationML Presentation",
            Self::Odt => "OpenDocument Text",
            Self::Ods => "OpenDocument Spreadsheet",
            Self::Epub => "Electronic Publication",
            Self::Rtf => "Rich Text Format",
            Self::Latex => "LaTeX",
            Self::Html => "Hypertext Markup Language",
            Self::Markdown => "Markdown Document",
            Self::Json5 => "JSON5",
            Self::Jsonc => "JSON Comments",
            Self::Ini => "Initialization file",
            Self::Jsonl => "JSON Lines",
            Self::Bson => "Binary JSON",
            Self::Toon => "Token-Oriented Object Notation",
            Self::Pbf => "Protobuf Binary Format",
            Self::Lang => "Minecraft Language Localization File",
            Self::Css => "CSS Stylesheet",
            Self::Odp => "OpenDocument Presentation",
            Self::Har => "HTTP Archive",
            Self::Sqlite => "SQLite3",
            Self::Itdb => "iTunes Database",
            Self::Ase => "Aseprite Sprite Format",
            Self::Aseprite => "Aseprite Sprite Format",
            Self::Dcm => "Digital Imaging and Communications in Medicine image",
            Self::Dcr => "Kodak Digital Camera Raw Format",
            Self::Dng => "Digital Negative Raw Format",
            Self::Dpx => "SMPTE 268M-2003 (DPX 2.0)",
            Self::Exr => "High Dynamic-range (HDR)",
            Self::Fits => "Flexible Image Transport System",
            Self::G3 => "Group 3 FAX",
            Self::Group4 => "Raw CCITT Group4",
            Self::J2c => "JPEG-2000 Code Stream Syntax",
            Self::J2k => "JPEG-2000 Code Stream Syntax",
            Self::Jp2 => "JPEG-2000 File Format Syntax",
            Self::Jpc => "JPEG-2000 Code Stream Syntax",
            Self::Jpm => "JPEG-2000 File Format Syntax",
            Self::Jps => "Joint Photographic Experts Group JFIF",
            Self::Jpt => "JPEG-2000 File Format Syntax",
            Self::Mpo => "Multi-Picture Object",
            Self::Pct => "Apple Macintosh QuickDraw/PICT",
            Self::Pcx => "ZSoft IBM PC Paintbrush",
            Self::Pdb => "Palm Database ImageViewer Format",
            Self::Pfm => "Portable float format",
            Self::Psb => "Adobe Large Document Format",
            Self::Ptif => "Pyramid encoded TIFF",
            Self::Ras => "SUN Rasterfile",
            Self::Rgb => "Raw red, green, and blue samples",
            Self::Sf3 => "Simple File Format Family Images",
            Self::Sgi => "Irix RGB image",
            Self::Sti => "Sinar CaptureShop Raw Format",
            Self::Vst => "Microsoft Visio Template",
            Self::Wbmp => "Wireless Bitmap (level 0) image",
            Self::Xbm => "X Windows system bitmap (black and white)",
            Self::Xpm => "X Windows system pixmap (color)",
            Self::Ani => "Microsoft Windows ANI",
            Self::Cur => "Microsoft Windows CUR",
            Self::Icns => "Apple Icon Image",
            Self::Kra => "Krita Raster Archive (KRA)",
            Self::Krz => "Krita Raster Archive (krz)",
            Self::Xcf => "eXperimental Computing Facility (GIMP)",
            Self::Eps => "Encapsulated PostScript",
            Self::Ps => "PostScript",
            Self::Epi => "Encapsulated PostScript Interchange format",
            Self::Ai => "Adobe Illustrator CS2",
            Self::Xps => "Microsoft XML Paper Specification",
            Self::Pcl => "Printer Control Language",
            Self::Pfa => "Postscript Type 1 font (ASCII)",
            Self::Pfb => "Postscript Type 1 font (binary)",
            Self::Man => "roff man page",
            Self::AsciiDoc => "AsciiDoc document",
            Self::Bibtex => "BibTeX bibliography",
            Self::Bits => "BITS XML (JATS)",
            Self::Creole => "Creole 1.0 markup",
            Self::Djot => "Djot markup",
            Self::DokuWiki => "DokuWiki markup",
            Self::EndNoteXml => "EndNote XML bibliography",
            Self::Fb2 => "FictionBook2 ebook",
            Self::Fodt => "Flat OpenDocument text",
            Self::Haddock => "Haddock markup",
            Self::Ipynb => "Jupyter notebook",
            Self::Jira => "Jira wiki markup",
            Self::Mdoc => "mdoc manual page",
            Self::Muse => "Muse markup",
            Self::Opml => "OPML outline",
            Self::Org => "Org mode document",
            Self::Pod => "Perl POD",
            Self::Ris => "RIS bibliography",
            Self::Rst => "reStructuredText",
            Self::T2t => "txt2tags",
            Self::Textile => "Textile markup",
            Self::TikiWiki => "TikiWiki markup",
            Self::Twiki => "TWiki markup",
            Self::Vimwiki => "Vimwiki markup",
            Self::Wiki => "MediaWiki markup",
            Self::Pkm => "Portable arbitrary map (CMYK)",
            Self::Piskel => "Piskel sprite",
            Self::Brarchive => "Minecraft Bedrock archive",
            Self::Mobi => "Mobipocket e-book",
            Self::Azw3 => "Amazon Kindle Format 8",
            Self::Jb2 => "JBIG2 image",
            Self::Vtf => "Valve Texture Format image",
            Self::Rgba => "Raw RGBA image",
            Self::Apf => "Aperture Picture Format image",
            Self::Otb => "Over The Air bitmap image",
            Self::Nbt => "Minecraft NBT data",
            Self::Snbt => "Minecraft SNBT data",
            Self::Schematic => "Minecraft schematic",
            Self::Schem => "Sponge schematic",
            Self::Litematic => "Litematica schematic",
            Self::Mcmap => "Minecraft map file",
            Self::Mid => "MIDI audio",
            Self::Rtttl => "RTTTL ringtone",
            Self::Grub => "GRUB init tune",
            Self::Musicxml => "MusicXML document",
            Self::Mxl => "Compressed MusicXML",
            Self::Pgn => "Portable Game Notation",
            Self::Fen => "Forsyth-Edwards Notation",
            Self::Wasm => "WebAssembly binary",
            Self::Wat => "WebAssembly text",
            Self::Gmd => "Geometry Dash level",
            Self::Gmd2 => "Geometry Dash level archive",
            Self::Gdlvl => "Geometry Dash compressed level",
            Self::Wad => "Doom WAD archive",
            Self::Qoa => "Quite OK Audio",
            Self::Exe => "Windows executable",
            Self::Level => "Pâquerette Down the Bunburrows level",
            Self::ThreeMf => "3D Manufacturing Format",
            Self::Stl => "Stereolithography",
            Self::Glb => "GL Transmission Format Binary",
            Self::Obj => "Wavefront OBJ",
            Self::Fbx => "Autodesk FBX",
            Self::Gltf => "GL Transmission Format",
            Self::Dae => "COLLADA",
            Self::Ply => "Polygon File Format",
            Self::Bbmodel => "Blockbench Project",
            Self::Ecmap => "Editable Celaria Map",
            Self::Cmap => "Celaria Map",
            Self::Puzzle => "Opus Magnum puzzle",
            Self::Molecule => "Opus Magnum molecule",
            Self::Flo => "Flo Audio",
            Self::Wld => "Terraria World",
            Self::Bsor => "Beat Saber Open Replay",
            Self::Sb3 => "Scratch 3 Project",
            Self::Hwpx => "Hancom Office Hangul Document",
            Self::Jxr => "JPEG XR",
            Self::Bat => "Windows Batch file",
            Self::Sh => "Shell Script",
            Self::C => "C Source File",
            Self::Cpp => "C++ Source File",
            Self::Asm => "Assembly Source File",
            Self::Typst => "Typst Document",
            Self::Dem => "Portal 2 Demo File",
            Self::Mbr => "Master Boot Record",
            Self::Gpt => "GUID Partition Table",
            Self::Vhd => "Virtual Hard Disk",
            Self::Vhdx => "Hyper-V Virtual Hard Disk v2",
            Self::Vmdk => "VMware Virtual Machine Disk",
            Self::Vdi => "VirtualBox Virtual Disk Image",
            Self::Qcow => "QEMU QCOW2 Disk Image",
            Self::Dmg => "Apple Disk Image",
            Self::Bruh => "BRUH Image",
            Self::Lrc => "LRC lyrics",
            Self::Xspf => "XML Shareable Playlist Format",
            Self::OpenSshKey => "OpenSSH private key",
            Self::Any => "Any file",
            Self::Mixed => "Mixed formats",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Png => "Portable Network Graphics",
            Self::Jpeg => "Joint Photographic Experts Group JFIF",
            Self::Webp => "WebP",
            Self::Gif => "CompuServe Graphics Interchange Format (GIF)",
            Self::Bmp => "Microsoft Windows bitmap image",
            Self::Tiff => "Tagged Image File Format",
            Self::Ico => "Microsoft Windows ICO",
            Self::Pnm => "PNM, PBM, PGM, PPM, or PAM image",
            Self::Tga => "Truevision Targa image",
            Self::Qoi => "Quite OK Image",
            Self::Hdr => "Radiance HDR image",
            Self::Farbfeld => "Farbfeld image",
            Self::Dds => "Microsoft DirectDraw Surface",
            Self::Svg => "Scalable Vector Graphics",
            Self::Avif => "AV1 Image File Format",
            Self::Heic => "High Efficiency Image Format",
            Self::Apng => "Animated Portable Network Graphics",
            Self::Jxl => "JPEG XL (ISO/IEC 18181)",
            Self::Jng => "JPEG Network Graphics",
            Self::Psd => "Adobe Photoshop bitmap",
            Self::Rpgmvp => "RPG Maker MV PNG (RPGMVP)",
            Self::Text => "Plain Text and text encodings",
            Self::Csv => "Comma Separated Values",
            Self::Json => "JavaScript Object Notation",
            Self::Xml => "Extensible Markup Language",
            Self::Yaml => "YAML Ain't Markup Language",
            Self::Toml => "Tom's Obvious, Minimal Language",
            Self::Pdf => "Portable Document Format",
            Self::Wav => "Waveform Audio File Format",
            Self::Mp3 => "MP3 Audio",
            Self::Flac => "Free Lossless Audio Codec",
            Self::Ogg => "Ogg Audio",
            Self::Opus => "Ogg Opus",
            Self::M4a => "MPEG-4 Audio or ALAC audio",
            Self::Aac => "raw ADTS AAC (Advanced Audio Coding)",
            Self::Aiff => "Audio IFF",
            Self::Ac3 => "raw AC-3 or raw E-AC-3",
            Self::Audio => {
                "AMR, AAX, CAF, APE, WV, TTA, DTS, MP2, MKA, AC-4 audio or tracker modules"
            }
            Self::Video => {
                "MP4, MOV, MKV, WebM, AVI, WMV, MPEG, FLV, 3GP, TS, MXF, or raw video bitstreams"
            }
            Self::Archive => {
                "ZIP, TAR, compressed TAR, other archive containers, and filesystem images (ext, FAT, NTFS, HFS+, APFS, SquashFS, CramFS, UDF)"
            }
            Self::Rar => "RAR version 4 or 5; extraction and re-packing only",
            Self::SevenZip => "7z; extraction, re-packing and creation",
            Self::Ttf => "TrueType Font",
            Self::Otf => "OpenType Font",
            Self::Woff => "Web Open Font Format",
            Self::Woff2 => "Web Open Font Format 2.0",
            Self::Docx => "WordprocessingML Document",
            Self::Xlsx => "SpreadsheetML Workbook",
            Self::Xls => "Binary Excel workbook (BIFF8)",
            Self::Pptx => "PresentationML Presentation",
            Self::Odt => "OpenDocument Text",
            Self::Ods => "OpenDocument Spreadsheet",
            Self::Epub => "Electronic Publication",
            Self::Rtf => "Rich Text Format",
            Self::Latex => "LaTeX",
            Self::Html => "Hypertext Markup Language",
            Self::Markdown => "Markdown Document",
            Self::Json5 => "JSON5",
            Self::Jsonc => "JSON Comments",
            Self::Ini => "Initialization file",
            Self::Jsonl => "JSON Lines",
            Self::Bson => "Binary JSON",
            Self::Toon => "Token-Oriented Object Notation",
            Self::Pbf => "Protobuf Binary Format",
            Self::Lang => "Minecraft Language Localization File",
            Self::Css => "CSS, LESS, or SCSS Stylesheet",
            Self::Odp => "OpenDocument Presentation",
            Self::Har => "HTTP Archive",
            Self::Sqlite => "SQLite3",
            Self::Itdb => "iTunes Database",
            Self::Ase => "Aseprite Sprite Format",
            Self::Aseprite => "Aseprite Sprite Format",
            Self::Dcm => "Digital Imaging and Communications in Medicine image",
            Self::Dcr => "Kodak Digital Camera Raw Format",
            Self::Dng => "Digital Negative Raw Format",
            Self::Dpx => "SMPTE 268M-2003 (DPX 2.0)",
            Self::Exr => "High Dynamic-range (HDR)",
            Self::Fits => "Flexible Image Transport System",
            Self::G3 => "Group 3 FAX",
            Self::Group4 => "Raw CCITT Group4",
            Self::J2c => "JPEG-2000 Code Stream Syntax",
            Self::J2k => "JPEG-2000 Code Stream Syntax",
            Self::Jp2 => "JPEG-2000 File Format Syntax",
            Self::Jpc => "JPEG-2000 Code Stream Syntax",
            Self::Jpm => "JPEG-2000 File Format Syntax",
            Self::Jps => "Joint Photographic Experts Group JFIF",
            Self::Jpt => "JPEG-2000 File Format Syntax",
            Self::Mpo => "Multi-Picture Object",
            Self::Pct => "Apple Macintosh QuickDraw/PICT",
            Self::Pcx => "ZSoft IBM PC Paintbrush",
            Self::Pdb => "Palm Database ImageViewer Format",
            Self::Pfm => "Portable float format",
            Self::Psb => "Adobe Large Document Format",
            Self::Ptif => "Pyramid encoded TIFF",
            Self::Ras => "SUN Rasterfile",
            Self::Rgb => "Raw red, green, and blue samples",
            Self::Sf3 => "Simple File Format Family Images",
            Self::Sgi => "Irix RGB image",
            Self::Sti => "Sinar CaptureShop Raw Format",
            Self::Vst => "Microsoft Visio Template",
            Self::Wbmp => "Wireless Bitmap (level 0) image",
            Self::Xbm => "X Windows system bitmap (black and white)",
            Self::Xpm => "X Windows system pixmap (color)",
            Self::Ani => "Microsoft Windows ANI",
            Self::Cur => "Microsoft Windows CUR",
            Self::Icns => "Apple Icon Image",
            Self::Kra => "Krita Raster Archive (KRA)",
            Self::Krz => "Krita Raster Archive (krz)",
            Self::Xcf => "eXperimental Computing Facility (GIMP)",
            Self::Eps => "Encapsulated PostScript",
            Self::Ps => "PostScript",
            Self::Epi => "Encapsulated PostScript Interchange format",
            Self::Ai => "Adobe Illustrator CS2",
            Self::Xps => "Microsoft XML Paper Specification",
            Self::Pcl => "Printer Control Language",
            Self::Pfa => "Postscript Type 1 font (ASCII)",
            Self::Pfb => "Postscript Type 1 font (binary)",
            Self::Man => "roff man page",
            Self::AsciiDoc => "AsciiDoc document",
            Self::Bibtex => "BibTeX bibliography",
            Self::Bits => "BITS XML, alias for JATS",
            Self::Creole => "Creole 1.0 wiki markup",
            Self::Djot => "Djot markup",
            Self::DokuWiki => "DokuWiki markup",
            Self::EndNoteXml => "EndNote XML bibliography",
            Self::Fb2 => "FictionBook2 ebook",
            Self::Fodt => "Flat OpenDocument text document",
            Self::Haddock => "Haddock markup",
            Self::Ipynb => "Jupyter notebook",
            Self::Jira => "Jira/Confluence wiki markup",
            Self::Mdoc => "mdoc manual page markup",
            Self::Muse => "Emacs Muse markup",
            Self::Opml => "Outline Processor Markup Language",
            Self::Org => "Emacs Org mode",
            Self::Pod => "Perl Plain Old Documentation",
            Self::Ris => "Research Information Systems bibliography",
            Self::Rst => "reStructuredText",
            Self::T2t => "txt2tags markup",
            Self::Textile => "Textile markup",
            Self::TikiWiki => "TikiWiki markup",
            Self::Twiki => "TWiki markup",
            Self::Vimwiki => "Vimwiki markup",
            Self::Wiki => "MediaWiki markup",
            Self::Pkm => "Portable arbitrary map (CMYK)",
            Self::Piskel => "Piskel sprite save file (PNG+JSON)",
            Self::Brarchive => "Minecraft Bedrock archive",
            Self::Mobi => "Mobipocket e-book (PalmDOC/MOBI 6)",
            Self::Azw3 => "Amazon Kindle Format 8 (KF8)",
            Self::Jb2 => "Joint Bi-level Image experts Group (JBIG2)",
            Self::Vtf => "Valve Texture Format texture",
            Self::Rgba => "Raw red, green, blue, and alpha samples",
            Self::Apf => "Aperture Picture Format image",
            Self::Otb => "Over The Air bitmap image",
            Self::Nbt => "Minecraft Named Binary Tag",
            Self::Snbt => "Minecraft String Named Binary Tag",
            Self::Schematic => "Minecraft classic schematic",
            Self::Schem => "Sponge schematic",
            Self::Litematic => "Litematica schematic",
            Self::Mcmap => "Minecraft map file",
            Self::Mid => "Musical Instrument Digital Interface",
            Self::Rtttl => "Nokia Ring Tone Text Transfer Language",
            Self::Grub => "GRUB init tune",
            Self::Musicxml => "MusicXML score",
            Self::Mxl => "Compressed MusicXML score",
            Self::Pgn => "Portable Game Notation",
            Self::Fen => "Forsyth-Edwards Notation",
            Self::Wasm => "WebAssembly binary",
            Self::Wat => "WebAssembly text",
            Self::Gmd => "Geometry Dash level",
            Self::Gmd2 => "Geometry Dash level archive",
            Self::Gdlvl => "Geometry Dash compressed level",
            Self::Wad => "Doom WAD archive",
            Self::Qoa => "Quite OK Audio",
            Self::Exe => "Windows Portable Executable",
            Self::Level => "Pâquerette Down the Bunburrows level",
            Self::ThreeMf => "3D Manufacturing Format (3MF) mesh package",
            Self::Stl => "Stereolithography (STL) triangle mesh",
            Self::Glb => "GL Transmission Format Binary (GLB)",
            Self::Obj => "Wavefront OBJ mesh",
            Self::Fbx => "Autodesk FBX scene, ASCII or binary",
            Self::Gltf => "GL Transmission Format (glTF)",
            Self::Dae => "COLLADA (DAE) XML scene",
            Self::Ply => "Polygon File Format (PLY) mesh",
            Self::Bbmodel => "Blockbench project",
            Self::Ecmap => "Editable Celaria map",
            Self::Cmap => "Celaria map",
            Self::Puzzle => "Opus Magnum puzzle",
            Self::Molecule => "Opus Magnum molecule",
            Self::Flo => "Flo audio",
            Self::Wld => "Terraria world",
            Self::Bsor => "Beat Saber Open Replay",
            Self::Sb3 => "Scratch 3 project",
            Self::Hwpx => "Hancom Office Hangul document",
            Self::Jxr => "JPEG XR image",
            Self::Bat => "Windows batch file",
            Self::Sh => "Shell script",
            Self::C => "C source file",
            Self::Cpp => "C++ source file",
            Self::Asm => "Assembly source file",
            Self::Typst => "Typst document",
            Self::Dem => "Portal 2 / Source engine demo",
            Self::Mbr => "Master Boot Record partition table",
            Self::Gpt => "GUID Partition Table",
            Self::Vhd => "Microsoft Virtual Hard Disk",
            Self::Vhdx => "Hyper-V Virtual Hard Disk v2",
            Self::Vmdk => "VMware Virtual Machine Disk",
            Self::Vdi => "VirtualBox Virtual Disk Image",
            Self::Qcow => "QEMU QCOW2 disk image",
            Self::Dmg => "Apple Disk Image (UDIF)",
            Self::Bruh => "BRUH Image",
            Self::Lrc => "LRC lyrics",
            Self::Xspf => "XML Shareable Playlist Format",
            Self::OpenSshKey => "OpenSSH private key",
            Self::Any | Self::Mixed => "Archive creation only",
        }
    }

    pub fn extension_label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPG",
            Self::Webp => "WEBP",
            Self::Gif => "GIF",
            Self::Bmp => "BMP",
            Self::Tiff => "TIFF",
            Self::Ico => "ICO",
            Self::Pnm => "PNM",
            Self::Tga => "TGA",
            Self::Qoi => "QOI",
            Self::Hdr => "HDR",
            Self::Farbfeld => "FF",
            Self::Dds => "DDS",
            Self::Svg => "SVG",
            Self::Avif => "AVIF",
            Self::Heic => "HEIC",
            Self::Apng => "APNG",
            Self::Jxl => "JXL",
            Self::Jng => "JNG",
            Self::Psd => "PSD",
            Self::Rpgmvp => "RPGMVP",
            Self::Text => "TXT",
            Self::Csv => "CSV",
            Self::Json => "JSON",
            Self::Xml => "XML",
            Self::Yaml => "YAML",
            Self::Toml => "TOML",
            Self::Pdf => "PDF",
            Self::Wav => "WAV",
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC",
            Self::Ogg => "OGG",
            Self::Opus => "OPUS",
            Self::M4a => "M4A",
            Self::Aac => "AAC",
            Self::Aiff => "AIFF",
            Self::Ac3 => "AC3",
            Self::Audio => "AUDIO",
            Self::Video => "VIDEO",
            Self::Archive => "ARCHIVE",
            Self::Rar => "RAR",
            Self::SevenZip => "7Z",
            Self::Ttf => "TTF",
            Self::Otf => "OTF",
            Self::Woff => "WOFF",
            Self::Woff2 => "WOFF2",
            Self::Docx => "DOCX",
            Self::Xlsx => "XLSX",
            Self::Xls => "XLS",
            Self::Pptx => "PPTX",
            Self::Odt => "ODT",
            Self::Ods => "ODS",
            Self::Epub => "EPUB",
            Self::Rtf => "RTF",
            Self::Latex => "TEX",
            Self::Html => "HTML",
            Self::Markdown => "MD",
            Self::Json5 => "JSON5",
            Self::Jsonc => "JSONC",
            Self::Ini => "INI",
            Self::Jsonl => "JSONL",
            Self::Bson => "BSON",
            Self::Toon => "TOON",
            Self::Pbf => "PBF",
            Self::Lang => "LANG",
            Self::Css => "CSS",
            Self::Odp => "ODP",
            Self::Har => "HAR",
            Self::Sqlite => "DB",
            Self::Itdb => "ITDB",
            Self::Ase => "ASE",
            Self::Aseprite => "ASEPRITE",
            Self::Dcm => "DCM",
            Self::Dcr => "DCR",
            Self::Dng => "DNG",
            Self::Dpx => "DPX",
            Self::Exr => "EXR",
            Self::Fits => "FITS",
            Self::G3 => "G3",
            Self::Group4 => "GROUP4",
            Self::J2c => "J2C",
            Self::J2k => "J2K",
            Self::Jp2 => "JP2",
            Self::Jpc => "JPC",
            Self::Jpm => "JPM",
            Self::Jps => "JPS",
            Self::Jpt => "JPT",
            Self::Mpo => "MPO",
            Self::Pct => "PCT",
            Self::Pcx => "PCX",
            Self::Pdb => "PDB",
            Self::Pfm => "PFM",
            Self::Psb => "PSB",
            Self::Ptif => "PTIF",
            Self::Ras => "RAS",
            Self::Rgb => "RGB",
            Self::Sf3 => "SF3",
            Self::Sgi => "SGI",
            Self::Sti => "STI",
            Self::Vst => "VST",
            Self::Wbmp => "WBMP",
            Self::Xbm => "XBM",
            Self::Xpm => "XPM",
            Self::Ani => "ANI",
            Self::Cur => "CUR",
            Self::Icns => "ICNS",
            Self::Kra => "KRA",
            Self::Krz => "KRZ",
            Self::Xcf => "XCF",
            Self::Eps => "EPS",
            Self::Ps => "PS",
            Self::Epi => "EPI",
            Self::Ai => "AI",
            Self::Xps => "XPS",
            Self::Pcl => "PCL",
            Self::Pfa => "PFA",
            Self::Pfb => "PFB",
            Self::Man => "1",
            Self::AsciiDoc => "ADOC",
            Self::Bibtex => "BIB",
            Self::Bits => "BITS",
            Self::Creole => "CREOLE",
            Self::Djot => "DJ",
            Self::DokuWiki => "DOKUWIKI",
            Self::EndNoteXml => "ENDNOTEXML",
            Self::Fb2 => "FB2",
            Self::Fodt => "FODT",
            Self::Haddock => "HADDOCK",
            Self::Ipynb => "IPYNB",
            Self::Jira => "JIRA",
            Self::Mdoc => "MDOC",
            Self::Muse => "MUSE",
            Self::Opml => "OPML",
            Self::Org => "ORG",
            Self::Pod => "POD",
            Self::Ris => "RIS",
            Self::Rst => "RST",
            Self::T2t => "T2T",
            Self::Textile => "TEXTILE",
            Self::TikiWiki => "TIKIWIKI",
            Self::Twiki => "TWIKI",
            Self::Vimwiki => "VIMWIKI",
            Self::Wiki => "WIKI",
            Self::Pkm => "PKM",
            Self::Piskel => "PISKEL",
            Self::Brarchive => "BRARCHIVE",
            Self::Mobi => "MOBI",
            Self::Azw3 => "AZW3",
            Self::Jb2 => "JB2",
            Self::Vtf => "VTF",
            Self::Rgba => "RGBA",
            Self::Apf => "APF",
            Self::Otb => "OTB",
            Self::Nbt => "NBT",
            Self::Snbt => "SNBT",
            Self::Schematic => "SCHEMATIC",
            Self::Schem => "SCHEM",
            Self::Litematic => "LITEMATIC",
            Self::Mcmap => "DAT",
            Self::Mid => "MID",
            Self::Rtttl => "RTTTL",
            Self::Grub => "GRUB",
            Self::Musicxml => "MUSICXML",
            Self::Mxl => "MXL",
            Self::Pgn => "PGN",
            Self::Fen => "FEN",
            Self::Wasm => "WASM",
            Self::Wat => "WAT",
            Self::Gmd => "GMD",
            Self::Gmd2 => "GMD2",
            Self::Gdlvl => "GDLVL",
            Self::Wad => "WAD",
            Self::Qoa => "QOA",
            Self::Exe => "EXE",
            Self::Level => "LEVEL",
            Self::ThreeMf => "3MF",
            Self::Stl => "STL",
            Self::Glb => "GLB",
            Self::Obj => "OBJ",
            Self::Fbx => "FBX",
            Self::Gltf => "GLTF",
            Self::Dae => "DAE",
            Self::Ply => "PLY",
            Self::Bbmodel => "BBMODEL",
            Self::Ecmap => "ECMAP",
            Self::Cmap => "CMAP",
            Self::Puzzle => "PUZZLE",
            Self::Molecule => "MOLECULE",
            Self::Flo => "FLO",
            Self::Wld => "WLD",
            Self::Bsor => "BSOR",
            Self::Sb3 => "SB3",
            Self::Hwpx => "HWPX",
            Self::Jxr => "JXR",
            Self::Bat => "BAT",
            Self::Sh => "SH",
            Self::C => "C",
            Self::Cpp => "CPP",
            Self::Asm => "S",
            Self::Typst => "TYP",
            Self::Dem => "DEM",
            Self::Mbr => "MBR",
            Self::Gpt => "GPT",
            Self::Vhd => "VHD",
            Self::Vhdx => "VHDX",
            Self::Vmdk => "VMDK",
            Self::Vdi => "VDI",
            Self::Qcow => "QCOW",
            Self::Dmg => "DMG",
            Self::Bruh => "BRUH",
            Self::Lrc => "LRC",
            Self::Xspf => "XSPF",
            Self::OpenSshKey => "KEY",
            Self::Any => "ANY",
            Self::Mixed => "MIXED",
        }
    }

    pub fn canonical_extension(self) -> Option<&'static str> {
        Some(match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Ico => "ico",
            Self::Pnm => "pnm",
            Self::Tga => "tga",
            Self::Qoi => "qoi",
            Self::Hdr => "hdr",
            Self::Farbfeld => "ff",
            Self::Dds => "dds",
            Self::Svg => "svg",
            Self::Avif => "avif",
            Self::Heic => "heic",
            Self::Apng => "apng",
            Self::Jxl => "jxl",
            Self::Jng => "jng",
            Self::Psd => "psd",
            Self::Rpgmvp => "rpgmvp",
            Self::Text => "txt",
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xml => "xml",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Pdf => "pdf",
            Self::Wav => "wav",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::M4a => "m4a",
            Self::Aac => "aac",
            Self::Aiff => "aiff",
            Self::Ac3 => "ac3",
            Self::Audio => "amr",
            Self::Video => "mp4",
            Self::Archive => "zip",
            Self::Rar => "rar",
            Self::SevenZip => "7z",
            Self::Ttf => "ttf",
            Self::Otf => "otf",
            Self::Woff => "woff",
            Self::Woff2 => "woff2",
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Xls => "xls",
            Self::Pptx => "pptx",
            Self::Odt => "odt",
            Self::Ods => "ods",
            Self::Epub => "epub",
            Self::Rtf => "rtf",
            Self::Latex => "tex",
            Self::Html => "html",
            Self::Markdown => "md",
            Self::Json5 => "json5",
            Self::Jsonc => "jsonc",
            Self::Ini => "ini",
            Self::Jsonl => "jsonl",
            Self::Bson => "bson",
            Self::Toon => "toon",
            Self::Pbf => "pbf",
            Self::Lang => "lang",
            Self::Css => "css",
            Self::Odp => "odp",
            Self::Har => "har",
            Self::Sqlite => "db",
            Self::Itdb => "itdb",
            Self::Ase => "ase",
            Self::Aseprite => "aseprite",
            Self::Dcm => "dcm",
            Self::Dcr => "dcr",
            Self::Dng => "dng",
            Self::Dpx => "dpx",
            Self::Exr => "exr",
            Self::Fits => "fits",
            Self::G3 => "g3",
            Self::Group4 => "group4",
            Self::J2c => "j2c",
            Self::J2k => "j2k",
            Self::Jp2 => "jp2",
            Self::Jpc => "jpc",
            Self::Jpm => "jpm",
            Self::Jps => "jps",
            Self::Jpt => "jpt",
            Self::Mpo => "mpo",
            Self::Pct => "pct",
            Self::Pcx => "pcx",
            Self::Pdb => "pdb",
            Self::Pfm => "pfm",
            Self::Psb => "psb",
            Self::Ptif => "ptif",
            Self::Ras => "ras",
            Self::Rgb => "rgb",
            Self::Sf3 => "sf3",
            Self::Sgi => "sgi",
            Self::Sti => "sti",
            Self::Vst => "vst",
            Self::Wbmp => "wbmp",
            Self::Xbm => "xbm",
            Self::Xpm => "xpm",
            Self::Ani => "ani",
            Self::Cur => "cur",
            Self::Icns => "icns",
            Self::Kra => "kra",
            Self::Krz => "krz",
            Self::Xcf => "xcf",
            Self::Eps => "eps",
            Self::Ps => "ps",
            Self::Epi => "epi",
            Self::Ai => "ai",
            Self::Xps => "xps",
            Self::Pcl => "pcl",
            Self::Pfa => "pfa",
            Self::Pfb => "pfb",
            Self::Man => "1",
            Self::AsciiDoc => "adoc",
            Self::Bibtex => "bib",
            Self::Bits => "bits",
            Self::Creole => "creole",
            Self::Djot => "dj",
            Self::DokuWiki => "dokuwiki",
            Self::EndNoteXml => "endnotexml",
            Self::Fb2 => "fb2",
            Self::Fodt => "fodt",
            Self::Haddock => "haddock",
            Self::Ipynb => "ipynb",
            Self::Jira => "jira",
            Self::Mdoc => "mdoc",
            Self::Muse => "muse",
            Self::Opml => "opml",
            Self::Org => "org",
            Self::Pod => "pod",
            Self::Ris => "ris",
            Self::Rst => "rst",
            Self::T2t => "t2t",
            Self::Textile => "textile",
            Self::TikiWiki => "tikiwiki",
            Self::Twiki => "twiki",
            Self::Vimwiki => "vimwiki",
            Self::Wiki => "wiki",
            Self::Pkm => "pkm",
            Self::Piskel => "piskel",
            Self::Brarchive => "brarchive",
            Self::Mobi => "mobi",
            Self::Azw3 => "azw3",
            Self::Jb2 => "jb2",
            Self::Vtf => "vtf",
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
            Self::Musicxml => "musicxml",
            Self::Mxl => "mxl",
            Self::Pgn => "pgn",
            Self::Fen => "fen",
            Self::Wasm => "wasm",
            Self::Wat => "wat",
            Self::Gmd => "gmd",
            Self::Gmd2 => "gmd2",
            Self::Gdlvl => "gdlvl",
            Self::Wad => "wad",
            Self::Qoa => "qoa",
            Self::Exe => "exe",
            Self::Level => "level",
            Self::ThreeMf => "3mf",
            Self::Stl => "stl",
            Self::Glb => "glb",
            Self::Obj => "obj",
            Self::Fbx => "fbx",
            Self::Gltf => "gltf",
            Self::Dae => "dae",
            Self::Ply => "ply",
            Self::Bbmodel => "bbmodel",
            Self::Ecmap => "ecmap",
            Self::Cmap => "cmap",
            Self::Puzzle => "puzzle",
            Self::Molecule => "molecule",
            Self::Flo => "flo",
            Self::Wld => "wld",
            Self::Bsor => "bsor",
            Self::Sb3 => "sb3",
            Self::Hwpx => "hwpx",
            Self::Jxr => "jxr",
            Self::Bat => "bat",
            Self::Sh => "sh",
            Self::C => "c",
            Self::Cpp => "cpp",
            Self::Asm => "s",
            Self::Typst => "typ",
            Self::Dem => "dem",
            Self::Mbr => "mbr",
            Self::Gpt => "gpt",
            Self::Vhd => "vhd",
            Self::Vhdx => "vhdx",
            Self::Vmdk => "vmdk",
            Self::Vdi => "vdi",
            Self::Qcow => "qcow",
            Self::Dmg => "dmg",
            Self::Bruh => "bruh",
            Self::Lrc => "lrc",
            Self::Xspf => "xspf",
            Self::OpenSshKey => "key",
            Self::Any | Self::Mixed => return None,
        })
    }

    pub fn is_image(self) -> bool {
        matches!(
            self,
            Self::Png
                | Self::Jpeg
                | Self::Webp
                | Self::Gif
                | Self::Bmp
                | Self::Tiff
                | Self::Ico
                | Self::Pnm
                | Self::Tga
                | Self::Qoi
                | Self::Hdr
                | Self::Farbfeld
                | Self::Dds
                | Self::Svg
                | Self::Avif
                | Self::Heic
                | Self::Apng
                | Self::Jxl
                | Self::Jng
                | Self::Psd
                | Self::Ase
                | Self::Aseprite
                | Self::Dcm
                | Self::Dcr
                | Self::Dng
                | Self::Dpx
                | Self::Exr
                | Self::Fits
                | Self::G3
                | Self::Group4
                | Self::J2c
                | Self::J2k
                | Self::Jp2
                | Self::Jpc
                | Self::Jpm
                | Self::Jps
                | Self::Jpt
                | Self::Mpo
                | Self::Pct
                | Self::Pcx
                | Self::Pdb
                | Self::Pfm
                | Self::Psb
                | Self::Ptif
                | Self::Ras
                | Self::Rgb
                | Self::Sf3
                | Self::Sgi
                | Self::Sti
                | Self::Vst
                | Self::Wbmp
                | Self::Xbm
                | Self::Xpm
                | Self::Ani
                | Self::Cur
                | Self::Icns
                | Self::Kra
                | Self::Krz
                | Self::Xcf
                | Self::Eps
                | Self::Ps
                | Self::Epi
                | Self::Ai
                | Self::Xps
                | Self::Pcl
                | Self::Pfa
                | Self::Pfb
                | Self::Pkm
                | Self::Piskel
                | Self::Jb2
                | Self::Vtf
                | Self::Rgba
                | Self::Apf
                | Self::Otb
                | Self::Jxr
                | Self::Bruh
        )
    }

    pub fn matches_search(self, term: &str) -> bool {
        term.is_empty()
            || self.label().to_ascii_lowercase().contains(term)
            || self.description().to_ascii_lowercase().contains(term)
            || self.extension_label().to_ascii_lowercase().contains(term)
            || self
                .canonical_extension()
                .is_some_and(|extension| extension.contains(term))
    }
}

pub fn common_format(formats: &[InputFormat]) -> InputFormat {
    let Some((first, rest)) = formats.split_first() else {
        return InputFormat::Any;
    };
    if rest.iter().all(|format| format == first) {
        *first
    } else {
        InputFormat::Mixed
    }
}

pub fn detect(path: &Path) -> InputFormat {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let mut bytes = Vec::with_capacity(SNIFF_BYTES);
    if let Ok(file) = File::open(path) {
        let _ = file.take(SNIFF_BYTES as u64).read_to_end(&mut bytes);
    }
    detect_from_bytes(name, &bytes)
}

fn detect_from_bytes(name: &str, bytes: &[u8]) -> InputFormat {
    let lower_name = name.to_ascii_lowercase();
    for (suffix, format) in [
        (".bruh", InputFormat::Bruh),
        (".lrc", InputFormat::Lrc),
        (".xspf", InputFormat::Xspf),
        (".key", InputFormat::OpenSshKey),
        (".3mf", InputFormat::ThreeMf),
        (".stl", InputFormat::Stl),
        (".glb", InputFormat::Glb),
        (".obj", InputFormat::Obj),
        (".fbx", InputFormat::Fbx),
        (".gltf", InputFormat::Gltf),
        (".dae", InputFormat::Dae),
        (".ply", InputFormat::Ply),
    ] {
        if lower_name.ends_with(suffix) {
            return format;
        }
    }
    // A `.svgz` is gzip-compressed SVG, so the gzip magic would otherwise be
    // claimed by the archive fallback before the extension is read.
    if lower_name.ends_with(".svgz") && bytes.starts_with(&[0x1f, 0x8b]) {
        return InputFormat::Svg;
    }
    // An iTunes library is a SQLite database, so the SQLite magic would
    // otherwise claim `.itdb` before the extension is read.
    if lower_name.ends_with(".itdb") && bytes.starts_with(b"SQLite format 3\0") {
        return InputFormat::Itdb;
    }
    if (lower_name.ends_with(".kra") || lower_name.ends_with(".krz"))
        && bytes.starts_with(b"PK\x03\x04")
    {
        return if lower_name.ends_with(".krz") {
            InputFormat::Krz
        } else {
            InputFormat::Kra
        };
    }
    if (lower_name.ends_with(".dng")
        || lower_name.ends_with(".dcr")
        || lower_name.ends_with(".sti"))
        && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*"))
    {
        return if lower_name.ends_with(".dng") {
            InputFormat::Dng
        } else if lower_name.ends_with(".dcr") {
            InputFormat::Dcr
        } else {
            InputFormat::Sti
        };
    }
    if lower_name.ends_with(".ptif") && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*"))
    {
        return InputFormat::Ptif;
    }
    if (lower_name.ends_with(".jp2")
        || lower_name.ends_with(".j2k")
        || lower_name.ends_with(".j2c")
        || lower_name.ends_with(".jpc")
        || lower_name.ends_with(".jpm")
        || lower_name.ends_with(".jpt"))
        && (bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'j', b'P', b' ', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ]) || bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]))
    {
        return if lower_name.ends_with(".jp2") {
            InputFormat::Jp2
        } else if lower_name.ends_with(".j2k") {
            InputFormat::J2k
        } else if lower_name.ends_with(".j2c") {
            InputFormat::J2c
        } else if lower_name.ends_with(".jpc") {
            InputFormat::Jpc
        } else if lower_name.ends_with(".jpm") {
            InputFormat::Jpm
        } else {
            InputFormat::Jpt
        };
    }
    if lower_name.ends_with(".cur")
        && (bytes.starts_with(&[0, 0, 1, 0]) || bytes.starts_with(&[0, 0, 2, 0]))
    {
        return InputFormat::Cur;
    }
    if (lower_name.ends_with(".jps") || lower_name.ends_with(".mpo"))
        && bytes.starts_with(&[0xff, 0xd8, 0xff])
    {
        return if lower_name.ends_with(".jps") {
            InputFormat::Jps
        } else {
            InputFormat::Mpo
        };
    }
    if (lower_name.ends_with(".eps") || lower_name.ends_with(".ps") || lower_name.ends_with(".epi"))
        && bytes.starts_with(b"%!")
        && !crate::extra_images::is_type1(bytes)
    {
        return if lower_name.ends_with(".eps") {
            InputFormat::Eps
        } else if lower_name.ends_with(".epi") {
            InputFormat::Epi
        } else {
            InputFormat::Ps
        };
    }
    if lower_name.ends_with(".ai") && crate::shared::ai_input_kind(bytes).is_some() {
        return InputFormat::Ai;
    }
    if lower_name.ends_with(".pfa") && crate::extra_images::is_type1(bytes) {
        return InputFormat::Pfa;
    }
    if lower_name.ends_with(".pfb") && bytes.starts_with(&[0x80, 0x01]) {
        return InputFormat::Pfb;
    }
    if lower_name.ends_with(".xps") && bytes.starts_with(b"PK\x03\x04") {
        return InputFormat::Xps;
    }
    if lower_name.ends_with(".pcl") && crate::extra_images::is_pcl(bytes) {
        return InputFormat::Pcl;
    }
    let head = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|position| &bytes[position..])
        .unwrap_or(bytes);
    if head.starts_with(b"<") {
        for (suffix, format) in [
            (".fb2", InputFormat::Fb2),
            (".opml", InputFormat::Opml),
            (".fodt", InputFormat::Fodt),
            (".endnotexml", InputFormat::EndNoteXml),
            (".bits", InputFormat::Bits),
        ] {
            if lower_name.ends_with(suffix) {
                return format;
            }
        }
    }
    if crate::piskel::is_piskel(bytes) {
        return InputFormat::Piskel;
    }
    if crate::brarchive::is_brarchive(bytes) {
        return InputFormat::Brarchive;
    }
    if let Some(format) = crate::mobi::kind(bytes) {
        return format;
    }
    if lower_name.ends_with(".nbt") {
        return InputFormat::Nbt;
    }
    if lower_name.ends_with(".snbt") {
        return InputFormat::Snbt;
    }
    if lower_name.ends_with(".schematic") {
        return InputFormat::Schematic;
    }
    if lower_name.ends_with(".schem") {
        return InputFormat::Schem;
    }
    if lower_name.ends_with(".litematic") {
        return InputFormat::Litematic;
    }
    if lower_name.ends_with(".dat") {
        return InputFormat::Mcmap;
    }
    if lower_name.ends_with(".gmd2") {
        return InputFormat::Gmd2;
    }
    if lower_name.ends_with(".mxl") {
        return InputFormat::Mxl;
    }
    if lower_name.ends_with(".apf") {
        return InputFormat::Apf;
    }
    if lower_name.ends_with(".otb") || lower_name.ends_with(".ota") {
        return InputFormat::Otb;
    }
    if lower_name.ends_with(".rgba") {
        return InputFormat::Rgba;
    }
    if lower_name.ends_with(".vtf") {
        return InputFormat::Vtf;
    }
    if lower_name.ends_with(".level") {
        return InputFormat::Level;
    }
    if lower_name.ends_with(".exe") {
        return InputFormat::Exe;
    }
    if lower_name.ends_with(".sb3") && bytes.starts_with(b"PK\x03\x04") {
        return InputFormat::Sb3;
    }
    if lower_name.ends_with(".hwpx") && bytes.starts_with(b"PK\x03\x04") {
        return InputFormat::Hwpx;
    }
    if let Some(format) = sniff(bytes) {
        return format;
    }
    if lower_name.ends_with(".tar.gz") || lower_name.ends_with(".tgz") {
        return InputFormat::Archive;
    }
    if let Some(format) = from_extension(&lower_name) {
        return format;
    }
    if looks_like_text(bytes) {
        return InputFormat::Text;
    }
    InputFormat::Any
}

fn from_extension(name: &str) -> Option<InputFormat> {
    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => InputFormat::Png,
        "jpg" | "jpeg" => InputFormat::Jpeg,
        "webp" => InputFormat::Webp,
        "gif" | "gif87" => InputFormat::Gif,
        "bmp" => InputFormat::Bmp,
        "tif" | "tiff" => InputFormat::Tiff,
        "ico" => InputFormat::Ico,
        "pnm" | "pbm" | "pgm" | "ppm" | "pam" => InputFormat::Pnm,
        "tga" => InputFormat::Tga,
        "qoi" => InputFormat::Qoi,
        "hdr" => InputFormat::Hdr,
        "ff" => InputFormat::Farbfeld,
        "dds" => InputFormat::Dds,
        "svg" | "svgz" => InputFormat::Svg,
        "avif" => InputFormat::Avif,
        "heic" | "heif" => InputFormat::Heic,
        "apng" => InputFormat::Apng,
        "jxl" => InputFormat::Jxl,
        "jng" => InputFormat::Jng,
        "psd" => InputFormat::Psd,
        "rpgmvp" => InputFormat::Rpgmvp,
        "txt" => InputFormat::Text,
        "csv" | "tsv" => InputFormat::Csv,
        "json" => InputFormat::Json,
        "xml" => InputFormat::Xml,
        "yaml" | "yml" => InputFormat::Yaml,
        "toml" => InputFormat::Toml,
        "pdf" | "pclm" => InputFormat::Pdf,
        "wav" => InputFormat::Wav,
        "mp3" => InputFormat::Mp3,
        "flac" => InputFormat::Flac,
        "ogg" | "oga" => InputFormat::Ogg,
        "opus" => InputFormat::Opus,
        "m4a" | "m4b" | "alac" => InputFormat::M4a,
        "aac" => InputFormat::Aac,
        "aiff" | "aif" => InputFormat::Aiff,
        "ac3" | "eac3" | "ec3" => InputFormat::Ac3,
        "amr" | "amrnb" | "amrwb" | "aax" | "caf" | "ape" | "wv" | "tta" | "dts" | "mp2"
        | "mka" | "ac4" => InputFormat::Audio,
        "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "mpeg" | "mpg" | "av1" | "ivf"
        | "obu" | "ts" | "mts" | "m2ts" | "flv" | "f4v" | "3gp" | "3g2" | "hevc" | "vob"
        | "ogv" | "mxf" | "asf" | "wtv" | "bik" | "mvi" | "m2v" | "mod" | "h264" | "dv"
        | "mjpg" | "mj2" | "vc1" | "vvc" | "avs2" | "avs3" | "cavsvideo" | "dirac" | "dnxhd"
        | "evc" | "h261" | "h263" | "nut" | "nsv" | "rm" | "roq" | "rpl" | "swf"
        | "yuv4mpegpipe" | "gxf" | "mpegvideo" | "mpegtsraw" => InputFormat::Video,
        "zip" | "mrpack" | "tar" | "gz" | "tgz" | "cbz" | "cbt" | "bz2" | "tbz2" | "xz" | "txz"
        | "zst" | "tzst" | "z" | "taz" | "ar" | "arj" | "b64" | "cab" | "chm" | "cpio" | "hex"
        | "ihex" | "iso" | "lha" | "lzh" | "lzma" | "lzma86" | "msi" | "mslz" | "mub" | "pmd"
        | "rpm" | "simg" | "xar" | "wim" | "lpimg" | "nsis" | "apfs" | "cramfs" | "ext" | "fat"
        | "hfs" | "ntfs" | "squashfs" | "udf" => InputFormat::Archive,
        "rar" | "cbr" => InputFormat::Rar,
        "7z" | "cb7" => InputFormat::SevenZip,
        "ttf" => InputFormat::Ttf,
        "otf" => InputFormat::Otf,
        "woff" => InputFormat::Woff,
        "woff2" => InputFormat::Woff2,
        "docx" => InputFormat::Docx,
        "xlsx" => InputFormat::Xlsx,
        "xls" => InputFormat::Xls,
        "pptx" => InputFormat::Pptx,
        "odt" => InputFormat::Odt,
        "ods" => InputFormat::Ods,
        "ttc" | "otc" => InputFormat::Ttf,
        "epub" => InputFormat::Epub,
        "rtf" => InputFormat::Rtf,
        "tex" | "latex" | "ltx" => InputFormat::Latex,
        "html" | "htm" | "xhtml" => InputFormat::Html,
        "md" | "markdown" => InputFormat::Markdown,
        "json5" => InputFormat::Json5,
        "jsonc" => InputFormat::Jsonc,
        "ini" => InputFormat::Ini,
        "jsonl" => InputFormat::Jsonl,
        "bson" => InputFormat::Bson,
        "toon" => InputFormat::Toon,
        "pbf" => InputFormat::Pbf,
        "lang" => InputFormat::Lang,
        "css" | "less" | "scss" => InputFormat::Css,
        "odp" => InputFormat::Odp,
        "har" => InputFormat::Har,
        "db" => InputFormat::Sqlite,
        "itdb" => InputFormat::Itdb,
        "ase" => InputFormat::Ase,
        "aseprite" => InputFormat::Aseprite,
        "dcm" => InputFormat::Dcm,
        "dcr" => InputFormat::Dcr,
        "dng" => InputFormat::Dng,
        "dpx" => InputFormat::Dpx,
        "exr" => InputFormat::Exr,
        "fits" => InputFormat::Fits,
        "g3" => InputFormat::G3,
        "group4" => InputFormat::Group4,
        "j2c" => InputFormat::J2c,
        "j2k" => InputFormat::J2k,
        "jp2" => InputFormat::Jp2,
        "jpc" => InputFormat::Jpc,
        "jpm" => InputFormat::Jpm,
        "jps" => InputFormat::Jps,
        "jpt" => InputFormat::Jpt,
        "mpo" => InputFormat::Mpo,
        "pct" => InputFormat::Pct,
        "pcx" => InputFormat::Pcx,
        "pdb" => InputFormat::Pdb,
        "pfm" => InputFormat::Pfm,
        "psb" => InputFormat::Psb,
        "ptif" => InputFormat::Ptif,
        "ras" => InputFormat::Ras,
        "rgb" => InputFormat::Rgb,
        "sf3" => InputFormat::Sf3,
        "sgi" => InputFormat::Sgi,
        "sti" => InputFormat::Sti,
        "vst" => InputFormat::Vst,
        "wbmp" => InputFormat::Wbmp,
        "xbm" => InputFormat::Xbm,
        "xpm" => InputFormat::Xpm,
        "ani" => InputFormat::Ani,
        "cur" => InputFormat::Cur,
        "icns" => InputFormat::Icns,
        "kra" => InputFormat::Kra,
        "krz" => InputFormat::Krz,
        "xcf" => InputFormat::Xcf,
        "eps" => InputFormat::Eps,
        "ps" => InputFormat::Ps,
        "epi" => InputFormat::Epi,
        "ai" => InputFormat::Ai,
        "xps" => InputFormat::Xps,
        "pcl" => InputFormat::Pcl,
        "pfa" => InputFormat::Pfa,
        "pfb" => InputFormat::Pfb,
        "1" => InputFormat::Man,
        "adoc" => InputFormat::AsciiDoc,
        "bib" => InputFormat::Bibtex,
        "bits" => InputFormat::Bits,
        "creole" => InputFormat::Creole,
        "dj" => InputFormat::Djot,
        "dokuwiki" => InputFormat::DokuWiki,
        "endnotexml" => InputFormat::EndNoteXml,
        "fb2" => InputFormat::Fb2,
        "fodt" => InputFormat::Fodt,
        "haddock" => InputFormat::Haddock,
        "ipynb" => InputFormat::Ipynb,
        "jira" => InputFormat::Jira,
        "mdoc" => InputFormat::Mdoc,
        "muse" => InputFormat::Muse,
        "opml" => InputFormat::Opml,
        "org" => InputFormat::Org,
        "pod" => InputFormat::Pod,
        "ris" => InputFormat::Ris,
        "rst" => InputFormat::Rst,
        "t2t" => InputFormat::T2t,
        "textile" => InputFormat::Textile,
        "tikiwiki" => InputFormat::TikiWiki,
        "twiki" => InputFormat::Twiki,
        "vimwiki" => InputFormat::Vimwiki,
        "wiki" => InputFormat::Wiki,
        "pkm" => InputFormat::Pkm,
        "piskel" => InputFormat::Piskel,
        "brarchive" => InputFormat::Brarchive,
        "mobi" => InputFormat::Mobi,
        "azw3" => InputFormat::Azw3,
        "jb2" => InputFormat::Jb2,
        "vtf" => InputFormat::Vtf,
        "rgba" => InputFormat::Rgba,
        "apf" => InputFormat::Apf,
        "otb" | "ota" => InputFormat::Otb,
        "nbt" => InputFormat::Nbt,
        "snbt" => InputFormat::Snbt,
        "schematic" => InputFormat::Schematic,
        "schem" => InputFormat::Schem,
        "litematic" => InputFormat::Litematic,
        "dat" => InputFormat::Mcmap,
        "mid" | "midi" => InputFormat::Mid,
        "rtttl" | "nokring" => InputFormat::Rtttl,
        "grub" => InputFormat::Grub,
        "musicxml" => InputFormat::Musicxml,
        "mxl" => InputFormat::Mxl,
        "pgn" => InputFormat::Pgn,
        "fen" => InputFormat::Fen,
        "wasm" => InputFormat::Wasm,
        "wat" => InputFormat::Wat,
        "gmd" => InputFormat::Gmd,
        "gmd2" => InputFormat::Gmd2,
        "gdlvl" => InputFormat::Gdlvl,
        "wad" => InputFormat::Wad,
        "qoa" => InputFormat::Qoa,
        "exe" => InputFormat::Exe,
        "level" => InputFormat::Level,
        "3mf" => InputFormat::ThreeMf,
        "stl" => InputFormat::Stl,
        "glb" => InputFormat::Glb,
        "obj" => InputFormat::Obj,
        "fbx" => InputFormat::Fbx,
        "gltf" => InputFormat::Gltf,
        "dae" => InputFormat::Dae,
        "ply" => InputFormat::Ply,
        "bbmodel" => InputFormat::Bbmodel,
        "ecmap" => InputFormat::Ecmap,
        "cmap" => InputFormat::Cmap,
        "puzzle" => InputFormat::Puzzle,
        "molecule" => InputFormat::Molecule,
        "flo" => InputFormat::Flo,
        "wld" => InputFormat::Wld,
        "bsor" => InputFormat::Bsor,
        "sb3" => InputFormat::Sb3,
        "hwpx" => InputFormat::Hwpx,
        "jxr" => InputFormat::Jxr,
        "bat" => InputFormat::Bat,
        "sh" => InputFormat::Sh,
        "c" => InputFormat::C,
        "cpp" => InputFormat::Cpp,
        "s" => InputFormat::Asm,
        "typ" => InputFormat::Typst,
        "dem" => InputFormat::Dem,
        "mbr" => InputFormat::Mbr,
        "gpt" => InputFormat::Gpt,
        "vhd" => InputFormat::Vhd,
        "vhdx" => InputFormat::Vhdx,
        "vmdk" => InputFormat::Vmdk,
        "vdi" => InputFormat::Vdi,
        "qcow" | "qcow2" => InputFormat::Qcow,
        "dmg" => InputFormat::Dmg,
        "bruh" => InputFormat::Bruh,
        "lrc" => InputFormat::Lrc,
        "xspf" => InputFormat::Xspf,
        "key" => InputFormat::OpenSshKey,
        "webp_anim" => InputFormat::Webp,
        _ if crate::shared::is_video_input_extension(&extension) => InputFormat::Video,
        _ if crate::shared::is_audio_extension(&extension) => InputFormat::Audio,
        _ => return None,
    })
}

fn is_ogg_opus(bytes: &[u8]) -> bool {
    bytes.starts_with(b"OggS") && bytes.get(28..36).is_some_and(|magic| magic == b"OpusHead")
}

fn sniff(bytes: &[u8]) -> Option<InputFormat> {
    let trimmed = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|position| &bytes[position..])
        .unwrap_or(bytes);
    if trimmed.starts_with(b"-----BEGIN OPENSSH PRIVATE KEY-----") {
        return Some(InputFormat::OpenSshKey);
    }
    if bytes.starts_with(b"glTF") {
        return Some(InputFormat::Glb);
    }
    if bytes.starts_with(b"SQLite format 3\0") {
        return Some(InputFormat::Sqlite);
    }
    if bytes.starts_with(b"vhdxfile") {
        return Some(InputFormat::Vhdx);
    }
    if bytes.starts_with(b"KDMV") || bytes.starts_with(b"# Disk DescriptorFile") {
        return Some(InputFormat::Vmdk);
    }
    if bytes.starts_with(b"QFI\xfb") {
        return Some(InputFormat::Qcow);
    }
    if bytes.len() >= 512
        && u32::from_le_bytes(bytes[64..68].try_into().expect("four bytes")) == 0xBEDA_107F
    {
        return Some(InputFormat::Vdi);
    }
    if bytes.starts_with(b"conectix") {
        return Some(InputFormat::Vhd);
    }
    if bytes.len() >= 520 && &bytes[512..520] == b"EFI PART" {
        return Some(InputFormat::Gpt);
    }
    if let Some(format) = crate::extra_images::sniff(bytes) {
        return Some(format);
    }
    if crate::archive_readers::is_rar(bytes) {
        return Some(InputFormat::Rar);
    }
    if crate::archive_readers::is_seven_zip(bytes) {
        return Some(InputFormat::SevenZip);
    }
    if let Some(font) = crate::fonts::sniff(bytes) {
        return Some(match font {
            crate::fonts::FontContainer::TrueType | crate::fonts::FontContainer::Collection => {
                InputFormat::Ttf
            }
            crate::fonts::FontContainer::Cff => InputFormat::Otf,
            crate::fonts::FontContainer::Woff => InputFormat::Woff,
            crate::fonts::FontContainer::Woff2 => InputFormat::Woff2,
        });
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some(if crate::shared::is_apng_input(bytes) {
            InputFormat::Apng
        } else {
            InputFormat::Png
        });
    }
    if crate::shared::is_jxl_input(bytes) {
        return Some(InputFormat::Jxl);
    }
    if crate::shared::is_jng_input(bytes) {
        return Some(InputFormat::Jng);
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some(InputFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(InputFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" {
        match &bytes[8..12] {
            b"WEBP" => return Some(InputFormat::Webp),
            b"WAVE" => return Some(InputFormat::Wav),
            _ => {}
        }
    }
    if bytes.len() >= 14 && bytes.starts_with(b"BM") && bytes[6..10] == [0, 0, 0, 0] {
        return Some(InputFormat::Bmp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some(InputFormat::Tiff);
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some(InputFormat::Ico);
    }
    if bytes.len() >= 3
        && bytes[0] == b'P'
        && (b'1'..=b'6').contains(&bytes[1])
        && bytes[2].is_ascii_whitespace()
    {
        return Some(InputFormat::Pnm);
    }
    if bytes.starts_with(b"qoif") {
        return Some(InputFormat::Qoi);
    }
    if bytes.starts_with(b"#?RADIANCE") || bytes.starts_with(b"#?RGBE") {
        return Some(InputFormat::Hdr);
    }
    if bytes.starts_with(b"farbfeld") {
        return Some(InputFormat::Farbfeld);
    }
    if bytes.starts_with(b"DDS ") {
        return Some(InputFormat::Dds);
    }
    if bytes.starts_with(b"8BPS") {
        return Some(InputFormat::Psd);
    }
    if bytes.starts_with(b"%PDF-") {
        return Some(InputFormat::Pdf);
    }
    if bytes.starts_with(b"fLaC") {
        return Some(InputFormat::Flac);
    }
    if is_ogg_opus(bytes) {
        return Some(InputFormat::Opus);
    }
    if bytes.starts_with(b"OggS") {
        return Some(InputFormat::Ogg);
    }
    if bytes.starts_with(b"ID3") {
        return Some(InputFormat::Mp3);
    }
    if bytes.starts_with(&[0x0B, 0x77]) {
        return Some(InputFormat::Ac3);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        if crate::shared::is_avif_input(bytes) {
            return Some(InputFormat::Avif);
        }
        if crate::shared::is_heic_input(bytes) {
            return Some(InputFormat::Heic);
        }
        return Some(match &bytes[8..12] {
            b"M4A " | b"M4B " | b"M4P " => InputFormat::M4a,
            _ => InputFormat::Video,
        });
    }
    if bytes.len() >= 12 && bytes.starts_with(b"FORM") && &bytes[8..12] == b"AIFF" {
        return Some(InputFormat::Aiff);
    }
    if bytes.starts_with(&[0x1f, 0x8b]) || crate::archive_formats::sniff_archive(bytes) {
        return Some(InputFormat::Archive);
    }
    if crate::ebook::is_epub_container(bytes) {
        return Some(InputFormat::Epub);
    }
    if bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
    {
        // An office document is a ZIP package, so the part names in its local
        // headers decide the format before the archive fallback claims it.
        if let Some(kind) = crate::office::sniff_prefix(bytes) {
            return Some(match kind {
                crate::office::OfficeKind::Docx => InputFormat::Docx,
                crate::office::OfficeKind::Xlsx => InputFormat::Xlsx,
                crate::office::OfficeKind::Xls => InputFormat::Xls,
                crate::office::OfficeKind::Pptx => InputFormat::Pptx,
                crate::office::OfficeKind::Odt => InputFormat::Odt,
                crate::office::OfficeKind::Ods => InputFormat::Ods,
                crate::office::OfficeKind::Odp => InputFormat::Odp,
            });
        }
        return Some(InputFormat::Archive);
    }
    if bytes.len() >= 262 && &bytes[257..262] == b"ustar" {
        return Some(InputFormat::Archive);
    }
    if looks_like_html(bytes) {
        return Some(InputFormat::Html);
    }
    if looks_like_svg(bytes) {
        return Some(InputFormat::Svg);
    }
    if looks_like_xml(bytes) {
        return Some(InputFormat::Xml);
    }
    None
}

/// Whether the content opens as an HTML document: an HTML doctype, an `html`
/// root, or an XML declaration followed by one. A text file that merely
/// mentions `<html>` somewhere does not qualify.
fn looks_like_html(bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let mut trimmed = lower.trim_start_matches('\u{feff}').trim_start();
    if let Some(rest) = trimmed.strip_prefix("<?xml") {
        let Some(declaration_end) = rest.find("?>") else {
            return false;
        };
        trimmed = rest[declaration_end + 2..].trim_start();
    }
    trimmed.starts_with("<html") || trimmed.starts_with("<!doctype html")
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let trimmed = lower.trim_start_matches('\u{feff}').trim_start();
    (trimmed.starts_with("<svg") || trimmed.starts_with("<?xml")) && lower.contains("<svg")
}

fn looks_like_xml(bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    let trimmed = lower.trim_start_matches('\u{feff}').trim_start();
    (trimmed.starts_with("<?xml") || trimmed.starts_with('<')) && lower.contains("</")
}

fn looks_like_text(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.contains(&0) {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let total = text.chars().count();
    let printable = text
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        .count();
    printable * 10 >= total * 9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_supported_extensions() {
        let cases = [
            ("photo.png", InputFormat::Png),
            ("photo.jpg", InputFormat::Jpeg),
            ("photo.jpeg", InputFormat::Jpeg),
            ("photo.webp", InputFormat::Webp),
            ("photo.gif", InputFormat::Gif),
            ("photo.gif87", InputFormat::Gif),
            ("photo.bmp", InputFormat::Bmp),
            ("photo.tif", InputFormat::Tiff),
            ("photo.tiff", InputFormat::Tiff),
            ("icon.ico", InputFormat::Ico),
            ("image.pnm", InputFormat::Pnm),
            ("image.pbm", InputFormat::Pnm),
            ("image.pgm", InputFormat::Pnm),
            ("image.ppm", InputFormat::Pnm),
            ("image.pam", InputFormat::Pnm),
            ("image.tga", InputFormat::Tga),
            ("image.qoi", InputFormat::Qoi),
            ("image.hdr", InputFormat::Hdr),
            ("image.ff", InputFormat::Farbfeld),
            ("image.dds", InputFormat::Dds),
            ("image.svg", InputFormat::Svg),
            ("image.svgz", InputFormat::Svg),
            ("image.avif", InputFormat::Avif),
            ("image.heic", InputFormat::Heic),
            ("image.heif", InputFormat::Heic),
            ("image.apng", InputFormat::Apng),
            ("image.jxl", InputFormat::Jxl),
            ("image.jng", InputFormat::Jng),
            ("image.psd", InputFormat::Psd),
            ("notes.txt", InputFormat::Text),
            ("data.csv", InputFormat::Csv),
            ("data.tsv", InputFormat::Csv),
            ("data.json", InputFormat::Json),
            ("data.xml", InputFormat::Xml),
            ("data.yaml", InputFormat::Yaml),
            ("data.yml", InputFormat::Yaml),
            ("data.toml", InputFormat::Toml),
            ("config.json5", InputFormat::Json5),
            ("config.jsonc", InputFormat::Jsonc),
            ("config.ini", InputFormat::Ini),
            ("data.jsonl", InputFormat::Jsonl),
            ("data.bson", InputFormat::Bson),
            ("data.toon", InputFormat::Toon),
            ("data.pbf", InputFormat::Pbf),
            ("en_us.lang", InputFormat::Lang),
            ("style.css", InputFormat::Css),
            ("style.less", InputFormat::Css),
            ("style.scss", InputFormat::Css),
            ("deck.odp", InputFormat::Odp),
            ("capture.har", InputFormat::Har),
            ("data.db", InputFormat::Sqlite),
            ("library.itdb", InputFormat::Itdb),
            ("document.pdf", InputFormat::Pdf),
            ("song.wav", InputFormat::Wav),
            ("song.mp3", InputFormat::Mp3),
            ("song.flac", InputFormat::Flac),
            ("song.ogg", InputFormat::Ogg),
            ("song.oga", InputFormat::Ogg),
            ("song.opus", InputFormat::Opus),
            ("song.m4a", InputFormat::M4a),
            ("song.aac", InputFormat::Aac),
            ("song.aiff", InputFormat::Aiff),
            ("song.aif", InputFormat::Aiff),
            ("movie.ac3", InputFormat::Ac3),
            ("movie.eac3", InputFormat::Ac3),
            ("movie.ec3", InputFormat::Ac3),
            ("movie.mp4", InputFormat::Video),
            ("movie.m4v", InputFormat::Video),
            ("movie.mov", InputFormat::Video),
            ("movie.mkv", InputFormat::Video),
            ("movie.webm", InputFormat::Video),
            ("movie.av1", InputFormat::Video),
            ("movie.ivf", InputFormat::Video),
            ("movie.obu", InputFormat::Video),
            ("song.alac", InputFormat::M4a),
            ("archive.zip", InputFormat::Archive),
            ("archive.tar", InputFormat::Archive),
            ("image.ext", InputFormat::Archive),
            ("image.fat", InputFormat::Archive),
            ("image.ntfs", InputFormat::Archive),
            ("image.hfs", InputFormat::Archive),
            ("image.apfs", InputFormat::Archive),
            ("image.cramfs", InputFormat::Archive),
            ("image.squashfs", InputFormat::Archive),
            ("image.udf", InputFormat::Archive),
            ("archive.tar.gz", InputFormat::Archive),
            ("archive.tgz", InputFormat::Archive),
            ("archive.gz", InputFormat::Archive),
            ("archive.rar", InputFormat::Rar),
            ("comic.cbr", InputFormat::Rar),
            ("archive.7z", InputFormat::SevenZip),
            ("comic.cb7", InputFormat::SevenZip),
            ("comic.cbz", InputFormat::Archive),
            ("comic.cbt", InputFormat::Archive),
            ("book.epub", InputFormat::Epub),
            ("book.mobi", InputFormat::Mobi),
            ("book.azw3", InputFormat::Azw3),
            ("scan.jb2", InputFormat::Jb2),
            ("page.html", InputFormat::Html),
            ("page.htm", InputFormat::Html),
            ("page.xhtml", InputFormat::Html),
            ("book.md", InputFormat::Markdown),
            ("book.markdown", InputFormat::Markdown),
        ];
        for (name, expected) in cases {
            assert_eq!(detect_from_bytes(name, b""), expected, "{name}");
        }
    }

    #[test]
    fn covers_every_supported_input_extension() {
        for extension in crate::supported_input_extensions() {
            let format = detect_from_bytes(&format!("sample.{extension}"), b"");
            assert_ne!(format, InputFormat::Any, ".{extension} was not mapped");
            assert_ne!(format, InputFormat::Mixed, ".{extension} mapped to mixed");
        }
    }

    #[test]
    fn detects_illustrator_content_and_mrpack_archive() {
        assert_eq!(from_extension("art.ai"), Some(InputFormat::Ai));
        assert_eq!(from_extension("pack.mrpack"), Some(InputFormat::Archive));
        assert_eq!(detect_from_bytes("art.ai", b"%PDF-1.5\n"), InputFormat::Ai);
        assert_eq!(
            detect_from_bytes("art.ai", b"%!PS-Adobe-3.0\n"),
            InputFormat::Ai
        );
        assert_eq!(detect_from_bytes("art.ai", b""), InputFormat::Ai);
        let zip = crate::test_support::zip_with_entries(&[("a.txt".to_owned(), b"a".to_vec())]);
        assert_eq!(detect_from_bytes("pack.mrpack", &zip), InputFormat::Archive);
    }

    #[test]
    fn module_music_extensions_are_audio_inputs() {
        const ADDED: &[&str] = &[
            "667", "669", "amf", "ams", "c67", "cba", "dbm", "digi", "dmf", "dsm", "dsym", "dtm",
            "etx", "far", "fc", "fc13", "fc14", "fmt", "fst", "ftm", "gdm", "gmc", "gt2", "gtk",
            "ice", "imf", "ims", "it", "j2b", "m15", "mdl", "med", "mmcmp", "mms", "mo3", "mptm",
            "mt2", "mtm", "mus", "nst", "okt", "oxm", "plm", "psm", "pt36", "ptm", "puma", "rtm",
            "s3m", "sfx", "sfx2", "smod", "st26", "stk", "stm", "stp", "stx", "symmod", "tcb",
            "ult", "umx", "unic", "wow", "xm", "xmf", "xpk",
        ];
        for extension in ADDED {
            assert!(
                crate::input_extensions::MODULE_INPUT_EXTENSIONS.contains(extension),
                "{extension} is missing from the module list"
            );
            assert!(crate::shared::is_audio_extension(extension), "{extension}");
            assert!(
                crate::shared::is_ffmpeg_audio_extension(extension),
                "{extension}"
            );
            assert!(
                crate::supported_input_extensions().contains(extension),
                "{extension} is missing from the file picker"
            );
            assert_eq!(
                from_extension(&format!("song.{extension}")),
                Some(InputFormat::Audio),
                "{extension}"
            );
        }
        // `mod` was already an ffmpeg audio/video input before this slice.
        assert!(crate::shared::is_module_extension("mod"));
        assert_eq!(from_extension("song.mod"), Some(InputFormat::Video));
        // `ppm` is the website's Disorder Tracker extension as well as PNM's,
        // and the existing PNM image input keeps it.
        assert!(!crate::shared::is_module_extension("ppm"));
    }

    #[test]
    fn content_signatures_win_over_misleading_extensions() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(detect_from_bytes("mystery.jpg", &png), InputFormat::Png);

        let gzip = [0x1f, 0x8b, 0x08, 0x00];
        assert_eq!(detect_from_bytes("image.svgz", &gzip), InputFormat::Svg);
        assert_eq!(detect_from_bytes("archive.gz", &gzip), InputFormat::Archive);

        let mut apng = png.to_vec();
        apng.extend_from_slice(&8_u32.to_be_bytes());
        apng.extend_from_slice(b"acTL");
        apng.extend_from_slice(&[0; 8]);
        assert_eq!(detect_from_bytes("mystery.bin", &apng), InputFormat::Apng);

        let jxl = [0xFF, 0x0A, 0x00, 0x01];
        assert_eq!(detect_from_bytes("mystery.bin", &jxl), InputFormat::Jxl);
        let jxl_container = [
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ];
        assert_eq!(
            detect_from_bytes("mystery.bin", &jxl_container),
            InputFormat::Jxl
        );

        let jpeg = [0xff, 0xd8, 0xff, 0xe0];
        assert_eq!(detect_from_bytes("mystery.png", &jpeg), InputFormat::Jpeg);

        assert_eq!(
            detect_from_bytes("mystery.zip", b"Rar!\x1a\x07\x00"),
            InputFormat::Rar
        );
        assert_eq!(
            detect_from_bytes("mystery.zip.gz", b"7z\xbc\xaf\x27\x1c\x00\x04"),
            InputFormat::SevenZip
        );

        let wav = b"RIFF\x24\x00\x00\x00WAVEfmt ";
        assert_eq!(detect_from_bytes("mystery.bin", wav), InputFormat::Wav);

        let zip = b"PK\x03\x04";
        assert_eq!(detect_from_bytes("mystery.txt", zip), InputFormat::Archive);

        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg"></svg>"#;
        assert_eq!(detect_from_bytes("mystery.bin", svg), InputFormat::Svg);

        let mp4 = b"\0\0\0\x18ftypM4A ";
        assert_eq!(detect_from_bytes("mystery.bin", mp4), InputFormat::M4a);

        let video = b"\0\0\0\x18ftypisom";
        assert_eq!(detect_from_bytes("mystery.bin", video), InputFormat::Video);

        let avif = b"\0\0\0\x20ftypavif\0\0\0\0avifmif1miaf";
        assert_eq!(detect_from_bytes("mystery.bin", avif), InputFormat::Avif);
        assert_eq!(
            detect_from_bytes("mystery.avif", &[0, 1, 2, 3]),
            InputFormat::Avif
        );

        let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
        assert_eq!(detect_from_bytes("mystery.bin", heic), InputFormat::Heic);
        assert_eq!(
            detect_from_bytes("mystery.heic", &[0, 1, 2, 3]),
            InputFormat::Heic
        );

        let aiff = b"FORM\0\0\0\0AIFFCOMM";
        assert_eq!(detect_from_bytes("mystery.bin", aiff), InputFormat::Aiff);

        let mut ogg_opus = vec![0_u8; 256];
        ogg_opus[..4].copy_from_slice(b"OggS");
        ogg_opus[28..36].copy_from_slice(b"OpusHead");
        assert_eq!(
            detect_from_bytes("mystery.ogg", &ogg_opus),
            InputFormat::Opus
        );
    }

    #[test]
    fn recognizes_an_epub_by_its_container_and_html_by_its_root() {
        let epub = crate::test_support::epub3_fixture();
        assert_eq!(detect_from_bytes("mystery.bin", &epub), InputFormat::Epub);
        assert_eq!(detect_from_bytes("mystery.zip", &epub), InputFormat::Epub);

        let zip =
            crate::test_support::zip_with_entries(&[("entry.txt".to_owned(), b"hello".to_vec())]);
        assert_eq!(detect_from_bytes("mystery.bin", &zip), InputFormat::Archive);

        assert_eq!(
            detect_from_bytes("page.bin", b"<!DOCTYPE html><html><body></body></html>"),
            InputFormat::Html
        );
        assert_eq!(
            detect_from_bytes(
                "page.bin",
                b"<?xml version=\"1.0\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\"></html>"
            ),
            InputFormat::Html
        );
        // A text file that mentions markup is still text.
        assert_eq!(
            detect_from_bytes("notes.txt", b"this paragraph mentions <html> in prose"),
            InputFormat::Text
        );
    }

    #[test]
    fn falls_back_to_text_or_any() {
        assert_eq!(
            detect_from_bytes("mystery.bin", b"hello world"),
            InputFormat::Text
        );
        assert_eq!(
            detect_from_bytes("mystery.bin", &[0, 1, 2, 3]),
            InputFormat::Any
        );
        assert_eq!(detect_from_bytes("mystery.bin", b""), InputFormat::Any);
    }

    #[test]
    fn detects_archive_headers() {
        let mut tar = vec![0_u8; 512];
        tar[257..262].copy_from_slice(b"ustar");
        assert_eq!(detect_from_bytes("mystery.bin", &tar), InputFormat::Archive);

        let gzip = [0x1f, 0x8b, 0x08];
        assert_eq!(
            detect_from_bytes("mystery.bin", &gzip),
            InputFormat::Archive
        );
    }

    #[test]
    fn detects_sqlite_headers_and_itdb_extension() {
        let mut db = vec![0_u8; 100];
        db[..16].copy_from_slice(b"SQLite format 3\0");
        assert_eq!(detect_from_bytes("mystery.bin", &db), InputFormat::Sqlite);
        assert_eq!(detect_from_bytes("library.itdb", &db), InputFormat::Itdb);
        assert_eq!(detect_from_bytes("data.db", &db), InputFormat::Sqlite);
    }

    #[test]
    fn common_format_handles_empty_and_mixed_inputs() {
        assert_eq!(common_format(&[]), InputFormat::Any);
        assert_eq!(
            common_format(&[InputFormat::Png, InputFormat::Png]),
            InputFormat::Png
        );
        assert_eq!(
            common_format(&[InputFormat::Png, InputFormat::Jpeg]),
            InputFormat::Mixed
        );
    }

    #[test]
    fn detects_markup_inputs() {
        let cases = [
            ("page.1", InputFormat::Man),
            ("page.adoc", InputFormat::AsciiDoc),
            ("refs.bib", InputFormat::Bibtex),
            ("paper.bits", InputFormat::Bits),
            ("page.creole", InputFormat::Creole),
            ("page.dj", InputFormat::Djot),
            ("page.dokuwiki", InputFormat::DokuWiki),
            ("refs.endnotexml", InputFormat::EndNoteXml),
            ("book.fb2", InputFormat::Fb2),
            ("page.fodt", InputFormat::Fodt),
            ("page.haddock", InputFormat::Haddock),
            ("notebook.ipynb", InputFormat::Ipynb),
            ("page.jira", InputFormat::Jira),
            ("page.mdoc", InputFormat::Mdoc),
            ("page.muse", InputFormat::Muse),
            ("outline.opml", InputFormat::Opml),
            ("page.org", InputFormat::Org),
            ("page.pod", InputFormat::Pod),
            ("refs.ris", InputFormat::Ris),
            ("page.rst", InputFormat::Rst),
            ("page.t2t", InputFormat::T2t),
            ("page.textile", InputFormat::Textile),
            ("page.tikiwiki", InputFormat::TikiWiki),
            ("page.twiki", InputFormat::Twiki),
            ("page.vimwiki", InputFormat::Vimwiki),
            ("page.wiki", InputFormat::Wiki),
        ];
        for (name, expected) in cases {
            assert_eq!(detect_from_bytes(name, b""), expected, "{name}");
        }
        assert_eq!(
            detect_from_bytes("book.fb2", b"<FictionBook/>"),
            InputFormat::Fb2
        );
        assert_eq!(
            detect_from_bytes("outline.opml", b"<opml version=\"2.0\"/>"),
            InputFormat::Opml
        );
        assert_eq!(
            detect_from_bytes("page.fodt", b"<office:document/>"),
            InputFormat::Fodt
        );
        assert_eq!(
            detect_from_bytes("refs.endnotexml", b"<xml><records/></xml>"),
            InputFormat::EndNoteXml
        );
        assert_eq!(
            detect_from_bytes("paper.bits", b"<article/>"),
            InputFormat::Bits
        );
    }

    #[test]
    fn seven_zip_description_mentions_creation() {
        assert_eq!(
            InputFormat::SevenZip.description(),
            "7z; extraction, re-packing and creation"
        );
        assert_eq!(
            InputFormat::Rar.description(),
            "RAR version 4 or 5; extraction and re-packing only"
        );
    }

    #[test]
    fn selectable_formats_exclude_internal_states() {
        assert!(!InputFormat::SELECTABLE.contains(&InputFormat::Any));
        assert!(!InputFormat::SELECTABLE.contains(&InputFormat::Mixed));
        assert_eq!(InputFormat::SELECTABLE.len(), 213);
    }
}

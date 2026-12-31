# Native / web parity

The native app is intentionally a focused subset of the browser app. This file
records the current boundary and the registry that keeps it honest.

Run this from `native/` to print the machine-readable native registry:

```sh
cargo run --bin convert2it -- --list-formats
```

`cargo build --release` produces one binary, `convert2it`, on every platform.
With no arguments it opens the native GUI; with any argument it runs the CLI
described below. On Windows it is a console-subsystem executable carrying a
manifest whose `consoleAllocationPolicy` is `detached` (Windows 11 24H2 and
later), so a double-click opens the GUI without a console window while
cmd.exe, PowerShell and Windows Terminal inherit the console, wait for the
process and receive its exit code.

The same data is available from the library as `native_format_registry()`.
`InputFormat::SELECTABLE` is the source of truth for the input side, and
`OutputFormat::supports_input` is the source of truth for the output side.

## Native coverage

| Area | Inputs | Native outputs | Notes |
| --- | --- | --- | --- |
| Raster images | PNG, APNG, JPEG, WebP, GIF, BMP, TIFF, ICO, PNM, TGA, QOI, HDR, Farbfeld, DDS, SVG, SVGZ, AVIF, HEIC/HEIF, JPEG XL, JNG, PSD, RPGMVP, EPS, PS, EPI, XPS, PCL, PFA, PFB, PKM, Piskel, JB2, BRUH | PNG, APNG, JPEG, WebP, GIF, GIF87a, BMP, BRUH, GoldSrc BMP, TIFF, ICO, PBM/PGM/PPM/PAM, TGA, QOI, HDR, Farbfeld, PDF, SVG, SVGZ, MP4/WebM/MOV/AVI/MKV (from raster images), JPEG XL, AVIF, JNG, DDS, PSD, ICNS, CUR, DOCX, PPTX (page image), TXT (ASCII art), AI (PDF-compatible), EPS, PS, EPI, PCL, MPC, PKM, PCLM, PWG, EPUB, HTML (data URL) | SVG and SVGZ input are rasterized with a size/pixel limit, and every raster input can also be traced to a new SVG (or gzip-compressed SVGZ) with its own limits; see [Vector tracing](#vector-tracing). DDS is written uncompressed BGRA8 and read back by the native decoder (compressed DXT DDS still goes through the image crate); ICNS writes the website's 16-1024 px PNG chunks, and CUR is an ICO with a zero hotspot. Every raster input can also be written into a DOCX as an inline PNG picture, become ASCII art text through the website's `image-to-txt` shape table (16x24 cells, six 8x8 samples per cell), become a PDF-compatible AI file with the image embedded in a PDF page, become an EPSF-3.0 Encapsulated PostScript file (or a PostScript document, or an EPI with a 1-bit preview) with a hex-encoded RGB `colorimage` raster, become a PCL 5e RGB raster, become an ImageMagick MPC header plus `.cache` pair, become a one-page EPUB with the image embedded as a PNG resource, or become the website's `htmlEmbed` wrapper with the image inlined as a base64 data URL. RPG Maker MV encrypted images (`.rpgmvp`) are decrypted in pure Rust with the website's fake-header and XOR key rules before the normal image path. PKM is MuPDF's 8-bit CMYK PAM (`P7`, `DEPTH 4`, `MAXVAL 255`, `TUPLTYPE CMYK`), decoded to RGB and written back as CMYK. Piskel is the JSON sprite save file (modelVersion 2): layers are composited with their opacity into a sprite sheet, and the frame PNGs are available as a ZIP. BRUH is the 8-byte little-endian width/height header followed by six hex RGB digits per pixel, one row per line. GoldSrc BMP (Half-Life, Counter-Strike 1.6) is an uncompressed 8-bit indexed BMP scaled to at most 512 px with both sides multiples of 16, palette index 255 as the transparent hole and opaque pure blue stored one step darker. PCLM is written as the PDF 1.4 subset MuPDF uses (16-row Flate-compressed RGB strips per page) and read back through the PDF reader. PWG is written as MuPDF's PWG raster: the `RaS2` signature, one 1796-byte CUPS raster page header per page and PackBits-encoded 72 dpi sRGB rows, all pages in one file. JBIG2 (`.jb2`) is decoded by `hayro-jbig2` to an 8-bit grayscale image. PSD is decoded in-process from its composite image (raw, PackBits RLE or ZIP; RGB, grayscale, indexed and CMYK) in pure Rust, and written as a flat single-layer 8-bit RGB or RGBA document with raw planar channels. AVIF and HEIC are decoded in-process by pure-Rust crates, with no external tool and no C library to install; AVIF is also encoded in-process (still and animated), while HEIC is input-only. EXIF and ICC profiles are carried between the targets that store them; see [Metadata](#metadata). A GIF is also an animation, so it fills a video container: its frames are re-encoded with the source size and frame timing kept. Raster images (PNG, JPEG, WebP, GIF, BMP, TIFF, TGA and APNG) and SVG/SVGZ also fill MP4, WebM, MOV, AVI and MKV through ffmpeg; a still image becomes a one-frame video, an APNG keeps its animation, and an SVG is rasterised first. WebP output is lossy VP8 at quality 75 by default, with a per-conversion quality setting (1-100) and a lossless toggle; an animated GIF or WebP converted to WebP keeps every frame, its per-frame delays, its loop count and its EXIF/ICC blocks, and a single-frame source still produces a still WebP. Animated GIF and WebP converted to GIF keep every frame, per-frame delays (rounded to GIF's 10 ms centiseconds) and loop count; GIF output is palette-based (256 colours per frame, 1-bit alpha) and has no quality or lossless setting, matching the website's GIF writer. APNG is read and written in pure Rust; see [Animated images](#animated-images). PostScript-family inputs (EPS, PS, EPI), Type 1 fonts (PFA, PFB), XPS and PCL are decoded in pure Rust; see [PostScript, PCL, XPS and MPC](#postscript-pcl-xps-and-mpc). |
| Text and data | TXT, CSV, TSV, JSON, JSON5, JSONC, JSONL, XML, YAML, TOML, INI, BSON, TOON, PBF, LANG, HAR, CSS/LESS/SCSS, SQLite DB/ITDB, LRC, XSPF | PDF, text encodings, JSPF, CSV, JSON, JSON5, JSONC, JSONL, XML, YAML, TOML, INI, BSON, TOON, PBF, LANG, CSS, XLSX, HTML, Markdown, DOCX, PPTX (page images), LaTeX, RTF, BBCode, images (including PS/EPI/PCL/MPC), SVG/SVGZ and EPS (TXT), video containers, SQLite DB, Python/JavaScript/C/C++/C#/Go/Rust/shell/Windows batch source (from TXT) | CSV/TSV/JSON/JSON5/JSONC/JSONL/XML/YAML/TOML/INI/BSON/TOON/PBF/LANG conversions use the same tabular rules as the web handlers. HAR is read as JSON data; the site's HAR handler extracts responses to its `ANY` pseudo-format, which the native model does not expose as an output (its internal `Any` input state is only for unrecognised files and is not selectable). CSS passes through and LESS/SCSS compile to CSS through `undercoat`; only CSS is an output, matching the site's `css` handler. SQLite `db`/`itdb` inputs become one CSV per table through the pure-Rust `sootmark-sqlite` reader (rowid tables; `WITHOUT ROWID` and virtual tables are refused), and CSV/TSV becomes a one-table `db` database through the pure-Rust writer in `src/sqlite.rs`; `db`/`itdb` to `db` copies the database. CSV to SQLite infers each column from every row and keeps values that would change when stored as numbers (leading zeros, plus signs, exponents, hex and over-precise decimals) as TEXT. LRC lyrics copy to TXT unchanged. XSPF playlists become JSPF JSON with playlist and track fields, `xml:base` URI resolution and extension XML preserved in document order. The text encodings include UTF-1, UTF-7, UTF-8-Mod and UTF-EBCDIC alongside UTF-8/16/32, with the corresponding BOM detection on input. Plain text becomes Python, JavaScript, C, C++, C#, Go, Rust, shell or Windows batch source with the website's `textToSource` converters (TXT input only). XML is read into the website's `parseXML` shape (`_tag`, attributes, `_children`) and written with the `fromJson` rules; XML to CSV flattens repeated elements into rows. CSV, TSV, JSON, XML, text, HTML/Markdown tables and DOCX/ODT/PPTX tables can be written as an XLSX workbook with inline strings and one worksheet per source table or sheet. Text becomes DOCX paragraphs; tabular data becomes a DOCX table. Tabular data also renders through its HTML table to every image target, SVG/SVGZ and video containers. |
| Office documents | DOCX, XLSX/XLS, PPTX, ODT, ODS, RTF, LaTeX (TEX/LTX) | PDF (DOCX, PPTX, XLSX, ODT, ODP, RTF, LaTeX), PPTX (page images, DOCX/PPTX/XLSX/ODT/ODP/RTF/LaTeX), XLSX, DOCX, HTML, Markdown, EPUB, LaTeX, RTF, BBCode, images (including PS/EPI/PCL/MPC), SVG and EPS (DOCX, PPTX, XLSX, ODT, ODP, RTF, LaTeX), text and the text encodings, CSV, JSON, XML | DOCX, PPTX, XLSX, ODT and ODP render to PDF through an office → HTML → PDF layout path; the text and data targets still extract content without layout. ODS and legacy XLS stay text/data only. A document becomes Markdown-shaped text with its headings, lists and tables in reading order, a presentation becomes its slides' text in presentation order, and a workbook becomes one CSV per sheet or one JSON document. The container's own parts decide which format a file is, before its extension does. DOCX, PPTX, XLSX, ODT and ODP also become one self-contained HTML file with images inlined as data URLs, Markdown, or EPUB, and render to every image target and SVG/SVGZ through the PDF layout engine and rasteriser, one file per page; ODS/XLS fall back to text-shaped HTML. A workbook becomes XML as its sheet/row JSON shape, and a document becomes XML with its text in a `text` element. DOCX, PPTX, XLSX, ODT and ODS also become a DOCX (headings, paragraphs, list items and tables; workbooks one heading and table per sheet). RTF is read in pure Rust into paragraphs, headings, bold/italic/underline runs and simple tables, then rendered through the same HTML, PDF, DOCX, XLSX, EPUB, Markdown, text, CSV, JSON, XML, image, SVG/SVGZ and page-image PPTX paths; font tables, stylesheets, pictures, fields and headers are skipped. LaTeX is read as a structural subset: the document body, `\section`/`\subsection`/`\subsubsection` headings, `\textbf`/`\textit`/`\emph`/`\underline` runs, `\item` list items, `tabular` tables, `verbatim` blocks and common text commands; it is not a TeX engine, so macros, math typesetting and package commands are not evaluated. LaTeX also renders to every image target, SVG/SVGZ and EPS through its HTML/PDF path. See [Office documents as data](#office-documents-as-data) and [Office documents to PDF](#office-documents-to-pdf). |
| PDF | PDF, PCLM | PNG, JPEG, WebP, GIF, BMP, TIFF, ICO, PNM, TGA, QOI, HDR, Farbfeld, SVG, SVGZ, EPS, PS, EPI, PCL, MPC, PCLM, PWG, page-image DOCX and PPTX, EPUB, LaTeX, text encodings, CSV, HTML, Markdown, JSON, XML, AI (PDF-compatible) | Text extraction uses `pdf-extract`. Pages rasterise in-process through `hayro`, vectorise through `hayro-svg`, or become a page-image DOCX or PPTX, one file per page for the image targets; a PDF also becomes a reflowed EPUB with its text and raster images. See [PDF rasterisation](#pdf-rasterisation), [PDF page SVGs](#pdf-page-svgs), [PDF to Office page images](#pdf-to-office-page-images) and [PDF to EPUB](#pdf-to-epub) for the scale, the naming and the limits. |
| Audio | WAV, FLAC, MP3, OGG/Opus, M4A/M4B/AAC, AIFF, AC-3/E-AC-3, AMR/AMR-NB/AMR-WB, AAX, CAF, APE, WV, TTA, DTS, MP2, MKA, AC-4, tracker modules (MOD, XM, S3M, IT, MPTM, MDL, MUS, 669 and 59 more libopenmpt formats), video containers (including FLV, MPEG-TS, 3GP and GIF) | WAV, FLAC, AIFF, AU, Opus, MP3, Ogg (Ogg Opus), M4A, AAC, AC-3, MP4 (audio copied or encoded per the setting), HTML (data URL) | Multichannel layouts are downmixed explicitly; video inputs are used for their audio track only. Tags are carried between MP3, FLAC and Opus; see [Audio tags](#audio-tags). Ogg output is Ogg Opus, matching the website's mediabunny handler for `mp3 → ogg`; MP3 is not legal in Ogg, so the pair always re-encodes, in-process and without ffmpeg. AIFF output uses the `.aif` extension the website's FFmpeg target uses, while `.aiff` and `.aif` are both accepted as input. M4B audio books are read as MP4 audio containers through the M4A path. M4A, raw ADTS AAC and raw AC-3 are encoded with ffmpeg (AAC and AC-3 at 192 kbps; sample rate, channels and track selection follow the shared audio options), so those targets need ffmpeg on PATH like the video targets. The ffmpeg-only audio containers (AMR, AAX, CAF, APE, WV, TTA, DTS, MP2, MKA, AC-4, FLV, MPEG-TS, 3GP and GIF) also encode through ffmpeg for every audio target; the pure-Rust path handles the rest. MP3 and M4A also fill an MP4 or MKV container; a cover picture travels as the MP4's attached picture. Any audio input can also become the website's `htmlEmbed` wrapper with an `<audio controls>` element and a base64 data URL. An M4A's AAC is copied bit for bit under every value of the audio-container setting, while an MP3 follows it: Auto (the default) encodes to AAC, Copy keeps the MP3 stream exactly, AAC always encodes. The remaining FFmpeg audio formats (68 targets and 111 audio-only inputs; see [FFmpeg formats](#ffmpeg-formats)) are also registered and encoded through ffmpeg. Tracker modules (the 66 libopenmpt formats beyond the existing `mod` input; see [Tracker modules](#tracker-modules)) are decoded by ffmpeg's `libopenmpt` demuxer and encoded through the same ffmpeg audio path. |
| Archives | ZIP, TAR, TAR.GZ/TGZ, GZIP, RAR 4/5, 7z, BZIP2/TBZ2, XZ/TXZ, ZSTD/TZST, compress (.Z/TAZ), AR, CPIO (newc/crc/odc/old binary), LZH/LHA, CAB, ISO 9660, CHM, ARJ, XAR, RPM, MSI, LZMA, LZMA86, Base64, Intel HEX, PPMd, MSLZ, Mub, Android sparse image, WIM, Android Logical Partition (LP), NSIS installer archives, BRARCHIVE, APFS, CramFS, ext2/3/4, FAT12/16/32, HFS+/HFSX (and HFS wrappers around HFS+), NTFS, SquashFS, UDF | ZIP, CBZ, CBT, CB7, TAR, TAR.GZ, GZIP, BRARCHIVE, 7z, WIM, BZ2 (tar.bz2), XZ (tar.xz) | Extraction rejects absolute paths, `..`, drive prefixes, duplicates, oversized entries and excessive entry counts. RAR is read-only and decoded in-process by pure-Rust crates, so nothing external is installed; 7z is read and written in pure Rust; WIM is read and written through `wim-format`: input decodes XPRESS, LZX and LZMS resources and extracts the first image's files, and output is an uncompressed single-image WIM (the site's 7-Zip handler stores WIM entries without compression). Android Logical Partition super images (LP) are read through `liblp-rs` and each logical partition is reconstructed from its linear and zero extents as an `.img` entry; NSIS installers are read through `nsis` from a raw archive or a PE overlay, decompressing deflate, bzip2 or LZMA payloads. An archive input re-packs into the target container instead of being nested, which is what turns a CBR or CB7 into a readable CBZ. A PDF, EPUB, office document, HTML/Markdown, LaTeX or plain text input also becomes a CBZ, CBT or CB7 by rendering its pages to PNG and packing them as `page_001.png`, `page_002.png`, and so on; an archive input re-packs its entries into the same containers. BRARCHIVE is the Minecraft Bedrock archive container (magic `BRARCHIVE`), read and written in pure Rust. Archive extraction is not an output format: the website's extraction path is a special ANY target, not a file type, and the native app keeps extraction internal to re-packing. Encrypted archives are refused with a typed error, and a decode is bounded by a 120 s deadline and a 512 MiB dictionary cap. Filesystem images (ext2/3/4, FAT12/16/32, NTFS, HFS+/HFSX, APFS, SquashFS, CramFS and UDF) are read in pure Rust with no kernel driver, FUSE mount or external tool, and their files re-pack into the same archive targets; see [Archives](#archives). See [Archives](#archives). |
| Video | MP4, MOV, M4V, WebM, MKV, AVI, WMV, MPEG, MPEG-TS/MTS/M2TS, FLV/F4V, 3GP/3G2, raw HEVC, VOB, OGV, MXF, ASF, WTV, BIK, MVI, M2V, MOD, raw AV1 (AV1/IVF/OBU), raster images (PNG, JPEG, WebP, GIF, BMP, TIFF, TGA, APNG, SVG/SVGZ), documents (PDF, DOCX, PPTX, XLSX, HTML, Markdown, EPUB, TXT), tabular data (JSON, XML, CSV, YAML, TOML) | MP4, WebM, MOV, AVI, MKV, animated GIF, animated APNG, PNG/JPEG/WebP thumbnails, PDF (first frame), PPTX (first frame), AVIF (first frame), audio outputs, HTML (data URL) | A pair whose codecs the target container already takes is stream-copied with `ffmpeg -c copy`; anything else is re-encoded (H.264/AAC for MP4, MOV and MKV, VP9/Opus for WebM, MPEG-4 Part 2 + MP3 for AVI, a palette GIF at 12 fps). MOV copies H.264/HEVC video with AAC/MP3/AC-3/E-AC-3/Vorbis audio; ffmpeg's mov muxer refuses VP9/AV1/Opus/FLAC, so those sources encode to H.264/AAC even though the website's mediabunny handler can write them into MOV. AVI always encodes to MPEG-4 Part 2 + MP3, matching the website's FFmpeg handler. AVI/WMV/MPEG, the ffmpeg-only containers (MPEG-TS, FLV, 3GP, raw HEVC, VOB, OGV, MXF, ASF, WTV, BIK, MVI, M2V, MOD) and raw AV1 (AV1/IVF/OBU) always encode because only ffmpeg reads their codecs; raw AV1 carries no timestamps, so ffmpeg's 25 fps default applies. The copy decision is per stream, so an AV1+PCM MP4 copies its video and encodes only the audio. Frame/thumbnail extraction uses `ffmpeg` and then the normal image encoder; the GIF and APNG targets produce the whole clip, not one frame, at 12 fps with the same 480 px width bound (APNG keeps full colour and alpha). A video becomes a one-page PDF holding its first frame as an image, a one-slide PPTX with that frame, or an AVIF still of that frame. A GIF source becomes an MP4 or MKV and an MP3 or M4A source becomes an audio-only MP4 or MKV through the same route table, which is why those pairs need no second input kind. A document input (PDF, DOCX, PPTX, XLSX, HTML, Markdown, EPUB or plain text) becomes a video by rendering its pages to PNG and encoding them at one second per page, with no audio track. Any video input can also become the website's `htmlEmbed` wrapper with a `<video controls>` element and a base64 data URL. Requires `ffmpeg` on PATH, `CONVERT2IT_FFMPEG`/`FFMPEG`, or the CLI `--ffmpeg` override. Frame-accurate editing, quality selection and hardware encoders are not implemented. The remaining FFmpeg video, caption and FITS targets (86 outputs and 231 inputs; see [FFmpeg formats](#ffmpeg-formats)) are also registered and routed through ffmpeg. |
| Ebooks | EPUB 2, EPUB 3, MOBI, AZW3, images (PNG, JPEG, WebP, GIF, SVG and other raster inputs) | EPUB, MOBI, AZW3, HTML, Markdown, PDF, PCLM, PWG, DOCX, PPTX (page images), LaTeX, RTF, BBCode, text encodings | The container identifies the format, not the extension: a ZIP whose first entry is an uncompressed `mimetype` holding `application/epub+zip` is an EPUB. The spine gives the reading order and the navigation document or NCX gives the chapter titles. EPUB 2 and 3 become text, Markdown, HTML, PDF or DOCX; PDF becomes an EPUB with reflowed text and embedded images, and any image input becomes a one-page EPUB with the image embedded as a PNG resource. DRM is refused with a typed error and never attempted. MOBI and AZW3 are read in pure Rust: PalmDOC and HUFF/CDIC decompression, MOBI 6 page breaks and filepos anchors, and KF8 INDX/FDST/skeleton fragment assembly build an EPUB in memory that the normal EPUB path converts to text, Markdown, HTML, PDF, PCLM and the other document targets. DRM is refused with a typed error and never decrypted. Documents and images that can become an EPUB also become a classic MOBI 6 book (PalmDOC-compressed HTML, image resources and EXTH metadata) or a KF8 AZW3 book; `--epub-toc` adds a contents page to all three. See [Ebooks](#ebooks). |
| HTML and Markdown | HTML/XHTML, Markdown | PDF, EPUB, HTML, Markdown, DOCX, PPTX (page images), LaTeX, RTF, BBCode, images (including PS/EPI/PCL/MPC), SVG, EPS, text encodings, JSON, CSV, XML, XLSX | HTML and Markdown render to PDF through the same `printpdf`/`azul-layout` engine and vendored fonts as office documents; Markdown is parsed as CommonMark with tables, footnotes, strikethrough and task lists, and HTML is normalised to XHTML with `html5ever`. Inline styles and `<style>` blocks are kept; scripts, external stylesheets, remote/relative images and inline SVG are dropped, and data-URL images are embedded. HTML and Markdown also become a DOCX with headings, paragraphs, list items and tables, and their first table becomes JSON (objects keyed by a unique first row, otherwise row arrays), CSV or XML; a document with no table falls back to one text column. See [HTML and Markdown to PDF](#html-and-markdown-to-pdf). |
| Fonts | TTF, OTF, WOFF, WOFF2, TTC/OTC | TTF, OTF, WOFF, WOFF2, SVG, SVGZ | Every font table is copied verbatim and only the container is rewritten, so outlines, advance widths, units-per-em, the cmap and the name table survive a conversion. TTF and OTF output relabel the container and keep the source outline format, so they differ only in file name; there is no `glyf`↔`CFF ` outline conversion (see Known gaps). A `.ttc`/`.otc` collection is converted from its first face. WOFF2 input reverses the `glyf`/`loca` transform; WOFF2 output uses the null transform the format allows. SVG output for a font is the web handler's font specimen: the demo lines are drawn as outline `<path>`s with the font's own glyph outlines rather than `<text>`/`<style>`, not a rasterisable text document; SVGZ is the same specimen gzip-compressed. The one `svg` target also serves raster tracing and PDF pages by input kind. |

| Niche formats | VTF, RGBA, APF, OTB, NBT, SNBT, schematic, schem, litematic, dat (Minecraft map), MID, RTTTL, GRUB, MusicXML, MXL, PGN, FEN, WASM, WAT, GMD, GMD2, GDLVL, WAD, QOA, EXE, LEVEL, BBMODEL, ECMAP, CMAP, PUZZLE, MOLECULE, FLO, WLD, BSOR, SB3, HWPX, JXR, OPENSSH KEY, BAT, SH, WEBP_ANIM, C, CPP, S, DEM, TYP | RGBA, APF, OTB, NBT, SNBT, schematic, schem, litematic, dat (Minecraft map), MID, RTTTL, GRUB, PGN, FEN, WASM, WAT, GMD, GMD2, GDLVL, WAD, IC, CGP, ICS, QOA, BAT (from EXE), PNG (from LEVEL, MID/RTTTL/GRUB/MusicXML, dat), OBJ, ECMAP, PUZZLE, MOLECULE, FLO, SB3, EXE, ELF, LZH, PPK, S | VTF is decoded in pure Rust (uncompressed layouts and DXT1/DXT3/DXT5/ATI1N/ATI2N). RGBA, APF and OTB are pure-Rust image codecs. NBT, SNBT, schematics and maps use `fastnbt` plus a small SNBT parser; Litematica converts to Sponge Schematic V2 and back, and a Minecraft map becomes PNG and back. MIDI, RTTTL, GRUB and MusicXML/MXL use `midly` and small parsers; MIDI also converts to and from a piano-roll PNG. Chess notation uses the `chess` crate for legal moves and SAN, with PGN/FEN/TXT targets. WASM/WAT use `wat` and `wasmprinter`. Geometry Dash GMD/GMD2/GDLVL use zip, gzip and base64url. WAD is parsed and rebuilt (no extraction). QOA is a pure-Rust port of the MIT reference codec and converts to and from WAV. EXE becomes a base64 batch wrapper, and a Bunburrows LEVEL becomes a PNG. TXT becomes an Infinite Craft save, and PNG becomes a CyberGrind pattern or an iCalendar file. The newer niche handlers cover BBMODEL→OBJ, ECMAP↔ECMAP, CMAP→ECMAP, ECMAP→OBJ, Opus Magnum puzzle/molecule/SVG, Terraria WLD→image, BSOR→PNG/JPEG frames, FLO audio, BAT→EXE, HTML→EXE and SH→ELF (with vendored stubs), HWPX text extraction, HTML→SB3, JXR decoding, OpenSSH Ed25519 private keys to PuTTY PPK version 3 (HMAC-SHA256 MAC; encrypted keys and other key types are refused), and LZH output. BBMODEL and ECMAP export OBJ through the shared 3D model writer. C, C++ and assembly source compile to `.s` assembly through an installed clang/gcc (`CONVERT2IT_CC` / `CONVERT2IT_CXX` override it; `.s` passes through to `.s`), and a missing compiler is reported by name; cross-compiling to executables and WebAssembly is not implemented. Typst input is a structural subset reader into the HTML/PDF pipeline (headings, paragraphs, emphasis, raw blocks, lists, term lists, quotes, links, images and page breaks; `#set`/`#show`/`#let` directives are skipped and math stays literal). Portal 2 `.dem` input parses the PBDEMS2 header, message framing, camera records, console commands and user commands into JSON/text and plots the top-down camera path as SVG or a raster image; entity/network decoding and 3D scene playback are not implemented. Not yet ported: MIDI↔WAV/MP3 synthesis, SB3→HTML, MusicXML→HTML, PNG/TXT→Opus Magnum molecule, and full 3D demo playback. |
| Disk images | MBR, GPT, VHD, VHDX, VMDK, VDI, QCOW/QCOW2, DMG | MBR, GPT, VHD, VHDX, VMDK, VDI, QCOW, DMG | Partition tables convert between MBR and GPT (up to 4 primary MBR partitions and 2 TiB; extended-partition EBR chains are walked on input). VHD, VHDX, VMDK, VDI, QCOW2 and UDIF DMG virtual disk containers convert between each other's logical disk bytes, read and written in pure Rust; no filesystem is interpreted and no extraction path exists. See [Disk images](#disk-images). |
| 3D models | 3MF, STL, GLB, glTF, OBJ, PLY, FBX, COLLADA (DAE) | STL, OBJ, GLB, PLY | Mesh-to-mesh conversions in pure Rust: STL uses `stl_io`, OBJ uses `tobj`, glTF/GLB uses `gltf`, PLY uses `ply-rs` for reading and a direct binary writer, 3MF is ZIP+XML, COLLADA is XML, and FBX is parsed in both ASCII and binary containers. STL and 3MF are Z-up and rotate into the Y-up frame the other formats use; COLLADA's `<up_axis>` and `<unit>` are applied. 3D models do not render to raster images (the site's three.js renderer is out of scope), and glTF files with external buffers, Draco-compressed meshes and FBX animation/skinning are not read. |

## Archives

The archive readers and writers live in `src/archive_formats.rs` and share the
same `MemberSink` path, duplicate, entry-count and byte limits as ZIP, TAR, RAR
and 7z. Compressed streams (bzip2, XZ, Zstandard, compress `.Z`, LZMA, LZMA86,
Base64, Intel HEX, PPMd, MSLZ) extract a TAR payload into its entries when the
decompressed bytes look like TAR, and otherwise produce one file named after the
input with the compression suffix removed. Container readers cover AR, CPIO
(newc, CRC, odc and old binary), LZH/LHA, CAB, ISO 9660, CHM, ARJ, XAR, RPM
(gzip, bzip2, XZ, Zstandard, LZMA or stored CPIO payloads), MSI (OLE2 streams),
Mub universal binaries and Android sparse images. `src/wim.rs` reads WIM
images through `wim-format` (extracting the first image) and writes
uncompressed single-image WIMs; `src/lpimg.rs` reconstructs Android Logical
Partition super-image partitions through `liblp-rs`; `src/nsis.rs` extracts
NSIS installer payloads through `nsis`. The writers produce 7z (LZMA2),
bzip2-compressed TAR and XZ-compressed TAR, and the existing archive targets
also accept the new inputs for re-packing. Partition tables and virtual disk
containers are handled by the separate disk-image path (see
[Disk images](#disk-images)), not as archives. The remaining archive-like
formats (HXS, UEFI capsule `scap`, split `001`) are not implemented.

Filesystem images are input-only archive containers: their files are extracted
through the same `MemberSink` and re-packed into the chosen archive target,
matching the site's 7-Zip handler. The readers live in
`src/filesystem_images.rs` and are pure Rust:

- **ext2/3/4** (`.ext`) uses `ext4-view`; directories and regular files are
  walked, and the image is copied into the reader's owned buffer.
- **FAT12/16/32** (`.fat`) uses `fatfs` through a read-only cursor.
- **NTFS** (`.ntfs`) uses `ntfs`; DOS-namespace duplicates and the fixed root
  metadata files (`$MFT` and the other `$` system files) are skipped.
- **HFS+/HFSX** (`.hfs`) uses `hfsplus`; a classic HFS wrapper (`BD`) carrying
  an embedded HFS+ volume is unwrapped. A bare classic HFS volume is refused
  with a typed `ArchiveDecoder` error.
- **APFS** (`.apfs`) uses `apfs`; a multi-volume container prefixes each
  volume's entries with `Volume1`, `Volume2`, and so on, matching 7-Zip.
  Encrypted volumes are refused.
- **SquashFS** (`.squashfs`) and **CramFS** (`.cramfs`) use `fs-squashfs` with
  `disk-core`; SquashFS gzip, XZ, Zstandard, LZ4 and LZO compression are
  decoded in pure Rust.
- **UDF** (`.udf`) uses `udf-core` for physical partitions; virtual (VAT),
  sparable and metadata partitions are refused with a typed error. A hybrid
  ISO/UDF image named `.iso` stays on the ISO 9660 path.

## Disk images

The disk-image readers and writers live in `src/disks/`. Every conversion is
one partition-table or disk-container format to one other: the logical disk
bytes are streamed from the source container into the target container, and no
filesystem is interpreted, mounted or extracted. Partition conversions keep
each partition's start LBA, length, type family and boot flag.

- **MBR ↔ GPT** (`partition.rs`) is pure Rust with its own CRC-32 and GUID
  generation. MBR input can be a 512-byte sector or a full disk image; extended
  partitions are walked through their EBR chain on input. GPT output carries the
  protective MBR, primary and backup headers and partition entries, and a
  partition that would collide with the GPT header area is refused. GPT → MBR
  refuses more than four partitions or any partition past the 2 TiB / 32-bit
  LBA limit, and clears the old GPT structures from a full disk image.
- **VHD** (`vhd.rs`) reads fixed and dynamic disks and writes dynamic disks
  with 2 MiB blocks. Differencing disks are refused.
- **VHDX** (`vhdx.rs`) reads dynamic and fixed disks through `dsk-vm` (dirty
  logs and differencing disks are refused) and writes dynamic 1 MiB-block
  VHDX images with CRC-32C headers, region tables and metadata.
- **VMDK** (`vmdk.rs`) reads monolithic sparse, streamOptimized and embedded
  flat descriptors through `vmdk-core` (external multi-file extents are
  refused), and writes monolithic sparse images through `dsk-vm`.
- **VDI** (`vdi.rs`) reads VDI 1.1 images through `dsk-vm` and writes dynamic
  1 MiB-block images with its own header and block map.
- **QCOW2** (`qcow.rs`) reads and writes QCOW2 v2/v3 through `dsk-vm`; QCOW
  v1, backing files, snapshots and compressed clusters are refused with a
  message.
- **DMG** (`dmg.rs`) reads UDIF images and writes zlib-compressed UDIF images
  through `udif`; the raw disk is limited to 1 GiB in memory for the DMG
  writer.

Not implemented here: the archive-like 7-Zip formats (HXS, UEFI capsule
`scap`, split `001`), and QCOW v1 / compressed QCOW2 clusters. Filesystem image inputs live in `src/filesystem_images.rs` (see
[Archives](#archives)).

## 3D models

The 3D model readers and writers live in `src/models/`. Every conversion is one
mesh format to another: `3mf`, `stl`, `glb`, `gltf`, `obj`, `ply`, `fbx` and
`dae` are inputs, and `stl`, `obj`, `glb` and `ply` are outputs. The internal
mesh is Y-up and triangle-indexed; STL and 3MF are Z-up and are rotated by
-90 degrees about X on read and back on STL write, matching the website's
three.js loaders and exporters. COLLADA's `<up_axis>` and `<unit meter>` are
applied, and FBX's `UpAxis` is honoured. Normals are preserved where the source
has them and computed as smooth vertex normals otherwise; PLY and glTF vertex
colours are carried through to PLY and GLB.

- **STL** is read as ASCII or binary by `stl_io` and written as binary STL with
  recomputed face normals.
- **OBJ** is read by `tobj` with triangulation and a single index; quads and
  n-gons are fan-triangulated. Writing emits `v`, `vn` and `f v//vn` records.
- **glTF/GLB** is read by `gltf` with embedded buffers (GLB or data URIs);
  external `.bin` buffers, Draco compression and lines are not read. GLB output
  is a single mesh with POSITION, NORMAL, optional COLOR_0 and indices, or a
  POINTS primitive when the source has no faces.
- **PLY** is read by `ply-rs` (ASCII, binary little-endian and binary
  big-endian) and written as binary little-endian with positions, normals,
  optional RGBA colours and triangle faces. `ply-rs`'s writer has a list-length
  bug, so the writer is a direct binary encoder.
- **3MF** is a ZIP package; the model part is found through `_rels/.rels` or
  `3D/3dmodel.model`, and objects, meshes, components, build items and their
  transforms are assembled. Production-extension external model parts are not
  followed.
- **COLLADA** is parsed as XML: geometry sources, `<vertices>`, triangles,
  polylists, polygons, tristrips/trifans, visual-scene nodes, matrices,
  translate/rotate/scale, `instance_geometry` and `instance_node`.
- **FBX** is parsed in both the ASCII and binary containers: geometry
  (`Vertices`, `PolygonVertexIndex`), model transforms (`Lcl Translation`,
  `Lcl Rotation`, `Lcl Scaling`, `PreRotation`, `RotationOrder`), the `OO`
  connection graph, and `GlobalSettings` `UpAxis`. Animation, skinning,
  materials and textures are ignored.

3D models do not render to PNG, JPEG or WebP: the website uses three.js and
WebGL for that, which is a renderer rather than a format conversion. The
website's `gltf` input is also read here even though the site itself only
exports GLB.

## Web-only handlers not yet ported

the full Pandoc converter,
the comic packer that builds a CBZ/CBT/CBR/CB7 from loose images, and the
remaining game and music handlers (see the Niche formats row for what is now
native). Those handlers depend on JavaScript/WASM libraries or external tools
that do not have a verified native equivalent in this crate. The markup subset
already covers XML, RTF, LaTeX and the small pandoc formats, and `.typ` is read
by a structural Typst subset reader; full Typst typesetting (code-mode
evaluation, packages, proper math layout) is not implemented. C/C++/assembly
source is compiled to `.s` through an installed clang/gcc, and Portal 2 `.dem`
files are parsed structurally into JSON/text and a top-down camera-path image
rather than played back in a 3D scene.
The ebook family is no longer on that list: the native app reads EPUB 2 and 3,
MOBI and AZW3, writes EPUB, MOBI 6 and AZW3 from text, Markdown, HTML, PDF and
the other document inputs, renders EPUB to PDF, and refuses DRM. See
[Ebooks](#ebooks). HTML and Markdown to PDF are
native too, through the shared layout engine, and RTF and LaTeX are read
natively; the rest of the Pandoc/Typst graph (other office format conversion,
full Typst compilation) stays on the web.

Office documents used to be in that list and are not any more, but the native
handler is narrower than the web app's two paths. The web app converts *between*
office formats — docx ↔ odt ↔ html ↔ markdown and the rest of `pandoc`, which is
a WASM build of a document converter — and `pptxRenderer` draws slides. The
native handler reads the same containers, extracts their content into text and
data, renders DOCX, PPTX, XLSX, ODT and ODP to PDF through a pure-Rust layout
engine (see [Office documents to PDF](#office-documents-to-pdf)), and renders
DOCX, PPTX, XLSX, ODT and ODP to images through the same layout engine. It writes DOCX (from text,
markup, office and EPUB inputs) and XLSX (from tabular and office inputs), but
no pptx or odt. A docx → odt or pptx → odt request is the web app's path and
stays there.

## AVIF and HEIC

Both are decoded in-process by pure-Rust crates: there is no external tool, no C
library and nothing for a user to install. Detection is by the ISO BMFF `ftyp`
brand, so both are also selectable in the format list and reach every image
target and PDF like any other image.

**AVIF** — the container, item derivations and colour conversion come from
`gamut-avif`; the AV1 codestream from `rav1d`, the Rust port of `dav1d`, built
with `default-features = false` because its `asm` feature assembles vendored x86
assembly with NASM, which would be a build-time tool outside Rust. 8-bit content
decodes to RGBA8 and 10/12-bit content to RGBA16, which the outputs that can
carry it (PNG, TIFF, Farbfeld) keep. Alpha auxiliary items, `grid` tile assembly,
the `clap`/`irot`/`imir` transformative properties and the AVIF `Exif` item
(including orientation) are handled. Still AVIF is encoded in pure Rust by
`gamut-avif`'s `AvifEncoder` (lossless; 8-bit inputs as RGBA8, 16-bit inputs as
RGBA16 coded at 12-bit; EXIF and an ICC profile are carried when the source has
them). An image *sequence* (`avis`) is decoded from its `moov` track in pure
Rust: each AV1 sample is fed to `rav1d`, the planes are converted with
`gamut-color`, the per-frame delays come from `stts` and the loop count from
`elst`/`tkhd`; an alpha auxiliary track (`auxv` with `tref`/`auxl`) is decoded
and merged. What is not: an AVIF whose first `colr` is an ICC profile instead of
CICP `nclx` colour is refused with a typed error rather than decoded with the
wrong colours, because CICP colour is what the decoder converts; chroma is
upsampled nearest-neighbour for 4:2:0/4:2:2 sources; an image sequence's
track-level `clap`/`irot`/`imir` transforms and `prem` premultiplied alpha are
not applied.

**HEIC/HEIF** — `heifer` decodes the container and the HEVC codestream, HEVC
included, in pure Rust and with no `unsafe`. 8-bit content decodes to RGBA8 and
10/12-bit content to RGBA16. The `clap`/`irot`/`imir` container transforms, grid
tiles, alpha auxiliary items and the EXIF orientation tag are applied, and
samples are colour-managed to sRGB from an embedded ICC profile when there is one
(phone photos are usually Display P3). What is not: an HDR file whose transfer is
PQ or HLG is refused with a typed error rather than flattened (`heifer` has a
separate gain-map API that this app does not drive); an image *sequence*
contributes its primary image only; and an EXIF orientation is ignored for a file
that also carries an `irot`/`imir` transform, because the decoder has already
applied that one and rotating again would turn the image twice.

**Why HEIC ships, and what that accepts** — the blocker used to be read as two
problems: an LGPL/C decoder, and HEVC patent licensing. The first is gone:
`heifer` is MIT OR Apache-2.0, has no `unsafe` and no C, and decodes real
iPhone-style photos correctly. The second is real and was **accepted knowingly by
the project owner**: HEVC decoding carries patent licensing that a static binary
redistributing a decoder walks into, and a permissive copyright licence from the
decoder author grants no patent rights. That decision is recorded here
deliberately. Do not re-open it as though it were an oversight, and do not add a
second HEVC implementation without the same decision.

## JNG

JNG is decoded and encoded in pure Rust. The container is PNG-style chunks
around a JPEG datastream (`JDAT`); the JPEG is decoded by the `image` crate and
the optional alpha mask is read from either the PNG grayscale `IDAT` chunks
(wrapped in a synthetic grayscale PNG so every bit depth, filter and interlace
mode is handled) or the JPEG grayscale `JDAA` chunks. Encoding writes a baseline
JPEG and, when the image has transparency, an 8-bit PNG-style `IDAT` alpha mask;
opaque images carry no alpha chunks. What is not: 12-bit JPEG
(`image_sample_depth` 12) is refused with a typed error, and EXIF/ICC metadata
is not carried into JNG. JNG is still-only: an animated source written as JNG
takes its first frame.

## Animated images

GIF, WebP, APNG, JPEG XL and AVIF can all carry an animation. The native app
reads every frame of an animated input, composites it to a full canvas and
re-encodes it for the target, keeping the per-frame delays and the loop count.
A still input stays still: a single-frame source written to an animated-capable
target produces a still file with no animation chunks.

- **APNG** — decoded and encoded in pure Rust. `image`'s PNG decoder composites
the frames (8-bit RGBA; 16-bit APNG frames are not supported by that decoder)
and the `png` crate writes the `acTL`/`fcTL`/`fdAT` chunks, already in the tree
through `image`. Animated GIF, WebP, APNG, JPEG XL and AVIF inputs convert to
APNG with every frame, delay and loop count; a still PNG written as APNG is a
plain PNG with no `acTL` chunk, and APNG written as PNG takes the first
animation frame. APNG is detected by its `acTL` chunk as well as its `.apng`
extension, so an APNG named `.png` is still recognised as APNG.

- **JPEG XL** — decoded (still and animated) in pure Rust by `jxl-oxide`
  (MIT OR Apache-2.0), which renders every animation keyframe with its
  duration and loop count. Still JXL is encoded in pure Rust by `jxlite`
  (MIT OR Apache-2.0, zero dependencies) as a lossless modular codestream.
  Animated JXL output is **not supported**: no permissively licensed
  pure-Rust encoder writes JXL animations, ffmpeg's libjxl encoder is
  still-only, and the one pure-Rust animated encoder (`jxl-encoder`) is
  AGPL-3.0-only or commercial, which is a licensing decision for the project
  owner. An animated JXL converted to JXL keeps its source bytes unchanged;
  any other animated source written as JXL produces a still JXL of its first
  frame. 16-bit JXL is decoded to 8-bit RGBA.

- **AVIF** — decoded and encoded in pure Rust. An `avis` sequence's `moov`
  track is read directly: `stts` gives each frame's delay, `stsc`/`stsz`/`stco`
  locate the AV1 samples, `rav1d` decodes them, `gamut-color` converts the
  planes, and `elst`/`tkhd` give the loop count (no edit list or an indefinite
  duration means loop forever; a non-repeating edit list plays once; a repeating
  one plays `ceil(track_duration / segment_duration)` times). An alpha auxiliary
  track is decoded and merged. Writing an animation encodes every frame as a
  lossless AV1 intra frame with `gamut-avif` and muxes the samples into an
  `avis` file with an `av1C` sample entry, `stts` delays and an `elst` loop
  count; when any frame has transparency, an `auxv` alpha track with `auxi` and
  `tref`/`auxl` is written too. The output is intra-only (no inter-frame
  prediction), so it is larger than an encoder that uses AV1 inter frames, and
  animation frames are 8-bit RGBA.

- **GIF87a** — output only, still-only: the image is flattened onto the
  background, encoded as a single-frame GIF and rewritten to the GIF87a header
  with every extension block (graphic control, application, comment) removed,
  because GIF87a has no transparency or animation extensions. GIF87a input is
  read by the ordinary GIF decoder.

## PDF rasterisation

Pages are rasterised in-process by `hayro` 0.9 (Apache-2.0 OR MIT, pure Rust,
`#![forbid(unsafe_code)]`): no C library, no external binary, nothing to
install, and no network access. Its default features bundle permissively
licensed substitutes for the 14 standard fonts and the predefined CMaps, so a
document that embeds no font still draws real glyphs rather than boxes, and a
document that embeds a subset uses the embedded one. Rasterising the committed
Chrome fixture reproduces its source colours exactly and its text as
anti-aliased glyphs (`native/src/pdf.rs` asserts both).

The contract copies the web app's pdfjs handler, because PDF is the one input
where one file in does not mean one file out:

- **One output file per page**, named `<stem>_<page>.<ext>` with a zero-based
  page number, so a three-page `report.pdf` becomes `report_0.png`,
  `report_1.png` and `report_2.png`. The user keeps the pages they want.
- **One pixel per point** (72 dpi). pdfjs renders `getViewport({scale: 1})`,
  which is the page's own point size, and floors it to whole pixels; this module
  does the same. There is no size option to expose that scale, because the
  native app has no equivalent of the web app's width/height options.
- **Opaque white background**, matching pdfjs's `background:
  "rgb(255,255,255)"`, so a page whose content leans on transparency is backed
  by paper instead of coming out with a cut-out.

Each page is handed to the encoder as soon as it is drawn, so a long document
never exists in memory as a whole. Two limits are enforced per page instead of
per document: 8192 pixels on either edge, because the rasteriser addresses a
page with 16-bit coordinates, and 4096 x 4096 pixels of area, which is 64 MiB as
RGBA. A page over either limit returns `PdfPageTooLarge` naming its page number
and size rather than being rendered badly; A0 and a 2 m poster both fit.

What does not render: an encrypted document returns `PdfEncrypted`, because
`hayro` cannot decrypt; a document it cannot parse returns `Pdf` with the
reason, and a panic inside the renderer is caught at the page boundary and
reported the same way rather than taking the app down. The gaps `hayro`
documents for every viewer that is not Acrobat — knockout groups, CMYK blending,
3D content — come with it.

## PDF page SVGs

`hayro-svg` 0.9 (same project and licence, pure Rust) walks the same
interpreted page and writes a vector document instead of a bitmap. It feeds the
one `OutputFormat::Svg` target, which chooses the PDF page route from the input
kind; `svgz` writes the same page documents gzip-compressed. See
[SVG and SVGZ](#svg-and-svgz) for how the font specimen, the page and the trace
share one format.

Everything about page handling is shared with rasterisation: one output file per
page named `<stem>_<page>.svg`, a zero-based page number, and each page written
as soon as it is converted. Nothing is sampled, so the 8192-pixel edge and
4096 x 4096 area limits do not apply. The document is sized in points — the
`viewBox` is the page's own size (`0 0 594.96 841.92` for A4) — and an opaque
white background matches the raster path. Shapes stay geometry and text becomes
glyph outlines (`<path>`/`<use>`), so the fixture's rules are `<rect>` elements,
there is no `<image>` fallback, and the text is not selectable in the SVG.
`hayro-svg`'s default `embed-fonts`/`embed-cmaps` features carry the same
permissive substitutes as the rasteriser, so a page that embeds no font still
outlines real glyphs. The committed fixture converts to a valid 388 KB SVG, and
`native/src/pdf.rs` asserts the viewBox, the vector fill and the absence of a
raster fallback.

## PDF to Office page images

A PDF has no editable layout this app can reconstruct, so `pdf → docx` and
`pdf → pptx` write each page as a picture rather than inventing Word paragraphs
or PowerPoint shapes. The DOCX writer uses the same `hayro-svg` page SVGs as
`svg`, one `word/media/imageN.svg` per page, placed in a DrawingML
picture with `asvg:svgBlip`; the first page sets the section size with zero
margins and later pages start on a new Word page. The PPTX writer uses the
rasteriser's PNG pages, one `ppt/media/imageN.png` per slide, with the first
page setting the slide size and every page scaled to fit and centred. Both
packages are assembled directly with `zip` and `quick-xml` — no LibreOffice,
no pandoc, no external binary. Text in the result is not selectable; the page is
an image. `pdf → xlsx` remains unsupported: there is no spreadsheet layout to
reconstruct and no xlsx writer in the app.

## PDF-compatible AI

`ai` is written as a PDF-compatible Illustrator document: a PDF input is copied
into the `.ai` file unchanged, and an image or SVG input is embedded in a PDF
page through the same image-to-PDF path. EPS, PS and EPI inputs go through the
pure-Rust `stet` interpreter's vector PDF output; XPS, PCL and Type 1 font
inputs are rasterised and embedded like other images. Illustrator and other PDF
readers open the result; it carries no native Illustrator editing data, layers
or artboards. AI is also read as an input: PDF-compatible AI files go through
the PDF path, legacy PostScript AI files go through the PostScript/EPS path,
and `ai → pdf` keeps PDF-compatible bytes unchanged or converts PostScript
through `stet`.

## Page-image PPTX from documents

`pptx` accepts PDF and also DOCX, PPTX, XLSX, HTML, Markdown, plain text, RTF
and EPUB. A non-PDF input is first rendered to PDF through its normal path and
then each PDF page becomes one PNG slide through the same page-image PPTX writer
used for `pdf → pptx`. The slides are pictures, not editable PowerPoint shapes.

## PostScript, PCL, XPS and MPC

These are the remaining ImageMagick-listed formats the native app covers. All
decoding is pure Rust, with no Ghostscript or other external binary:

- **EPS, PS and EPI input** — rendered at 72 dpi by `stet` 0.13 (Apache-2.0 OR
  MIT, pure Rust), with the interpreter's safer mode and output suppression
  enabled. A single-page document becomes one image; a multi-page PS/EPS/EPI
  becomes one image per page named `<stem>_<page>.<ext>`, matching the PDF page
  naming. EPS, PS and EPI inputs also convert to PDF and AI through `stet`'s
  vector PDF writer. `stet` is a PostScript Level 3 interpreter, not a full
  Adobe RIP; device-specific operators and unusual fonts can still fail with a
  typed decode error.
- **PFA and PFB input** — Type 1 fonts are parsed by `stet-fonts` 0.13 and
  rendered as an 800×480 specimen grid of printable ASCII glyphs from the font's
  own charstrings. PFA and PFB are input-only, matching ImageMagick's read-only
  listing and the site's format table; the native app does not write either.
- **XPS input** — fixed-page XPS packages are rendered by `postscribe` 0.1
  (Apache-2.0, pure Rust). It handles the first fixed page and `<Path>` fills
  with `M`/`L`/`Z` geometry; glyph runs, images, gradients and multi-page XPS
  are not rendered yet. XPS is input-only, matching the site.
- **PCL input and output** — the reader handles PCL 5 raster commands: source
  width/height, Configure Image Data for direct RGB or 1-bit monochrome,
  compression methods 0–3 (unencoded, RLE, PackBits and delta row), repeated
  rows and row skips. Vector PCL and PCL XL are not decoded. The writer emits a
  PCL 5e RGB raster job with `ESC E`, `*r` dimensions, `*v6W` direct RGB and
  uncompressed `*b` rows.
- **EPS, PS and EPI output** — `eps` is an EPSF-3.0 single-page document whose
  body is a Level 2 `colorimage` operator fed by a hex-encoded RGB raster; `ps`
  is the same raster in a PostScript document with a `setpagedevice` page size;
  `epi` is the EPSF document with a 1-bit `%%BeginPreview` block. Every image
  target input (raster, SVG, PDF pages, office, HTML, Markdown and plain text)
  can become these formats; a PDF produces one file per page with the same
  zero-based page suffix as the image targets. The output is raster inside
  PostScript, not vector tracing, and is verified with Ghostscript.
- **MPC output** — writes an ImageMagick 6 Q16 `DirectClass` `.mpc` header and
  its companion `.cache` pixel file as two output files (`<stem>.mpc` and
  `<stem>.cache`, or `<stem>_<page>.*` for multi-page inputs). The cache is
  8 bytes per pixel in blue, green, red, opacity order, and the header carries
  `magick-signature=1951341353`. MPC input is not supported: the format is a
  header plus a separate cache file, and the single-file conversion API cannot
  supply the companion `.cache`. This is the one remaining gap against
  ImageMagick's MPC `from` support.

## BBCode writer

`bbcode` is written from the HTML produced by the office, markup, RTF, LaTeX
and ebook readers, or from extracted PDF text, following pandoc's official
BBCode writer shape: level-1 headings become `[u][b]...[/b][/u]`, level-2
`[b]`, level-3 `[u]`, paragraphs are separated by blank lines, lists use
`[list]`/`[list=1]` with `[*]` items, tables use
`[table]`/`[tr]`/`[th]`/`[td]`, block quotes use `[quote]`, code blocks use
`[code]`, and inline emphasis maps to `[b]`, `[i]`, `[u]` and `[s]`. Links
become `[url=...]` or `[email=...]` and images `[img ...]src[/img]`.

## RTF writer

`rtf` is written as a Rich Text Format document from the HTML produced by the
office, markup, RTF, LaTeX and ebook readers, or from extracted PDF text. It
maps headings to larger bold paragraphs, paragraphs to `\par`, inline
bold/italic/underline/strike/code to RTF groups, lists to `\bullet` or numbered
items, tables to `\trowd`/`\cell` rows, and non-ASCII characters to `\uN?`
escapes. It is a structural writer, not a full RTF layout engine.

## LaTeX writer

`tex` is written as a standalone LaTeX article from HTML or plain text. The
HTML produced by the office, markup, RTF, LaTeX and ebook readers is mapped
structurally: headings become `\section`/`\subsection`/`\subsubsection`,
paragraphs stay paragraphs, lists become `itemize`/`enumerate`, tables become
`tabular`, and bold/italic/underline/code become `\textbf`/`\emph`/
`\underline`/`\texttt`. Special characters are escaped. A PDF input extracts
its text into paragraphs. The output is a structural document, not a TeX
pretty-printer, and it is not compiled by the app. A LaTeX input renders to
every image target, SVG/SVGZ and EPS by converting its HTML to PDF and then
using the same page rasteriser or SVG writer as other documents.

## DOCX writer

Non-PDF inputs write a normal WordprocessingML document rather than page
pictures: headings (`Heading1`–`Heading6`), paragraphs, bullet list items,
tables with borders and inline PNG pictures, assembled with `zip` and
`quick-xml` and no office suite. Text becomes one paragraph per line; CSV, TSV,
JSON, XML, YAML and TOML become a table through the same tabular rows as the
XLSX writer; HTML and Markdown keep their headings, paragraphs, list items and
tables; DOCX, PPTX and ODT are read as Markdown-shaped text and rebuilt; XLSX,
XLS and ODS become one heading and table per sheet; EPUB is read as HTML and
rebuilt; and every raster input becomes a single inline PNG picture scaled to
fit the page. A PDF still takes the page-image path above. Character formatting
(bold, italic, colour), images embedded in HTML or office inputs, and list
numbering are not carried into the DOCX.

## SVG and SVGZ

The website has one `svg` format and one `svgz` format; the route is chosen by
the input kind, not by inventing a new format for each producer. The native app
does the same: `OutputFormat::Svg` is one target, and `OutputFormat::Svgz` is
the same document gzip-compressed. Both accept the same inputs and pick the
route from the input kind.

| Target | GUI label | CLI | Input | What the document is |
| --- | --- | --- | --- | --- |
| `OutputFormat::Svg` | SVG | `svg` | Raster (every raster the app decodes, SVG/SVGZ excepted) | Paths traced from the pixels: colour regions fitted with curves. |
| `OutputFormat::Svg` | SVG | `svg` | PDF | One document per page, carrying the page's own geometry with text as glyph outlines. |
| `OutputFormat::Svg` | SVG | `svg` | TTF, OTF, WOFF, WOFF2, TTC/OTC | A font specimen: one `<glyph>` per mapped codepoint, not a picture of text. |
| `OutputFormat::Svg` | SVG | `svg` | SVG, SVGZ | Passed through, or decompressed from SVGZ. |
| `OutputFormat::Svgz` | SVGZ | `svgz` | The same inputs | The same document inside gzip. |

The website's other SVG producers — `htmlToSvg`, `typst`, `vectorDrawable` and
`opusMagnum` — are not ported as native input kinds, so those routes are not
offered; they would feed the same `svg` target if they were. The invented
`svg-trace` and `svg-page` names are gone from the CLI, the GUI, `--list-formats`
and the library. A batch that mixes raster images and fonts is fine: each file
takes the route its own kind needs, and the output is still one `.svg` per
input (or one per PDF page).

The website's `SpecialFormats.ANY` placeholder is filtered out of the website's
own format list, and the native app keeps `InputFormat::Any` and
`InputFormat::Mixed` as internal states only. An unknown file still offers the
archive targets, but neither state appears in the GUI input-format picker, the
no-file format list or `--list-formats`.

## Vector tracing

Tracing turns a decoded raster into a new document: the pixels are grouped into
colour layers, each layer's boundary is fitted with curves, and the paths are
written back to front. `vtracer` 0.6.5 (MIT OR Apache-2.0, pure Rust) does the
grouping and the fitting. It is handed the pixels `load_image` already decoded,
so no new image decoder was written and every raster input — PNG, JPEG, WebP,
GIF, BMP, TIFF, ICO, PNM, TGA, QOI, HDR, Farbfeld, DDS, AVIF, HEIC — traces.
SVG input is excluded: it is already vector, and tracing it would rasterise it
first.

The default configuration is `vtracer`'s default shape: 6-bit colour precision,
a layer difference of 16, a 4-pixel speckle filter, spline paths with a
60-degree corner threshold, and two decimal places on the coordinates. Each
choice was measured rather than assumed, on the two committed fixtures:

The website's `svgTrace` handler exposes two options, so the native app exposes
them too instead of turning them into formats: `--trace-preset` takes the
site's 16 preset names (`default`, `posterized1`, `posterized2`, `curvy`,
`sharp`, `detailed`, `smoothed`, `grayscale`, `fixedpalette`,
`randomsampling1`, `randomsampling2`, `artistic1`–`artistic4`, `posterized3`)
and maps each onto `vtracer`'s parameters; `--trace-colors` (2–256) quantizes
the image with a deterministic median-cut palette before tracing. The GUI shows
the same two controls under Tracing when the target is SVG or SVGZ and the
input is a raster. The default preset and an unset colour count reproduce the
measured configuration below.

- **Colour precision 6, layer difference 16.** Raising them to 8 bits and 48
  levels moves the mean round-trip error by under 0.5/255 while multiplying the
  path count (64 to 98 paths at 320x240, 256 to 1112 at 1.9 MP) and roughly
  doubling the time. Path count is what turns a trace into a blob.
- **Spline over polygon.** Polygon output is 3.7 times smaller — 32 KiB against
  119 KiB for the same 64 paths on the photo fixture — and the error at native
  size cannot tell the two apart. A trace exists to be scaled, though: rendered
  16 times up against the logo's circle, the spline boundary sits 0.15 px (RMS,
  worst 0.27) from the true edge while the polygon chords it at 0.33 px (worst
  0.52) and always to the inside, which is 8 px of visible faceting at that
  scale.
- **A 4-pixel speckle filter.** Without it, the grain in a photograph becomes
  thousands of one-pixel paths.

Measured through the conversion path on the release build: the five-colour logo
comes back as 5 paths and 1,501 bytes with a mean error of 0.64/255 and 99% of
pixels exact; the synthetic photograph comes back as 64 paths and 120 KiB with a
mean error of 5.06/255 and a 99th percentile of 19. The tests assert those
bounds and the path counts, and they render the trace back through `resvg`
instead of checking that a file was written.

Tracing cost grows faster than the pixel count: 0.07 s at 320x240, 7.8 s at
1.9 MP, 26 s and 400 MB at 4 MP, 59 s and 850 MB at 8 MP. The limit is therefore
4096 pixels per side and 4,000,000 pixels in total, both checked before a pixel
is clustered, and anything larger returns `TraceTooLarge` instead of grinding. A
12-megapixel phone photo is refused for that reason and has to be resized first,
which is a deliberate trade rather than a missing path.

A fully transparent pixel carries no colour, and encoders commonly store black
there, so the tracer writes white into those pixels before clustering while
keeping the alpha. A transparent background large enough for the tracer to key
out stays transparent; one it does not key out becomes white rather than a black
shape.

## HTML and Markdown to PDF

HTML and Markdown render to PDF in-process through the same `printpdf` 0.14
`from_html` (azul-layout) engine and vendored Liberation/Droid Sans Fallback
fonts as office documents. Markdown is parsed as CommonMark with the tables,
footnotes, strikethrough and task-list extensions (`pulldown-cmark`), then
both inputs go through the same path: `html5ever` reads the markup into a DOM,
the DOM is written back out as well-formed XHTML, and the layout engine
paginates it. `printpdf` and `azul-layout` are pure Rust under
MIT/BSD-3-Clause, so there is no C toolchain, no external tool and no network
access at conversion time.

**HTML.** The browser-grade `html5ever` parser accepts unclosed tags, bare
entities and malformed nesting, and the serialiser closes every element and
quotes every attribute. Inline `style` attributes and `<style>` blocks are
kept, with the default stylesheet first and the document's own CSS after it so
author rules win. Scripts, iframes, media, form controls, external stylesheets
and `<link>`/`<meta>` elements are dropped; `<form>` and `<picture>` wrappers
are unwrapped so their content survives. Links keep `http`/`https`/`mailto`/
`#` targets and lose `javascript:`/`data:`/`vbscript:`/`file:` URLs. Inline
`<svg>` and MathML are not drawn.

**Markdown.** Headings, paragraphs, emphasis, strikethrough, inline code,
fenced code blocks, blockquotes, ordered and unordered lists (including nested
lists), task lists, tables, links, images, footnotes and horizontal rules are
rendered. Task-list checkboxes become `[ ]` / `[x]` text because form controls
are not drawn. Raw HTML in Markdown goes through the same `html5ever` path.

**Images.** Only data-URL images are embedded: conversion is handed bytes, not
a folder, and nothing is fetched at conversion time. PNG, JPEG, SVG and the
raster formats the image reader handles are accepted; the image is decoded and
re-encoded when needed, and its size comes from the `width`/`height` attributes,
the inline style, or its natural dimensions, capped to the page's content area
so it fits on one page. Remote and relative image URLs are dropped.

**Stylesheet and options.** The default stylesheet covers headings, paragraphs,
bold/italic/underline/strike-through, inline code and code blocks, blockquotes,
links, tables, lists, definition lists, images, rules, footnotes and page
breaks (`.page-break`, `.__page`, `.epub-section`, and CSS `break-before` /
`page-break-before`). The page size, orientation and margin come from the PDF
options, and the font-size option sets the base body size (headings scale with
it). `@font-face`, CSS `background-image: url()` and `@page` are not read; page
geometry comes from the options, not the document.

**Limits and errors.** The input and the generated HTML may each be at most
64 MiB, and a document may carry at most 512 images of at most 64 MiB each.
The page count is capped by the same `MAX_PDF_PAGES` limit as the PDF reader.
A layout-engine panic is caught and returned as `MarkupPdf` instead of taking
the app down. The site's own HTML → PDF path only maps inline styles and page
breaks (Pandoc → Typst); keeping `<style>` blocks is parity-plus, not full
browser CSS fidelity.

## Office documents to PDF

DOCX, PPTX and XLSX render to PDF in-process. The reader turns the package's
XML into a small, well-formed XHTML document and hands it to `printpdf` 0.14's
`from_html` (the `azul-layout` CSS layout engine), which paginates it and writes
the PDF. `printpdf` and `azul-layout` are pure Rust under MIT/BSD-3-Clause, so
there is no C toolchain, no external tool and no network access at conversion
time. ODT renders its headings, paragraphs, nested lists and tables, and ODP
pages become PDF page breaks; ODS and legacy XLS are not rendered and stay on
the text/data path.
`epub → pdf` uses the same shared engine and vendored fonts; see
[Ebooks](#ebooks).

**Fonts.** The layout uses vendored faces under `native/assets/fonts`:
Liberation Sans, Serif and Mono (SIL OFL 1.1) for Latin text and
DroidSansFallbackFull (Apache-2.0) for CJK. The system font list is not scanned,
so the output is the same on every machine and a missing font cannot change the
page. A document that names another font is laid out in the matching Liberation
face.

**DOCX** keeps the body flow: headings (`w:pStyle` heading levels), paragraphs,
bold/italic/underline/strike-through, text colour, highlight, font size and
family, left/centre/right/justify alignment, nested bullet lists, tables
(`w:gridSpan` becomes `colspan`; a vertically merged continuation is an empty
cell), inline images (PNG, JPEG, SVG and the raster formats the image reader
handles), and explicit page breaks (`w:br type="page"` and
`w:pageBreakBefore`). Text boxes, headers and footers, footnotes, endnotes and
comments are not body content and are skipped. Numbering schemes are not read:
every list item is a bullet at its level.

**PPTX** uses the slide size from `p:sldSz` as the page size and lays shapes out
absolutely from their `a:xfrm` boxes, including the child-to-slide mapping of
`p:grpSp` groups. Text boxes, tables and pictures are placed at their boxes; a
placeholder with no `a:xfrm` is folded into the nearest positioned box, and a
deck whose shapes carry no `a:xfrm` at all falls back to a flow layout. Charts
and SmartArt are skipped (the chart part is not read; text boxes the slide
itself carries are still drawn), and shape fills, borders and connectors are
not drawn.

**XLSX** writes one page per sheet: the sheet name as a heading and the used
range as a table, with numbers right-aligned and trailing empty cells and empty
rows dropped. Cell formatting, formulas (the cached value is shown), images and
charts are not rendered.

**Limits and errors.** A document may carry at most 512 images of at most 64 MiB
each, and its generated HTML may be at most 64 MiB. The page count is capped by
the same `MAX_PDF_PAGES` limit as the PDF reader. An encrypted package returns
`OfficeEncrypted`, a corrupt one `OfficeCorrupt`, and a layout-engine panic is
caught and returned as `OfficePdf` instead of taking the app down. The page
size, orientation and margin come from the PDF options; the font-size option
does not apply to office rendering.

## Office documents as data

A docx, xlsx, pptx, odt or ods is a ZIP package of XML parts, and a legacy xls
is a BIFF8 workbook inside an OLE2 compound file. The text and data targets
extract content without layout: an office document becomes its content, and
only the PDF target renders a page (see
[Office documents to PDF](#office-documents-to-pdf)).

**Which format a file is comes from the container, not the name.** A package is
identified by its parts — `word/document.xml`, `xl/workbook.xml`,
`ppt/presentation.xml`, or an OpenDocument `mimetype` entry naming text or
spreadsheet — and the extension is consulted only when the container says
nothing. A `.docx` that is really an OpenDocument text is read as one, a `.bin`
that is a docx is read as a docx, and a ZIP with none of those parts is left to
the archive path. The format picker's first-kilobyte sniff sees the same part
names, so a renamed file is classified before any conversion starts.

| Input | Becomes |
| --- | --- |
| DOCX | Text with `#` headings, `-` list items indented by level, and pipe tables in reading order. A table's first row becomes the markdown header, which is what every docx → markdown converter does. |
| ODT | The same text shape, from `content.xml`: `text:h` headings by `text:outline-level`, `text:list-item` bullets, and `table:table` tables. |
| PPTX | `# Slide N` for each slide in presentation order — the order is the one `ppt/presentation.xml` names through its relationships, so a deck whose slides were reordered still comes out in the order a reader sees. Blank slides are skipped. |
| XLSX, XLS, ODS | One CSV per sheet named `<stem>_<sheet>.csv`, or one JSON document, or one text file with `## <sheet>` sections of tab-separated rows. |

For a document or a presentation the JSON target holds the extracted text as a
JSON string, exactly the value a `.txt` input gives, and the CSV target holds
the one-column `text` table a `.txt` input gives. For a workbook the JSON shape
is `{"sheets": [{"name": …, "rows": [[…]]}]}` with cells typed where the format
has a type — numbers as numbers, booleans as booleans, an empty cell as `null`,
a date as an ISO 8601 string — and the CSV shape is the sheet's own values as
text.

**Dates.** Excel stores a date, a time and a duration as one serial number plus a
number format, and the format is not on the cell as calamine hands it over. A
serial with a whole-day part is written as `YYYY-MM-DD`, with the time appended
as `Thh:mm:ss` once it is not midnight; a bare fraction of a day is a time of
day; a cell whose format is a duration is written as hours, minutes and seconds,
with hours unbounded so `[hh]:mm` survives. A cell formatted as a *date* whose
value is a bare fraction is indistinguishable from a time of day without reading
its number format, and is written as a time.

**Limits**, matching the archive reader: a package may hold at most 10,000
entries, a part is read through a 256 MiB cap, and an OpenDocument table is
capped at 4096 columns with repeats of empty cells and rows collapsed rather than
materialised — LibreOffice pads every sheet out to a million empty rows.

**What is not preserved, and why:**

- Numbering schemes. List items keep their level and become `-` bullets; whether
  the source was `1.` or `a.` lives in `word/numbering.xml`, which this slice
  does not read.
- Text boxes, images and drawings. `w:txbxContent`, `w:drawing` and ODF
  `draw:frame` are skipped: their text is not in the paragraph flow, and an
  image cannot become text.
- Footnotes, endnotes and comments. They are separate parts
  (`word/footnotes.xml`, `office:annotation`), not body content.
- Character formatting (bold, italic, colour) and paragraph alignment. The text
  targets carry no attributes to put it in.
- Merged table cells are kept rectangular: a `w:gridSpan` of two writes the cell
  and an empty cell beside it, and a vertically merged continuation is empty.
- Headings deeper than six levels are written as level six, because that is as
  far as Markdown goes.

**What is deliberately not built:** a PPTX or ODT writer, converting between
office formats beyond the DOCX and XLSX writers, and mixed or multi-input
output. A PDF can be written as a page-image DOCX or PPTX because each page is a
picture, not reconstructed layout; see [PDF to Office page images](#pdf-to-office-page-images).
The one-format-in-one-format-out rule means a docx can become text or a PDF, but
not a docx plus a PDF.

## Ebooks

EPUB 2 and EPUB 3 are read in-process by `rbook` 0.7.13 (Apache-2.0, pure Rust);
nothing is shelled out and nothing is installed. An EPUB is a ZIP, so the
container is what identifies it: a file is an EPUB when its first entry is
`mimetype`, stored uncompressed, holding `application/epub+zip`. A `.epub` that
does not say so is a corrupt container, and a ZIP named something else that does
say so is an EPUB.

Reading walks the spine in its own order, so the output follows the book rather
than the central directory; each content document's chapter title is the
navigation document's or NCX's label for it, falling back to the document's own
first heading and then to `Chapter N`. The XHTML is parsed with `html5ever`, the
browser-grade parser, and rendered three ways: plain text (with `br` as a line
break and runs collapsed the way a rendered paragraph collapses them), CommonMark
(headings, emphasis, links, lists, quotes, code and tables), and one HTML file
with each content document in its own `<section class="epub-chapter">`. A
chapter title is written above the text only when the book has more than one
chapter and that chapter carries no heading of its own, so a one-chapter document
does not gain an invented line.

**EPUB to PDF.** Each content document in the spine becomes a chapter. The XHTML
is parsed with `html5ever`, serialised as well-formed XHTML with its images
resolved from the manifest, and handed to the shared `printpdf`/`azul-layout`
engine (the same engine office documents use). Images become PDF image XObjects;
page size, orientation and margin come from the PDF options. A chapter with no
heading gets its navigation title as an `<h1>`. The renderer is a flow layout,
not a browser: it uses a small stylesheet, drops scripts, stylesheets and media,
and does not draw inline SVG.

EPUB output is built from text, Markdown, HTML and PDF and **validated before it
is returned**: the writer re-reads what it wrote and checks that the mimetype
entry is first and stored, that the package carries a navigation document or an
NCX, and that every spine entry resolves to a manifest item. Markdown is parsed
as CommonMark (tables, footnotes, strikethrough and task lists included) and HTML
is read as it is; both split into chapters at their top-level `h1`, and a
document without one becomes a single chapter named after the file. Text becomes
one chapter of paragraphs, and text → EPUB → text round-trips exactly.

**PDF to EPUB.** `pdf → epub` writes a validated EPUB with one chapter per page.
A **tagged PDF** is translated from its `/StructTreeRoot` structure tree:
`hayro`'s marked-content hooks collect the text and raster images for each
MCID, and the structure tags become XHTML (`P`, `H1`–`H6`, `Table`/`TR`/`TH`/`TD`,
`L`/`LI`, `Figure`, `Link`, `Span`, and the other standard tags). Tables,
headings, lists and figures therefore keep their structure instead of being
flattened into paragraphs, and colored text runs keep their color as inline
spans. An **untagged PDF** falls back to `pdf-extract` text
and `hayro` images, groups text into lines and paragraphs, and infers headings
from the relative font size. Raster images are embedded as PNG resources; a page
with neither tagged content nor an extracted image is rendered to a page image
so scanned or vector-only pages still reach the book. `--epub-toc` (or the GUI's
Table of contents toggle) adds a contents page; the EPUB navigation document is
always written. Text is reflowed, not positioned: multi-column layouts are read
in stream order, and vector art is not converted to SVG.

**What is not carried:** stylesheets, fonts and media. One conversion is one
input format to one output format, and a container's own formats are its output
space, so an EPUB becomes text, Markdown, HTML, PDF, MOBI or AZW3, never a resource
directory — and an HTML input cannot bring the images that sit beside it on disk
because the conversion is handed bytes, not a folder. An EPUB's images are
inlined as data URLs in the HTML output, embedded as image XObjects in PDF
output, and dropped from the text and Markdown outputs. A PDF's raster images
are carried into EPUB output; an HTML input's images are still dropped from EPUB
output.

**DRM is refused, not attempted.** An EPUB returns `EbookDrm` when
`META-INF/rights.xml` or `META-INF/sinf.xml` exists, or when
`META-INF/encryption.xml` declares a content cipher; the IDPF and Adobe font
obfuscation algorithms are *not* DRM (they hide only embedded fonts) and pass
through. A MOBI or AZW3 returns `EbookDrm` when its PalmDOC header declares encryption.
Nothing is decrypted, ever, and no password is ever asked for.

**Limits:** an EPUB container holds at most 10,000 entries and may declare at
most 512 MiB of uncompressed content; both are read from the ZIP central
directory before anything is decompressed. An empty spine, or a spine whose
documents carry no text, returns `EbookEmpty`; a container that is not a readable
EPUB returns `EbookCorrupt`. An EPUB → PDF layout panic is caught and returned as
`EbookPdf`, and the page count is capped by `MAX_PDF_PAGES`. A PDF → EPUB
conversion returns `PdfEncrypted` for an encrypted PDF and `Pdf` when the PDF
cannot be parsed; it embeds at most 512 images, each at most 64 MiB and resized
to 1600 pixels on its longest side, and a page with no text or image is
rasterised through the same page-size limits as the PDF rasteriser.

**MOBI and AZW3 are read in pure Rust.** Both are PalmDOC containers, so the
`BOOKMOBI`/`TEXtREAd` type and creator fields identify them before the
extension does. The reader decompresses PalmDOC and HUFF/CDIC text records,
removes trailing entries, splits MOBI 6 text at `<mbp:pagebreak>` tags and
inserts anchors for `filepos` links, and for KF8 (AZW3, including combo
MOBI/KF8 files) reads the INDX/TAGX tables, FDST and skeleton records and
assembles each section from its skeleton and fragments. Images referenced by
`recindex` or `kindle:embed:` are resolved from the resource records. The
chapters are written to an EPUB in memory (validated like every other EPUB
output) and then handed to the normal EPUB path, so a MOBI or AZW3 becomes
text, Markdown, HTML, PDF, PCLM, PWG, DOCX, PPTX, LaTeX, RTF, BBCode or an EPUB.
**MOBI 6 and AZW3 are also written.** Documents and images that can become an
EPUB also target classic MOBI 6 (PalmDOC-compressed HTML, image records and
EXTH metadata, written in `src/mobi_write.rs`) and KF8 AZW3 (through
`epub3-kindle`). `.mobi` is MOBI 6 only: no CSS, embedded fonts or KF8
features, PalmDOC compression only, and no NCX TOC (`--epub-toc` adds a contents
chapter). `.azw3` is KF8-only with no DRM or library cover thumbnails. The site
only reads these formats; the writers are native extensions beyond it.
JXR input and output are not implemented: JXR has no pure-Rust decoder in
the tree. PWG input is not implemented either, because the site only writes
PWG; PWG output is written in `src/pwg.rs`.
JBIG2 input is decoded by `hayro-jbig2`; JBIG2 output is not written. HWPX is
an OWPML ZIP package; its text extraction is not implemented here.

## Metadata

Preserving is the default and there is no setting that turns it off: a
conversion that dropped a colour profile would change how the output looks on
another screen with no clue why. `--list-formats` prints the same boundary in
one line. Metadata is carried per format capability, not by rewriting it:

| Block | Read from | Written to | Notes |
| --- | --- | --- | --- |
| EXIF | JPEG (`APP1`), PNG (`eXIf`), WebP (`EXIF`), TIFF (IFD0, ExifIFD, GPS IFD), AVIF (`Exif` item), HEIC (`Exif` item) | JPEG (`APP1`), PNG (`eXIf`), WebP (`EXIF`), TIFF (IFD0 tags plus an Exif IFD) | The raw TIFF stream is copied, so tags this app does not model survive. |
| ICC profile | JPEG (`APP2`), PNG (`iCCP`), WebP (`ICCP`), TIFF (tag 34675) | JPEG (`APP2`), PNG (`iCCP`), WebP (`ICCP`), TIFF (tag 34675) | Byte for byte; concatenated profile segments are reassembled and split to the target's chunk size. |

**Orientation** is the one tag that is rewritten, because it would otherwise be
applied twice. When the app rotates the pixels — the default
`image_apply_exif_orientation`, or a HEIC/AVIF container `irot`/`imir` the
decoder applies regardless — the carried tag is set to 1. When the app does
not rotate (WebP input, whose orientation this app does not apply, or the
option turned off), the tag is carried unchanged and describes the unrotated
pixels exactly as it did in the source.

**What is dropped, and where:**

- GIF, BMP, ICO, PNM, TGA, QOI, HDR, Farbfeld and PDF have no EXIF or ICC
  container, so a conversion to them loses both.
- AVIF and HEIC ICC profiles are not carried: both decoders colour-manage to
  sRGB, so the source profile no longer describes the pixels and copying it
  would mis-tag them. A HEIC's EXIF is carried.
- A CMYK/YCCK JPEG's ICC profile is not carried, for the same reason: the
  decoder converts to RGB.
- A TIFF input is rebuilt from its descriptive IFD0 tags, its Exif IFD and its
  GPS IFD. MakerNote, the Interoperability IFD and any thumbnail IFD are not
  carried: their values are offsets into the original file and would point at
  the wrong bytes after relocation. A TIFF *output* carries the IFD0 tags, the
  orientation, the Exif IFD and the ICC profile; GPS is not written into TIFF
  because the tag writer has no multi-value RATIONAL form, so a TIFF target
  loses GPS while JPEG, PNG and WebP targets keep it.
- XMP, IPTC and MakerNotes are not handled for any target.

## Audio tags

| Block | Read from | Written to | Notes |
| --- | --- | --- | --- |
| ID3v2 | MP3 | MP3 | MP3 to MP3 copies the source's whole tag verbatim, so frames this app does not model (ReplayGain, chapters) survive; another input to MP3 builds a 2.3 tag with the fields below. |
| Vorbis comments | FLAC, Ogg Opus/Vorbis | FLAC, Opus, Ogg | FLAC to FLAC copies the comment and picture blocks verbatim. |
| iTunes `ilst` | M4A/AAC | — | There is no M4A output, so these tags can only leave M4A for MP3, FLAC or Opus. |
| Cover art | ID3v2 `APIC`, FLAC `PICTURE`, iTunes `covr`, `METADATA_BLOCK_PICTURE` | MP3 `APIC`, FLAC `PICTURE`, Opus/Ogg `METADATA_BLOCK_PICTURE` | One front cover; the picture's MIME type is carried, and sizes are left unknown (`0`) in the FLAC picture block. |
| Fields | title, artist, album, album artist, track number and total, genre, date, comment | same | |

WAV, AIFF and AU have no tag container this app writes, so a conversion to
them drops tags by design. Tags are not carried between different audio tracks
of one container: the file's tags are a file-level property and apply to
whichever track is decoded.

## FFmpeg formats

The website's FFmpeg handler lists 358 formats. After removing the CONV-38
pseudo formats (`null`, `tee`, `hls`, `dash`, `segment`, `image2`, `lavfi`,
`concat`, `data`, `fifo`, `ffmetadata`, `rtp`, `sdp`, ...) and non-file
entries, 303 are real inputs and 143 are real outputs. The native app now
covers 302 of the 303 inputs and 142 of the 143 outputs. The two exclusions are
deliberate: `webp_anim` is not a file extension (the site's animated WebP is
the existing `webp` target) and `hds` is an HDS manifest muxer, not a file
type. `webm_chunk` (`chk`) is likewise a manifest muxer and stays excluded.

### Model

- **Inputs** stay in the existing `Video` and `Audio` rows. Every new extension
  is registered in `VIDEO_INPUT_EXTENSIONS`, `AUDIO_INPUT_EXTENSIONS` and
  `FFMPEG_AUDIO_INPUT_EXTENSIONS` as appropriate, so
  `InputFormat::from_extension` routes it through the ffmpeg path.
  `FFMPEG_INPUT_DEMUXERS` names the demuxer for the headerless formats that
  ffmpeg cannot probe (`s16le`, `adx`, `alp`, `fits`, `filmstrip`, ...);
  `input_format_args` adds `-f <demuxer>` before `-i` only when the extension
  is in that table. Formats with a probeable container (`ivf`, `obu`,
  `film_cpk`, ...) are left to ffmpeg's probe; `mpegtsraw` is also left to the
  probe because ffmpeg's raw demuxer rejects a normal TS with PAT/PMT.
- **Outputs** are one `OutputFormat::Ffmpeg(FfmpegFormat)` variant backed by a
  static `FFMPEG_FORMATS` table of 86 specs (`format`, `extension`,
  `extension_upper`, `label`, `kind`, `muxer`, `video_args`, `audio_args`,
  `subtitle_args`, `silent`, `strict`). `OutputFormat::ALL` lists all 86
  individually (196 targets total), so `--list-formats`, `supports_input`,
  icons and the GUI see them as ordinary formats without 86 hand-written enum
  variants and match arms. `FfmpegKind` is `Video`, `Audio`, `Image` or
  `Subtitle`.
- **Codec choice:** each spec uses ffmpeg's default muxer/codec for the format
  unless the muxer needs explicit arguments. `dts`, `mlp` and `truehd` pass
  `-strict -2` because ffmpeg marks those encoders experimental. `gsm` uses
  `libgsm`; `tco` uses `g723_1`; `alp`, `g726`, `g726le`, `gsm`, `tco` and
  `daud` pin `-ar`/`-ac` to the rates the format requires. `qta` uses the
  `mov` muxer audio-only. `fits` is an image target (`-map 0:v:0 -frames:v 1`)
  and accepts raster and video inputs. `psp` needs both a video and an audio
  stream, so an image-only source fails with ffmpeg's diagnostic. `rawvideo`
  is headerless and needs a pixel format and size; `codec2raw` needs `-mode`.
  `latm` and `spx` are output-only. `daud` can fail with "Packet size too large
  for s302m" from a short audio source; it works from a longer one.
- **Missing encoders:** stock ffmpeg 5.1.9 on the verification machine has no
  encoder for `ac4`, `aea`, `amr`, `apv`, `argo_cvg`, `bit`, `iamf`, `lbc`,
  `lc3`, `mcc`, `oma`, `pdv`, `rcwt`, `scc` or `vc1test`; those targets are
  registered and pass the expected muxer/codec arguments, but the real-ffmpeg
  test accepts either a successful encode or ffmpeg's own diagnostic for that
  list. CI's Ubuntu ffmpeg 8.0.1 may have more of them. The other 70 targets
  encode successfully in the real-ffmpeg test.
- **Icons:** the site's extension map is used first, then the MIME/category
  fallback extended with the new extensions. 76 new output extensions and 230
  new input extensions are not in the site's 1420-extension map and rely on
  that fallback; every output format resolves to a non-generic icon. `ts`
  (MPEG-TS) still draws the TypeScript icon because the site's extension map
  maps `ts` to TypeScript; `swf` draws the Flash icon, as the site does.
- **`--list-video`:** the route table now includes the 86 new video/subtitle
  targets for every source in `PARSED_VIDEO_CONTAINERS`,
  `ENCODED_VIDEO_CONTAINERS` and `RAW_AV1_INPUTS` (2194 lines). The 231 new
  input extensions are not added to `ENCODED_VIDEO_CONTAINERS`, so
  `--list-video` does not enumerate a route row for each of them; they are
  still accepted by `--list-formats` and the conversion path.

### Formats added

**Outputs (86):**

- Video (13): `a64`, `apv`, `avm2`, `film_cpk`, `filmstrip`, `ismv`, `ivf`,
  `obu`, `pdv`, `psp`, `rawvideo`, `smjpeg`, `vc1test`
- Audio (68): `ac4`, `adx`, `aea`, `alaw`, `alp`, `amr`, `apm`, `aptx`,
  `aptx_hd`, `argo_asf`, `argo_cvg`, `ast`, `bit`, `caf`, `codec2`,
  `codec2raw`, `daud`, `dfpwm`, `dts`, `eac3`, `f32be`, `f32le`, `f64be`,
  `f64le`, `g722`, `g726`, `g726le`, `gsm`, `iamf`, `ircam`, `kvag`, `latm`,
  `lbc`, `lc3`, `mlp`, `mmf`, `mp2`, `mulaw`, `oga`, `oma`, `qta`, `rso`,
  `s16be`, `s16le`, `s24be`, `s24le`, `s32be`, `s32le`, `s8`, `sbc`, `sox`,
  `spdif`, `spx`, `tco`, `truehd`, `tta`, `u16be`, `u16le`, `u24be`, `u24le`,
  `u32be`, `u32le`, `u8`, `vidc`, `voc`, `w64`, `wsaud`, `wv`
- Image (1): `fits`
- Subtitle/caption (4): `lrc`, `mcc`, `rcwt`, `scc`

**Inputs (231):**

- Audio-only (111): `aa`, `ace`, `acm`, `act`, `adp`, `adx`, `aea`, `afc`,
  `aix`, `alaw`, `alp`, `apm`, `aptx`, `aptx_hd`, `argo_asf`, `argo_cvg`,
  `ast`, `au`, `avr`, `bfstm`, `binka`, `bit`, `boa`, `bonk`, `brstm`, `c93`,
  `codec2`, `codec2raw`, `daud`, `dfpwm`, `dsf`, `dss`, `dtshd`, `epaf`,
  `f32be`, `f32le`, `f64be`, `f64le`, `fsb`, `fwse`, `g722`, `g726`, `g726le`,
  `g728`, `g729`, `gsm`, `hca`, `hcom`, `iamf`, `ircam`, `kvag`, `laf`, `lbc`,
  `lc3`, `loas`, `mca`, `mlp`, `mmf`, `mpc`, `mpc8`, `mulaw`, `nistsphere`,
  `nsp`, `oma`, `pp_bnk`, `pvf`, `qcp`, `qoa`, `qta`, `rka`, `rso`, `s16be`,
  `s16le`, `s24be`, `s24le`, `s32be`, `s32le`, `s337m`, `s8`, `sbc`, `sbg`,
  `sds`, `sdx`, `shn`, `sln`, `sox`, `spdif`, `svag`, `tak`, `tco`, `truehd`,
  `u16be`, `u16le`, `u24be`, `u24le`, `u32be`, `u32le`, `u8`, `vag`, `vidc`,
  `voc`, `vqf`, `w64`, `wady`, `wavarc`, `wsaud`, `wve`, `xa`, `xmd`, `xvag`,
  `xwma`
- Video-only (29): 7 caption (`dvbsub`, `dvbtxt`, `lrc`, `mcc`, `rcwt`, `scc`,
  `tedcaptions`) and 22 raw video/image (`alias_pix`, `apv`, `bitpacked`,
  `brender_pix`, `filmstrip`, `fits`, `idf`, `ingenient`, `ipu`,
  `jpegxl_anim`, `lmlm4`, `mjpeg_2000`, `msp`, `osq`, `pdv`, `rawvideo`,
  `ser`, `txd`, `v210`, `v210x`, `vc1test`, `xbin`)
- Containers read as both video and audio (91): `3dostr`, `4xm`, `adf`,
  `ads`, `anm`, `apac`, `apc`, `argo_brp`, `asf_o`, `avs`, `bethsoftvid`,
  `bfi`, `bmv`, `cdg`, `cdxl`, `cine`, `dcstr`, `derf`, `dfa`, `dhav`,
  `dsicin`, `dxa`, `ea`, `ea_cdata`, `film_cpk`, `flic`, `frm`, `gdv`, `genh`,
  `hnm`, `hxvs`, `idcin`, `iff`, `ifv`, `ipmovie`, `iss`, `iv8`, `ivr`, `jv`,
  `kux`, `live_flv`, `luodat`, `lvf`, `lxf`, `mgsts`, `mlv`, `mm`, `mods`,
  `moflex`, `msf`, `msnwctcp`, `mtaf`, `mtv`, `musx`, `mv`, `mxg`, `nc`,
  `nuv`, `paf`, `pmp`, `psxstr`, `pva`, `r3d`, `redspark`, `rl2`, `rsd`,
  `scd`, `sdns`, `sdr2`, `sga`, `siff`, `simbiosis_imx`, `smjpeg`, `smk`,
  `smush`, `sol`, `svs`, `thp`, `tiertexseq`, `tmv`, `ty`, `usm`, `vividas`,
  `vivo`, `vmd`, `vpk`, `wc3movie`, `wsd`, `wsvqa`, `xmv`, `yop`

### Count parity

`handoffs/CONV-43/count_parity_after.py` (fixed to replace the embedded
`set({...})` literals and to read the FFmpeg output table) reports:

- native input extensions: 647; native output extensions: 329
- site real input extensions: 610, covered 607, uncovered 3
- site real output extensions: 311, covered 309, uncovered 2
- FFmpeg handler: 302/303 real inputs covered (only `webp_anim` excluded),
  142/143 real outputs covered (only `hds` excluded)

On the FFmpeg-only branch before rebasing onto `629225e` (the data/text
formats), the same script reported 355/610 inputs and 183/311 outputs; the
rebase adds the data/text formats from master. The FFmpeg slice's own delta
over `9c1caca` is +231 inputs and +86 outputs.

## Tracker modules

The website's libopenmpt handler lists 67 tracker-module inputs (68 with the
`wav` output it also registers). There is no pure-Rust full module player in
the tree, and the `openmpt` crate would add a C++ library dependency and a
system `libopenmpt` build to CI. The native app instead uses the `libopenmpt`
demuxer built into ffmpeg, which is already the app's audio fallback for the
FFmpeg-only formats and video:

- **Inputs (66 added, 67 module extensions total):** `667`, `669`, `amf`, `ams`,
  `c67`, `cba`, `dbm`, `digi`, `dmf`, `dsm`, `dsym`, `dtm`, `etx`, `far`, `fc`,
  `fc13`, `fc14`, `fmt`, `fst`, `ftm`, `gdm`, `gmc`, `gt2`, `gtk`, `ice`, `imf`,
  `ims`, `it`, `j2b`, `m15`, `mdl`, `med`, `mmcmp`, `mms`, `mo3`, `mptm`, `mt2`,
  `mtm`, `mus`, `nst`, `okt`, `oxm`, `plm`, `psm`, `pt36`, `ptm`, `puma`, `rtm`,
  `s3m`, `sfx`, `sfx2`, `smod`, `st26`, `stk`, `stm`, `stp`, `stx`, `symmod`,
  `tcb`, `ult`, `umx`, `unic`, `wow`, `xm`, `xmf`, `xpk`. `mod` was already an
  ffmpeg audio/video input from the earlier FFmpeg slice, and `ppm` remains the
  PNM image input rather than the Disorder Tracker module (the extension
  collides).
- **Route:** `MODULE_INPUT_EXTENSIONS` feeds `is_audio_extension` and
  `is_ffmpeg_audio_extension`, so every module input reaches the existing audio
  targets (WAV, FLAC, AIFF, AU, Opus, Ogg, MP3, M4A, AAC, AC-3 and the FFmpeg
  audio targets). `input_format_args` passes `-f libopenmpt` before `-i` so the
  demuxer is chosen explicitly instead of relying on ffmpeg's probe. The GUI's
  streaming audio path (`convert_audio_file_to_writer_with_cancel`) delegates
  module extensions to the same ffmpeg path, and `audio_tracks` reports the
  single stereo 48 kHz track libopenmpt produces instead of a Symphonia probe
  error.
- **Dependency:** no new crate, binary or C++ toolchain. It requires an ffmpeg
  built with `--enable-libopenmpt` (Debian/Ubuntu apt ffmpeg and Gyan full
  Windows builds include it). An ffmpeg built without libopenmpt fails module
  inputs with ffmpeg's `Unknown input format: 'libopenmpt'`; the pure-Rust
  audio paths are unchanged when ffmpeg is missing. Only the default subsong is
  rendered, at libopenmpt's default 48 kHz stereo; `openmpt123` is not needed.
- **Fixture:** `testdata/sample.mod` (2,140-byte ProTracker module, ~1.38 s
  audible tone) exercises the real ffmpeg path; the real-ffmpeg test skips with
  an explicit message when ffmpeg was built without libopenmpt.

## Upstream sync (CONV-76)

Ported from p2r3/convert commits after `39e70d5` through `c401afd`:

- BRUH PNG↔BRUH image codec and GoldSrc PNG→BMP texture encoder.
- HTML→EXE through the webview stub, alongside the existing BAT→EXE.
- UTF-1, UTF-7, UTF-8-Mod and UTF-EBCDIC text targets with BOM detection.
- MIDI velocity scaling from the PNG piano-roll peak; TTF specimen demo lines
  drawn as outline paths; JXR all-zero-alpha fallback; CSV→SQLite column
  inference over every row; M4B audio input; leading-dot format search;
  LRC→TXT passthrough; XSPF→JSPF; OpenSSH Ed25519 key→PuTTY PPK v3.

Deliberately left out or left for a product decision:

- Go→JavaScript through GopherJS needs an external Go/GopherJS toolchain.
- The website's PBF handler became a waterfall step; the native PBF↔JSON/data
  path is kept until that change is confirmed as a product decision.
- MP3 chapter splitting (M4B/M4A chapters to one MP3 per chapter) is a new
  multi-file audio option and is not implemented; M4B input itself is.
- The twelve additional 3D input loaders (USDZ/USDA/USDC/USD, VRML, 3DS, AMF,
  KMZ, VOX, MD2, PCD, XYZ) are a separate 3D-loader slice; the existing
  model inputs stay as documented above.
- Web/Electron UI, deployment, documentation and CI-only commits have no
  native counterpart.

## Known blockers

- **Video:** remux and thumbnails require an external `ffmpeg`; none is
  bundled. The test suite exercises the subprocess path with a stub ffmpeg.
  The real-ffmpeg tests print an explicit skip message and return without
  failing when no binary is available. In the verification environment, Gyan
  FFmpeg 9.1 was installed with
  `winget install --id Gyan.FFmpeg --exact --silent --accept-package-agreements
  --accept-source-agreements --disable-interactivity`. MP4→WebM→MP4 remux and
  PNG/JPEG/WebP thumbnails were exercised through the library, the GUI worker
  and the CLI; outputs were checked with `ffprobe`/image decoding. A real
  thumbnail request past the end of the one-second clip (`-ss 10.000`, exact
  app argv) made ffmpeg 9.1 exit 0 with zero bytes on stdout and empty stderr;
  `ffprobe` rejects that zero-byte file as invalid data. The thumbnail guard
  checks `output.stdout.is_empty()` before decoding, so the library returned
  `FfmpegEmptyOutput`, the GUI worker surfaced `ffmpeg produced no output`,
  and the CLI exited non-zero with `convert2it: ffmpeg produced no output`.
  The stub tests still cover empty and invalid remux and encode files. A pair
  is stream-copied only when every stream's codec fits the target: MP4→WebM
  accepts VP8/VP9/AV1 video with Opus/Vorbis audio, WebM→MP4 accepts
  H.264/HEVC/VP9/AV1 video with AAC/Opus/MP3/AC-3/E-AC-3 audio, and MP4→MOV
  accepts H.264/HEVC video with AAC/MP3/AC-3/E-AC-3/Vorbis audio. Every other
  pair is re-encoded instead of rejected, which is what makes MP4→WebM,
  AVI→MP4, MP4→MOV with VP9/Opus sources and MP4→GIF work on an ordinary file.
  Without `ffmpeg` the conversion still fails with `FfmpegNotFound`: there is
  nothing to encode with. The M4A and raw AAC audio targets and the ffmpeg-only
  audio inputs (AMR, AAX, CAF, APE, WV, TTA, DTS, MP2, MKA, AC-4, FLV, MPEG-TS,
  3GP and GIF) also encode through ffmpeg, so they need it on PATH as well.
  Tracker module inputs additionally need an ffmpeg built with
  `--enable-libopenmpt`; see [Tracker modules](#tracker-modules). A build without libx264 encodes MP4 with the built-in MPEG-4 Part 2
  encoder instead, at a quality cost. GIF→MP4 is an H.264 encode of frames
  that were already reduced to a 256-colour palette, so it is lossy in the
  same way the web app's own GIF→MP4 is; the source size and the per-frame
  delays are kept. A single-frame GIF becomes a one-frame MP4 about 0.1 s
  long, which is what its frames are, not a slideshow padded to a length
  nobody asked for. MP4→MOV copies H.264/HEVC + AAC/MP3/AC-3/E-AC-3/Vorbis
  streams bit for bit and re-encodes anything else to H.264/AAC; MP4→MKV copies
  H.264/HEVC/VP8/VP9/AV1 + AAC/MP3/Opus/Vorbis/FLAC/AC-3/E-AC-3 and encodes
  anything else to H.264/AAC; MP4→AVI always encodes to MPEG-4 Part 2 video and
  MP3 audio, matching the website's FFmpeg handler. The audio-container setting is inert for MOV and AVI because
  neither accepts an audio-only source. MP3→OGG writes Ogg Opus in-process
  (pure Rust, no ffmpeg), matching the website's mediabunny handler; MP3 is not
  legal in Ogg, so the pair always re-encodes. MP3→MP4 follows the audio-container setting (`--audio-container`
  on the CLI, "Source audio" in the settings panel): **Auto**, the default,
  encodes the MP3 stream to AAC at 192 kbps because not every MP4 player takes
  MP3; **Copy** keeps the stream bit for bit, which is legal and lossless but
  plays less widely; **AAC** always encodes. An M4A already carries AAC, so it
  is copied under every value and the setting is not offered for it:
  re-encoding audio the container plays everywhere would only lose quality. See `native/VIDEO_PLAN.md` for the
  settled decisions and `cargo run --bin convert2it -- --list-video` for the
  route table.
- - **HEIC/HEIF input:** blocked on a licensing decision rather than on missing
  code. Pure-Rust, permissively licensed HEIC decoders now exist
  (`heifer` MIT/Apache-2.0, `zune-heic` MIT/Apache-2.0/Zlib, plus `gamut-heic`
  MIT/Apache-2.0 for the container), so the old LGPL `libde265` blocker no
  longer applies — but HEVC decoding carries patent licensing that a static
  binary redistributing a decoder walks into, so adding one is the project
  owner's call and not something to slip in. A HEIC file is therefore still
  reported as an unsupported conversion.
- **WOFF2 encoding:** output keeps the null `glyf`/`loca` transform, so it is
  valid and decodes everywhere, but it does not get the format's glyph
  pre-compression: the 35,220-byte Abel TTF becomes a 13,824-byte WOFF2 and a
  15,836-byte WOFF. Adding the encoder side of the glyph transform is the
  obvious next slice; nothing else depends on it.
- **Font flavour conversion:** `TTF` and `OTF` output relabel the container and
  keep the source outline format — no `glyf`↔`CFF ` conversion. A TTF converted
  to `.otf` still carries TrueType outlines, and an OTF converted to `.ttf`
  still carries CFF outlines. Both files are valid OpenType and render
  identically; the extension names the container, not the outline flavour. This
  is intended, and the web handler's OTF output differs here: it re-serialises
  through `opentype.js`, which rewrites the outlines. Copying the `glyf`/`CFF `
  table instead preserves every outline exactly, where converting loses
  quadratic-curve fidelity in the cubic-to-quadratic direction and TrueType
  hinting in both. Implementing the real conversion is a curve-fitting job
  (quad-to-cubic is exact, cubic-to-quadratic is not) plus CFF charstring
  emission, not a container change.
- **Office documents:** DOCX, PPTX, XLSX, ODT and ODP render to PDF, but the
  renderer is deliberately a flow/slide layout, not a full office engine:
  charts, SmartArt, shape fills and borders, DOCX headers/footers/footnotes/
  comments and text boxes, and XLSX cell formatting are not drawn. ODS and
  legacy XLS have no PDF path. Legacy binary `.doc` and `.ppt`, and the
  OpenDocument graphics format (`.odg`), are not inputs at all: the same reader
  for each is a document writer's worth of work, and none of them is in the top
  office pairs.
- **HTML and Markdown to PDF:** the layout engine is not a browser. Inline
  styles and `<style>` blocks are honoured, but `@font-face`, CSS
  `background-image: url()` and `@page` are not read, and inline SVG/MathML are
  not drawn. Remote and relative images and external stylesheets are never
  fetched, because conversion is bytes-only and offline; only data-URL images
  are embedded. Form controls are not interactive (task-list checkboxes become
  `[ ]`/`[x]` text), and the site's own HTML → PDF path is narrower still
  (inline styles only). Full browser CSS fidelity would need a browser engine.
- **PDF and EPUB layout:** `pdf → epub` preserves the structure tree of a tagged
  PDF (headings, paragraphs, tables, lists, figures and links), but untagged
  PDFs are reflowed from text positions and do not reconstruct columns, tables,
  vector art or fonts; artifacts such as vector art are not carried into EPUB
  even when tagged. `epub → pdf` uses the shared flow layout engine and a small
  CSS subset, so complex EPUB CSS, inline SVG and fixed-layout books are not
  reproduced.
- **Packaging/auto-update:** the release workflow builds binaries, but installer
  signing and an updater are infrastructure work that needs certificates and a
  release channel.
- **3D models:** mesh-to-mesh only. 3D → PNG/JPEG/WebP needs a renderer (the
  website uses three.js and WebGL) and is not implemented. glTF files with
  external `.bin` buffers, Draco-compressed meshes and lines are not read; 3MF
  production-extension external model parts are not followed; FBX animation,
  skinning, materials and textures are ignored, and the FBX transform path
  covers `Lcl Translation`/`Lcl Rotation`/`Lcl Scaling`/`PreRotation` rather
  than the full pivot/rotation-offset formula. STL vertex colours and OBJ/MTL
  materials are not carried into the output.

// SPDX-License-Identifier: GPL-2.0-or-later

//! MOBI 6 and KF8 (AZW3) e-book writing.
//!
//! A MOBI 6 book is a Palm database holding one PalmDOC-compressed HTML
//! stream, with image resources after the text records and metadata in an EXTH
//! block. This module writes that container directly: it reads the EPUB the
//! normal ebook pipeline produced, turns each spine document into an XHTML
//! body fragment, rewrites images to MOBI `recindex` references, compresses
//! each 4096-byte text record with PalmDOC and writes the PalmDOC, MOBI and
//! EXTH headers.
//!
//! AZW3 is Kindle Format 8, which stores the same HTML as skeleton and
//! fragment records indexed by SKEL/FRAG INDX tables. That container is
//! written by the pure-Rust `epub3-kindle` crate from the same EPUB input.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;
use base64::Engine as _;
use rbook::epub::Epub;
use std::cell::RefCell;
use std::collections::HashMap;

/// The largest uncompressed HTML stream a MOBI 6 file can hold: 65,535 text
/// records of 4,096 bytes, the u16 record count in the PalmDOC header.
const MAX_TEXT_BYTES: usize = 65_535 * TEXT_RECORD_SIZE;

/// The uncompressed size of one PalmDOC text record.
const TEXT_RECORD_SIZE: usize = 4096;

/// The MOBI 6 header is 232 bytes: identifier through the INDX record pointer.
const MOBI_HEADER_LEN: usize = 232;

/// Fixed Palm epoch timestamp (2000-01-01T00:00:00Z) so the same input always
/// produces the same bytes.
const PALM_EPOCH_2000: u32 = 3_029_529_600;

/// The trailer appended to every text record when the extra-data flags are
/// `0x0003`: a zero-length multibyte overlap marker and an empty TBS entry.
const TEXT_RECORD_TRAILER: [u8; 2] = [0x00, 0x81];

/// Converts an EPUB to a classic MOBI 6 file.
pub(crate) fn write_mobi(input_name: &str, epub_bytes: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let epub = crate::ebook::open_epub(epub_bytes)?;
    let chapters = crate::ebook::read_chapters(&epub)?;
    if chapters.is_empty() {
        return Err(ConvertError::EbookEmpty);
    }

    let title = crate::ebook::epub_title(&epub)
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| crate::ebook::title_from_name(input_name));
    let language = crate::ebook::epub_language(&epub);
    let authors: Vec<String> = epub
        .metadata()
        .creators()
        .map(|creator| creator.value().trim().to_owned())
        .filter(|creator| !creator.is_empty())
        .collect();

    let store = RefCell::new(ImageStore::default());
    let mut chapter_bodies = Vec::new();
    for chapter in &chapters {
        let dom = crate::ebook::parse_html(&chapter.xhtml);
        let nodes = crate::ebook::body_nodes(&dom);
        let directory = chapter
            .href
            .rsplit_once('/')
            .map(|(directory, _)| directory)
            .unwrap_or("");
        let resolver = |src: &str| {
            let marker = resolve_image(&epub, &store, directory, src);
            Some(crate::ebook::ResolvedImage {
                src: format!("convert2it-mobi-img:{marker}"),
                width: None,
                height: None,
            })
        };
        let fragment = crate::ebook::xhtml_fragment(&nodes, Some(&resolver));
        let fragment = rewrite_image_tags(&fragment);
        if fragment.trim().is_empty() && !fragment.contains("recindex=") {
            continue;
        }
        chapter_bodies.push(fragment);
    }
    if let Some(error) = store.borrow_mut().error.take() {
        return Err(error);
    }
    if chapter_bodies.is_empty() {
        return Err(ConvertError::EbookEmpty);
    }

    let cover_index = if let Some(entry) = epub.manifest().cover_image() {
        let href = entry
            .href()
            .as_ref()
            .trim_start_matches('/')
            .split('#')
            .next()
            .unwrap_or("")
            .to_owned();
        if let Some(&index) = store.borrow().by_key.get(&href) {
            Some(index)
        } else if let Ok(bytes) = entry.read_bytes() {
            let extension = image_extension(&href, entry.media_type());
            store.borrow_mut().add(href, &bytes, &extension)
        } else {
            None
        }
    } else {
        None
    };
    if let Some(error) = store.borrow_mut().error.take() {
        return Err(error);
    }
    let images = store.into_inner().images;

    let escaped_title = crate::ebook::escape_xml(&title);
    let mut html = format!("<html><head><title>{escaped_title}</title></head><body>");
    for (index, body) in chapter_bodies.iter().enumerate() {
        if index > 0 {
            html.push_str("<mbp:pagebreak/>");
        }
        html.push_str(body);
    }
    html.push_str("</body></html>");
    if html.len() > MAX_TEXT_BYTES {
        return Err(ConvertError::EbookTooLarge {
            max: MAX_TEXT_BYTES as u64,
        });
    }

    let start_reading = html.find("<body").unwrap_or(0) as u32;
    let text_records = split_text_records(html.as_bytes());
    if text_records.is_empty() || text_records.len() > u16::MAX as usize {
        return Err(ConvertError::EbookTooLarge {
            max: MAX_TEXT_BYTES as u64,
        });
    }
    let text_record_count = text_records.len();
    let compressed: Vec<Vec<u8>> = text_records
        .iter()
        .map(|record| {
            let mut encoded = compress_palmdoc(record);
            encoded.extend_from_slice(&TEXT_RECORD_TRAILER);
            encoded
        })
        .collect();

    let first_non_text = (1 + text_record_count) as u32;
    let first_image = if images.is_empty() {
        0xFFFF_FFFF
    } else {
        (1 + text_record_count) as u32
    };
    let flis_record = (1 + text_record_count + images.len()) as u32;
    let fcis_record = flis_record + 1;
    let last_content = if images.is_empty() {
        text_record_count as u16
    } else {
        (text_record_count + images.len()) as u16
    };
    let last_image = if images.is_empty() {
        0xFFFF
    } else {
        (text_record_count + images.len()) as u16
    };
    let identifier = crate::ebook::identifier_for(epub_bytes);
    let uid = fnv1a32(identifier.as_bytes());
    let locale = mobi_locale(&language);
    let record0 = build_record0(Record0Fields {
        title: &title,
        authors: &authors,
        language: &language,
        uid,
        locale,
        text_length: html.len() as u32,
        text_record_count: text_record_count as u16,
        first_non_text,
        first_image,
        last_content,
        last_image,
        flis_record,
        fcis_record,
        cover_index,
        start_reading,
    });

    let total_records = 1 + text_record_count + images.len() + 3;
    if total_records > u16::MAX as usize {
        return Err(ConvertError::EbookTooLarge {
            max: MAX_TEXT_BYTES as u64,
        });
    }
    let mut records = Vec::with_capacity(total_records);
    records.push(record0);
    records.extend(compressed);
    records.extend(images);
    records.push(encode_flis());
    records.push(encode_fcis(html.len() as u32));
    records.push(b"\xe9\x8e\r\n".to_vec());

    Ok(build_pdb(&title, &records))
}

/// Converts an EPUB to a KF8 (AZW3) file through `epub3-kindle`.
pub(crate) fn write_azw3(epub_bytes: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let options = epub3_kindle::common::ConvertOptions {
        format: epub3_kindle::common::OutputFormat::Azw3,
        compression: epub3_kindle::common::Compression::PalmDoc,
    };
    epub3_kindle::memory::convert(epub_bytes, &options)
        .map_err(|error| ConvertError::EbookWrite(error.to_string()))
}

/// Routes a conversion whose target is MOBI or AZW3 through EPUB.
///
/// Every document input the app turns into an EPUB can therefore become a
/// Kindle book, and an EPUB input goes straight to the writer after the normal
/// container and DRM checks.
pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
    video: &crate::video::VideoToolConfig,
    control: Option<&mut crate::video::VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let epub_bytes =
        if crate::shared::is_epub_extension(extension) || crate::ebook::is_epub_container(input) {
            crate::ebook::open_epub(input)?;
            input.to_vec()
        } else {
            crate::convert::convert_bytes_with_video_control(
                input_name,
                input,
                OutputFormat::Epub,
                options,
                video,
                control,
            )?[0]
                .bytes
                .clone()
        };
    let bytes = match target {
        OutputFormat::Mobi => write_mobi(input_name, &epub_bytes)?,
        OutputFormat::Azw3 => write_azw3(&epub_bytes)?,
        _ => unreachable!("only MOBI and AZW3 targets reach the writer"),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

#[derive(Default)]
struct ImageStore {
    images: Vec<Vec<u8>>,
    by_key: HashMap<String, usize>,
    error: Option<ConvertError>,
}

impl ImageStore {
    fn add(&mut self, key: String, bytes: &[u8], extension: &str) -> Option<usize> {
        if let Some(&index) = self.by_key.get(&key) {
            return Some(index);
        }
        match mobi_image_bytes(bytes, extension) {
            Ok(converted) => {
                let index = self.images.len();
                self.images.push(converted);
                self.by_key.insert(key, index);
                Some(index)
            }
            Err(error) => {
                if self.error.is_none() {
                    self.error = Some(error);
                }
                None
            }
        }
    }
}

fn resolve_image(epub: &Epub, store: &RefCell<ImageStore>, directory: &str, src: &str) -> usize {
    let src = src.trim();
    if src.is_empty() || src.starts_with("http://") || src.starts_with("https://") {
        return 0;
    }
    if let Some(rest) = src.strip_prefix("data:") {
        let Some((meta, payload)) = rest.split_once(',') else {
            return 0;
        };
        if !meta.contains(";base64") {
            return 0;
        }
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(payload.trim()) else {
            return 0;
        };
        let media_type = meta.split(';').next().unwrap_or("");
        let extension = media_extension(media_type);
        let key = format!("data:{}", fnv1a32(&bytes));
        return store
            .borrow_mut()
            .add(key, &bytes, extension)
            .map(|index| index + 1)
            .unwrap_or(0);
    }
    let resolved = crate::ebook::resolve_href(directory, src);
    let Some(entry) = epub.manifest().by_href(&format!("/{resolved}")) else {
        return 0;
    };
    let Ok(bytes) = entry.read_bytes() else {
        return 0;
    };
    let extension = image_extension(&resolved, entry.media_type());
    store
        .borrow_mut()
        .add(resolved, &bytes, &extension)
        .map(|index| index + 1)
        .unwrap_or(0)
}

fn image_extension(path: &str, media_type: &str) -> String {
    if let Some((_, extension)) = path.rsplit_once('.') {
        let extension = extension.trim().to_ascii_lowercase();
        if !extension.is_empty() && extension.len() <= 5 {
            return extension;
        }
    }
    media_extension(media_type).to_owned()
}

fn media_extension(media_type: &str) -> &'static str {
    match media_type.trim().to_ascii_lowercase().as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "image/tiff" => "tiff",
        "image/avif" => "avif",
        "image/heic" | "image/heif" => "heic",
        _ => "bin",
    }
}

/// Whether MOBI image records can hold these bytes as they are. JPEG, PNG, GIF
/// and BMP are the image formats Kindle readers display directly; anything
/// else is re-encoded as PNG.
fn is_mobi_image(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"BM")
}

fn mobi_image_bytes(bytes: &[u8], extension: &str) -> Result<Vec<u8>, ConvertError> {
    if is_mobi_image(bytes) {
        return Ok(bytes.to_vec());
    }
    let name = format!("image.{extension}");
    let converted = crate::convert::convert_bytes(&name, bytes, OutputFormat::Png)?;
    Ok(converted[0].bytes.clone())
}

/// Rewrites the resolver's markers into MOBI `recindex` attributes and drops
/// image tags whose resource could not be embedded.
fn rewrite_image_tags(html: &str) -> String {
    const MARKER: &str = "src=\"convert2it-mobi-img:";
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while let Some(relative) = html[cursor..].find("<img") {
        let start = cursor + relative;
        let after = html.as_bytes().get(start + 4).copied();
        if !matches!(after, Some(b' ' | b'\t' | b'\n' | b'\r' | b'/' | b'>')) {
            out.push_str(&html[cursor..start + 4]);
            cursor = start + 4;
            continue;
        }
        let Some(end_relative) = html[start..].find("/>") else {
            out.push_str(&html[cursor..]);
            cursor = html.len();
            break;
        };
        let end = start + end_relative + 2;
        out.push_str(&html[cursor..start]);
        let tag = &html[start..end];
        if let Some(marker_start) = tag.find(MARKER) {
            let digits_start = marker_start + MARKER.len();
            let digits_end = tag[digits_start..]
                .find('"')
                .map(|offset| digits_start + offset)
                .unwrap_or(digits_start);
            if let Ok(index) = tag[digits_start..digits_end].parse::<usize>() {
                if index > 0 {
                    let recindex = format!("recindex=\"{index:05}\"");
                    let rewritten = tag.replace(&format!("{MARKER}{index}\""), &recindex);
                    out.push_str(&rewritten);
                }
            }
        }
        cursor = end;
    }
    out.push_str(&html[cursor..]);
    out
}

/// Splits the HTML stream at 4096-byte boundaries without cutting a UTF-8
/// code point in half, so no multibyte overlap trailing entry is needed.
fn split_text_records(text: &[u8]) -> Vec<Vec<u8>> {
    let mut records = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        let mut end = (start + TEXT_RECORD_SIZE).min(text.len());
        while end < text.len() && end > start && (text[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        if end == start {
            end = (start + TEXT_RECORD_SIZE).min(text.len());
        }
        records.push(text[start..end].to_vec());
        start = end;
    }
    records
}

fn hash3(bytes: &[u8], position: usize) -> usize {
    let mut hash = 2_166_136_261u32;
    for &byte in &bytes[position..position + 3] {
        hash = (hash ^ u32::from(byte)).wrapping_mul(16_777_619);
    }
    (hash as usize) & 0xFFFF
}

fn insert_position(input: &[u8], position: usize, head: &mut [i32; 65536], previous: &mut [i32]) {
    if position + 3 > input.len() {
        return;
    }
    let bucket = hash3(input, position);
    previous[position] = head[bucket];
    head[bucket] = position as i32;
}

/// PalmDOC compression: a 2047-byte sliding window with 3..10-byte matches,
/// literal runs for bytes outside printable ASCII, and the space+printable
/// two-byte pair encoded as one `0x80 | byte` byte.
fn compress_palmdoc(input: &[u8]) -> Vec<u8> {
    const MAX_DISTANCE: usize = 2047;
    const MAX_MATCH: usize = 10;
    let mut out = Vec::with_capacity(input.len());
    let mut head = [-1i32; 65536];
    let mut previous = vec![-1i32; input.len()];
    let mut cursor = 0usize;
    while cursor < input.len() {
        let mut best_length = 0usize;
        let mut best_distance = 0usize;
        if cursor + 3 <= input.len() {
            let bucket = hash3(input, cursor);
            let mut candidate = head[bucket];
            let mut steps = 0usize;
            while candidate >= 0 && steps < 256 {
                let position = candidate as usize;
                let distance = cursor - position;
                if distance > MAX_DISTANCE {
                    break;
                }
                let limit = MAX_MATCH.min(input.len() - cursor);
                let mut length = 0usize;
                while length < limit && input[position + length] == input[cursor + length] {
                    length += 1;
                }
                if length > best_length {
                    best_length = length;
                    best_distance = distance;
                    if length == limit {
                        break;
                    }
                }
                candidate = previous[position];
                steps += 1;
            }
        }
        if best_length >= 3 {
            let code =
                0x8000u16 | (((best_distance as u16) << 3) & 0x3FF8) | (best_length as u16 - 3);
            out.extend_from_slice(&code.to_be_bytes());
            for offset in 0..best_length {
                insert_position(input, cursor + offset, &mut head, &mut previous);
            }
            cursor += best_length;
            continue;
        }

        let byte = input[cursor];
        if byte == b' ' && cursor + 1 < input.len() && (0x40..=0x7F).contains(&input[cursor + 1]) {
            out.push(input[cursor + 1] ^ 0x80);
            insert_position(input, cursor, &mut head, &mut previous);
            insert_position(input, cursor + 1, &mut head, &mut previous);
            cursor += 2;
            continue;
        }
        if byte == 0 || (byte > 8 && byte < 0x80) {
            out.push(byte);
            insert_position(input, cursor, &mut head, &mut previous);
            cursor += 1;
            continue;
        }

        let mut literal = [0u8; 8];
        let mut length = 1usize;
        literal[0] = byte;
        cursor += 1;
        while cursor < input.len() && length < literal.len() {
            let next = input[cursor];
            if next == 0 || (next > 8 && next < 0x80) {
                break;
            }
            literal[length] = next;
            length += 1;
            cursor += 1;
        }
        out.push(length as u8);
        out.extend_from_slice(&literal[..length]);
        for offset in 0..length {
            insert_position(input, cursor - length + offset, &mut head, &mut previous);
        }
    }
    out
}

struct Record0Fields<'a> {
    title: &'a str,
    authors: &'a [String],
    language: &'a str,
    uid: u32,
    locale: u32,
    text_length: u32,
    text_record_count: u16,
    first_non_text: u32,
    first_image: u32,
    last_content: u16,
    last_image: u16,
    flis_record: u32,
    fcis_record: u32,
    cover_index: Option<usize>,
    start_reading: u32,
}

fn build_record0(fields: Record0Fields<'_>) -> Vec<u8> {
    let mut exth_records: Vec<(u32, Vec<u8>)> = Vec::new();
    for author in fields.authors {
        exth_records.push((100, author.as_bytes().to_vec()));
    }
    exth_records.push((116, fields.start_reading.to_be_bytes().to_vec()));
    if let Some(cover) = fields.cover_index {
        let offset = (cover as u32).to_be_bytes().to_vec();
        exth_records.push((201, offset.clone()));
        exth_records.push((202, offset));
    }
    exth_records.push((501, b"EBOK".to_vec()));
    exth_records.push((503, fields.title.as_bytes().to_vec()));
    exth_records.push((524, fields.language.as_bytes().to_vec()));

    let exth_length: usize = 12
        + exth_records
            .iter()
            .map(|(_, data)| 8 + data.len())
            .sum::<usize>();
    let mut exth = Vec::with_capacity(exth_length);
    exth.extend_from_slice(b"EXTH");
    exth.extend_from_slice(&(exth_length as u32).to_be_bytes());
    exth.extend_from_slice(&(exth_records.len() as u32).to_be_bytes());
    for (kind, data) in &exth_records {
        exth.extend_from_slice(&kind.to_be_bytes());
        exth.extend_from_slice(&((8 + data.len()) as u32).to_be_bytes());
        exth.extend_from_slice(data);
    }
    let exth_padded = (exth.len() + 3) & !3;
    let title_offset = 16 + MOBI_HEADER_LEN + exth_padded;
    let title_bytes = fields.title.as_bytes();

    let mut palm_doc = vec![0u8; 16];
    palm_doc[0..2].copy_from_slice(&2u16.to_be_bytes());
    palm_doc[4..8].copy_from_slice(&fields.text_length.to_be_bytes());
    palm_doc[8..10].copy_from_slice(&fields.text_record_count.to_be_bytes());
    palm_doc[10..12].copy_from_slice(&(TEXT_RECORD_SIZE as u16).to_be_bytes());

    let mut mobi = vec![0u8; MOBI_HEADER_LEN];
    mobi[0..4].copy_from_slice(b"MOBI");
    put_u32(&mut mobi, 0x04, MOBI_HEADER_LEN as u32);
    put_u32(&mut mobi, 0x08, 2);
    put_u32(&mut mobi, 0x0C, 65001);
    put_u32(&mut mobi, 0x10, fields.uid);
    put_u32(&mut mobi, 0x14, 6);
    for offset in [0x18, 0x1C, 0x20, 0x24, 0x28, 0x2C, 0x30, 0x34, 0x38, 0x3C] {
        put_u32(&mut mobi, offset, 0xFFFF_FFFF);
    }
    put_u32(&mut mobi, 0x40, fields.first_non_text);
    put_u32(&mut mobi, 0x44, title_offset as u32);
    put_u32(&mut mobi, 0x48, title_bytes.len() as u32);
    put_u32(&mut mobi, 0x4C, fields.locale);
    put_u32(&mut mobi, 0x58, 6);
    put_u32(&mut mobi, 0x5C, fields.first_image);
    put_u32(&mut mobi, 0x60, 0xFFFF_FFFF);
    put_u32(&mut mobi, 0x70, 0x50);
    put_u32(&mut mobi, 0x98, 0xFFFF_FFFF);
    put_u16(&mut mobi, 0xAA, fields.last_image);
    put_u16(&mut mobi, 0xB0, 1);
    put_u16(&mut mobi, 0xB2, fields.last_content);
    put_u32(&mut mobi, 0xB4, 1);
    put_u32(&mut mobi, 0xB8, fields.fcis_record);
    put_u32(&mut mobi, 0xBC, 1);
    put_u32(&mut mobi, 0xC0, fields.flis_record);
    put_u32(&mut mobi, 0xC4, 1);
    put_u32(&mut mobi, 0xD0, 0xFFFF_FFFF);
    put_u32(&mut mobi, 0xD4, 0);
    put_u32(&mut mobi, 0xD8, 0xFFFF_FFFF);
    put_u32(&mut mobi, 0xDC, 0xFFFF_FFFF);
    put_u32(&mut mobi, 0xE0, 3);
    put_u32(&mut mobi, 0xE4, 0xFFFF_FFFF);

    let mut record = Vec::with_capacity(title_offset + title_bytes.len() + 4);
    record.extend_from_slice(&palm_doc);
    record.extend_from_slice(&mobi);
    record.extend_from_slice(&exth);
    record.resize(title_offset, 0);
    record.extend_from_slice(title_bytes);
    record.extend_from_slice(&[0, 0]);
    while record.len() % 4 != 0 {
        record.push(0);
    }
    record
}

fn encode_flis() -> Vec<u8> {
    b"FLIS\x00\x00\x00\x08\x00\x41\x00\x00\x00\x00\x00\x00\xff\xff\xff\xff\x00\x01\x00\x03\x00\x00\x00\x03\x00\x00\x00\x01\xff\xff\xff\xff".to_vec()
}

fn encode_fcis(text_length: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(44);
    bytes.extend_from_slice(b"FCIS");
    bytes.extend_from_slice(&20u32.to_be_bytes());
    bytes.extend_from_slice(&16u32.to_be_bytes());
    bytes.extend_from_slice(&1u32.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&text_length.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes.extend_from_slice(&32u32.to_be_bytes());
    bytes.extend_from_slice(&8u32.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&1u16.to_be_bytes());
    bytes.extend_from_slice(&0u32.to_be_bytes());
    bytes
}

fn build_pdb(title: &str, records: &[Vec<u8>]) -> Vec<u8> {
    let count = records.len();
    let table_end = 78 + count * 8;
    let first_record_offset = table_end + 2;
    let total: usize = records.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(first_record_offset + total);
    let mut header = vec![0u8; first_record_offset];
    let name_bytes = title.as_bytes();
    let mut name_len = name_bytes.len().min(31);
    while name_len > 0 && !title.is_char_boundary(name_len) {
        name_len -= 1;
    }
    let name = if name_len > 0 {
        &name_bytes[..name_len]
    } else {
        b"Convert2it"
    };
    header[..name.len()].copy_from_slice(name);
    put_u32(&mut header, 36, PALM_EPOCH_2000);
    put_u32(&mut header, 40, PALM_EPOCH_2000);
    header[60..64].copy_from_slice(b"BOOK");
    header[64..68].copy_from_slice(b"MOBI");
    put_u32(&mut header, 68, (count as u32) * 2 - 1);
    put_u16(&mut header, 76, count as u16);
    let mut offset = first_record_offset;
    for (index, record) in records.iter().enumerate() {
        let base = 78 + index * 8;
        put_u32(&mut header, base, offset as u32);
        header[base + 4] = 0;
        let unique = ((index as u32) * 2).to_be_bytes();
        header[base + 5..base + 8].copy_from_slice(&unique[1..]);
        offset += record.len();
    }
    out.extend_from_slice(&header);
    for record in records {
        out.extend_from_slice(record);
    }
    out
}

fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_be_bytes());
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for &byte in bytes {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    if hash == 0 {
        1
    } else {
        hash
    }
}

fn mobi_locale(language: &str) -> u32 {
    let language = language.trim().to_ascii_lowercase();
    let mut parts = language.split(['-', '_']);
    let primary = parts.next().unwrap_or("");
    let region = parts.next().unwrap_or("");
    let id: u32 = match primary {
        "ar" => 1,
        "bg" => 2,
        "ca" => 3,
        "zh" => 4,
        "cs" => 5,
        "da" => 6,
        "de" => 7,
        "el" => 8,
        "en" => 9,
        "es" => 10,
        "fi" => 11,
        "fr" => 12,
        "he" => 13,
        "hu" => 14,
        "is" => 15,
        "it" => 16,
        "ja" => 17,
        "ko" => 18,
        "nl" => 19,
        "no" => 20,
        "pl" => 21,
        "pt" => 22,
        "rm" => 23,
        "ro" => 24,
        "ru" => 25,
        "hr" => 26,
        "sk" => 27,
        "sq" => 28,
        "sv" => 29,
        "th" => 30,
        "tr" => 31,
        "ur" => 32,
        "id" => 33,
        "uk" => 34,
        "be" => 35,
        "sl" => 36,
        "et" => 37,
        "lv" => 38,
        "lt" => 39,
        "fa" => 41,
        "vi" => 42,
        "hy" => 43,
        "az" => 44,
        "eu" => 45,
        "mk" => 47,
        "af" => 54,
        "ka" => 55,
        "hi" => 57,
        "ms" => 62,
        "kk" => 63,
        "sw" => 65,
        "uz" => 67,
        "tt" => 68,
        "bn" => 69,
        "pa" => 70,
        "gu" => 71,
        "ta" => 73,
        "te" => 74,
        "kn" => 75,
        "ml" => 76,
        "mr" => 78,
        "cy" => 82,
        "gl" => 83,
        "ne" => 97,
        "fy" => 98,
        _ => 0,
    };
    let region_code: u32 = match region {
        "us" => 4,
        "gb" | "uk" => 8,
        "ca" => 5,
        "au" => 6,
        "nz" => 7,
        "ie" => 9,
        "za" => 10,
        "in" => 11,
        "fr" => 3,
        "de" => 2,
        "es" => 1,
        "it" => 1,
        "jp" => 1,
        "cn" => 1,
        "tw" => 2,
        "hk" => 3,
        _ => 0,
    };
    (region_code << 8) | id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use crate::input_format::InputFormat;
    use crate::test_support::{epub3_fixture, epub_with_image, png_fixture};
    use std::path::PathBuf;

    fn record0(bytes: &[u8]) -> &[u8] {
        let count = u16::from_be_bytes([bytes[76], bytes[77]]) as usize;
        let offset = u32::from_be_bytes([bytes[78], bytes[79], bytes[80], bytes[81]]) as usize;
        let next = if count > 1 {
            u32::from_be_bytes([bytes[86], bytes[87], bytes[88], bytes[89]]) as usize
        } else {
            bytes.len()
        };
        &bytes[offset..next]
    }

    #[test]
    fn palmdoc_round_trips_text_and_binary() {
        let samples: Vec<Vec<u8>> = vec![
            b"hello hello hello hello".to_vec(),
            b"abcabcabcabcabc".to_vec(),
            b" a b c d e f".to_vec(),
            (0u8..=255).collect(),
            vec![0u8; 300],
            b"The quick brown fox jumps over the lazy dog. ".repeat(40),
        ];
        for sample in samples {
            let compressed = compress_palmdoc(&sample);
            let decoded = crate::mobi::decompress_palmdoc(&compressed).unwrap();
            assert_eq!(decoded, sample);
        }
    }

    #[test]
    fn writes_a_mobi6_book_with_palmdoc_and_metadata() {
        let epub = epub3_fixture();
        let converted = convert_bytes("book.epub", &epub, OutputFormat::Mobi).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("book.mobi"));
        let bytes = &converted[0].bytes;
        assert!(crate::mobi::is_mobi_container(bytes));
        assert_eq!(crate::mobi::kind(bytes), Some(InputFormat::Mobi));
        let r0 = record0(bytes);
        assert_eq!(u16::from_be_bytes([r0[0], r0[1]]), 2);
        assert_eq!(&r0[16..20], b"MOBI");
        assert_eq!(u32::from_be_bytes([r0[20], r0[21], r0[22], r0[23]]), 232);
        assert_eq!(u32::from_be_bytes([r0[36], r0[37], r0[38], r0[39]]), 6);
        assert_eq!(
            u32::from_be_bytes([r0[128], r0[129], r0[130], r0[131]]),
            0x50
        );
        assert_eq!(r0[95], 9);
        assert_eq!(&r0[248..252], b"EXTH");

        let text = convert_bytes("book.mobi", bytes, OutputFormat::Text).unwrap();
        let text = String::from_utf8(text[0].bytes.clone()).unwrap();
        assert!(text.contains("A quiet beginning."), "{text}");
        assert!(text.contains("The second chapter"), "{text}");

        let back = convert_bytes("book.mobi", bytes, OutputFormat::Epub).unwrap();
        assert!(crate::ebook::is_epub_container(&back[0].bytes));
        let back_epub = crate::ebook::open_epub(&back[0].bytes).unwrap();
        assert_eq!(
            crate::ebook::epub_title(&back_epub).as_deref(),
            Some("Fixture Book")
        );
        assert_eq!(crate::ebook::epub_language(&back_epub), "en");
        let back_text = convert_bytes("book.epub", &back[0].bytes, OutputFormat::Text).unwrap();
        let back_text = String::from_utf8(back_text[0].bytes.clone()).unwrap();
        assert!(back_text.contains("A quiet beginning."), "{back_text}");
        assert!(back_text.contains("The second chapter"), "{back_text}");
    }

    #[test]
    fn embeds_epub_images_as_recindex_resources() {
        let epub = epub_with_image();
        let converted = convert_bytes("book.epub", &epub, OutputFormat::Mobi).unwrap();
        let bytes = &converted[0].bytes;
        let r0 = record0(bytes);
        let count = u16::from_be_bytes([bytes[76], bytes[77]]) as usize;
        let first_image = u32::from_be_bytes([r0[108], r0[109], r0[110], r0[111]]);
        assert!(first_image != 0xFFFF_FFFF);
        let offsets: Vec<usize> = (0..=count)
            .map(|index| {
                if index == count {
                    bytes.len()
                } else {
                    let base = 78 + index * 8;
                    u32::from_be_bytes([
                        bytes[base],
                        bytes[base + 1],
                        bytes[base + 2],
                        bytes[base + 3],
                    ]) as usize
                }
            })
            .collect();
        let image = &bytes[offsets[first_image as usize]..offsets[first_image as usize + 1]];
        assert!(image.starts_with(b"\x89PNG"));
        let back = convert_bytes("book.mobi", bytes, OutputFormat::Epub).unwrap();
        let archive = zip::ZipArchive::new(std::io::Cursor::new(&back[0].bytes)).unwrap();
        assert!(archive
            .file_names()
            .any(|name| name.starts_with("OEBPS/images/")));
    }

    #[test]
    fn writes_azw3_from_epub_and_reads_it_back() {
        let epub = epub3_fixture();
        let converted = convert_bytes("book.epub", &epub, OutputFormat::Azw3).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("book.azw3"));
        let bytes = &converted[0].bytes;
        assert!(crate::mobi::is_mobi_container(bytes));
        assert_eq!(crate::mobi::kind(bytes), Some(InputFormat::Azw3));
        let r0 = record0(bytes);
        assert_eq!(u32::from_be_bytes([r0[36], r0[37], r0[38], r0[39]]), 8);
        let text = convert_bytes("book.azw3", bytes, OutputFormat::Text).unwrap();
        let text = String::from_utf8(text[0].bytes.clone()).unwrap();
        assert!(text.contains("A quiet beginning."), "{text}");
        assert!(text.contains("The second chapter"), "{text}");
    }

    #[test]
    fn converts_documents_and_images_to_kindle_formats() {
        let markdown = b"# Heading\n\nHello from Markdown.\n\n## Second\n\nMore text.";
        for target in [OutputFormat::Mobi, OutputFormat::Azw3] {
            let converted = convert_bytes("notes.md", markdown, target).unwrap();
            let back = convert_bytes(
                if target == OutputFormat::Mobi {
                    "notes.mobi"
                } else {
                    "notes.azw3"
                },
                &converted[0].bytes,
                OutputFormat::Text,
            )
            .unwrap();
            let back = String::from_utf8(back[0].bytes.clone()).unwrap();
            assert!(back.contains("Hello from Markdown."), "{back}");
            assert!(back.contains("Heading"), "{back}");

            let png = png_fixture();
            let image = convert_bytes("photo.png", &png, target).unwrap();
            let image_name = if target == OutputFormat::Mobi {
                "photo.mobi"
            } else {
                "photo.azw3"
            };
            let back = convert_bytes(image_name, &image[0].bytes, OutputFormat::Epub).unwrap();
            assert!(crate::ebook::is_epub_container(&back[0].bytes));
        }
    }

    #[test]
    fn converts_mobi_and_azw3_between_each_other() {
        let epub = epub3_fixture();
        let mobi = convert_bytes("book.epub", &epub, OutputFormat::Mobi).unwrap();
        let azw3 = convert_bytes("book.mobi", &mobi[0].bytes, OutputFormat::Azw3).unwrap();
        assert_eq!(crate::mobi::kind(&azw3[0].bytes), Some(InputFormat::Azw3));
        let back = convert_bytes("book.azw3", &azw3[0].bytes, OutputFormat::Mobi).unwrap();
        assert_eq!(crate::mobi::kind(&back[0].bytes), Some(InputFormat::Mobi));
        let text = convert_bytes("book.mobi", &back[0].bytes, OutputFormat::Text).unwrap();
        let text = String::from_utf8(text[0].bytes.clone()).unwrap();
        assert!(text.contains("A quiet beginning."), "{text}");
    }
}

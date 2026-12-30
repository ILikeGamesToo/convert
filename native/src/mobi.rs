// SPDX-License-Identifier: GPL-2.0-or-later

//! PalmDOC, MOBI 6 and KF8 (AZW3) e-book reading.
//!
//! A MOBI or AZW3 file is a Palm database: a header naming the records, a
//! record 0 holding the PalmDOC and MOBI headers (and an EXTH metadata block),
//! then compressed text records and image resources. MOBI 6 stores one HTML
//! stream split by `<mbp:pagebreak>` tags; KF8 stores a skeleton and fragments
//! indexed by INDX records, which are reassembled into one XHTML document per
//! section. This module reads both and builds an EPUB in memory, which the
//! normal EPUB path then converts to text, HTML, Markdown, PDF, DOCX and the
//! other document targets. DRM is refused and never decrypted.

use crate::convert::ConvertedFile;
use crate::ebook::{self, ResolvedImage};
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::video::{VideoControl, VideoToolConfig};
use markup5ever_rcdom::{Handle, NodeData};
use rbook::epub::{Epub, EpubChapter};
use std::collections::{BTreeMap, HashMap};

/// The most decompressed text this reader will hold for one book.
const MAX_TEXT_BYTES: usize = 256 * 1024 * 1024;

/// The most bytes one image resource may hold.
const MAX_RESOURCE_BYTES: usize = 64 * 1024 * 1024;

/// The most recursion steps a HUFF/CDIC dictionary entry may take.
const MAX_HUFF_DEPTH: usize = 8;

/// Whether `bytes` are a PalmDOC container, which is what MOBI and AZW3 are:
/// the Palm database header names `BOOKMOBI` in its type/creator fields, or
/// `TEXtREAd` for a plain PalmDOC.
pub(crate) fn is_mobi_container(bytes: &[u8]) -> bool {
    bytes.len() >= 68 && (&bytes[60..68] == b"BOOKMOBI" || &bytes[60..68] == b"TEXtREAd")
}

/// Which of the two Kindle formats the container holds. A KF8 header (version
/// 8 or later) or a combo file with an EXTH boundary is AZW3; everything else
/// is MOBI 6.
pub(crate) fn kind(bytes: &[u8]) -> Option<crate::input_format::InputFormat> {
    if !is_mobi_container(bytes) {
        return None;
    }
    let pdb = Pdb::new(bytes).ok()?;
    let record0 = pdb.record(0)?;
    let headers = parse_headers(record0).ok()?;
    let is_kf8 = headers.mobi.version >= 8
        || headers
            .exth
            .boundary
            .is_some_and(|boundary| boundary < 0xFFFF_FFFF);
    Some(if is_kf8 {
        crate::input_format::InputFormat::Azw3
    } else {
        crate::input_format::InputFormat::Mobi
    })
}

fn u16_be(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|field| u16::from_be_bytes([field[0], field[1]]))
}

fn u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|field| u32::from_be_bytes([field[0], field[1], field[2], field[3]]))
}

fn corrupt(message: impl Into<String>) -> ConvertError {
    ConvertError::EbookCorrupt {
        message: message.into(),
    }
}

struct Pdb<'a> {
    bytes: &'a [u8],
    offsets: Vec<(usize, usize)>,
}

impl<'a> Pdb<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self, ConvertError> {
        if bytes.len() < 78 {
            return Err(corrupt("the Palm database header is truncated"));
        }
        let count = usize::from(u16_be(bytes, 76).unwrap_or(0));
        let table_end = 78 + count * 8;
        if table_end > bytes.len() {
            return Err(corrupt("the Palm record table is truncated"));
        }
        let mut starts = Vec::with_capacity(count);
        for index in 0..count {
            let start = u32_be(bytes, 78 + index * 8).unwrap_or(0) as usize;
            starts.push(start);
        }
        let mut offsets = Vec::with_capacity(count);
        for index in 0..count {
            let start = starts[index];
            let end = starts.get(index + 1).copied().unwrap_or(bytes.len());
            if start > end || end > bytes.len() {
                return Err(corrupt("a Palm record offset is out of bounds"));
            }
            offsets.push((start, end));
        }
        Ok(Self { bytes, offsets })
    }

    fn record(&self, index: usize) -> Option<&'a [u8]> {
        let (start, end) = *self.offsets.get(index)?;
        self.bytes.get(start..end)
    }
}

#[derive(Clone, Copy, Default)]
struct Palmdoc {
    compression: u16,
    num_text_records: u16,
    encryption: u16,
}

#[derive(Clone, Copy, Default)]
struct MobiHeader {
    length: u32,
    encoding: u32,
    uid: u32,
    version: u32,
    title_offset: u32,
    title_length: u32,
    locale_language: u8,
    locale_region: u8,
    resource_start: u32,
    huffcdic: u32,
    num_huffcdic: u32,
    exth_flag: u32,
    trailing_flags: u32,
    frag: u32,
    skel: u32,
}

#[derive(Default)]
struct Exth {
    title: Option<String>,
    creators: Vec<String>,
    language: Option<String>,
    boundary: Option<u32>,
    cover_offset: Option<u32>,
    thumbnail_offset: Option<u32>,
    asin: Option<String>,
}

struct Headers {
    palmdoc: Palmdoc,
    mobi: MobiHeader,
    exth: Exth,
}

fn parse_headers(record0: &[u8]) -> Result<Headers, ConvertError> {
    if record0.len() < 20 || &record0[16..20] != b"MOBI" {
        return Err(corrupt("the record has no MOBI header"));
    }
    let palmdoc = Palmdoc {
        compression: u16_be(record0, 0).unwrap_or(0),
        num_text_records: u16_be(record0, 8).unwrap_or(0),
        encryption: u16_be(record0, 12).unwrap_or(0),
    };
    let mobi = MobiHeader {
        length: u32_be(record0, 20).unwrap_or(0),
        encoding: u32_be(record0, 28).unwrap_or(65001),
        uid: u32_be(record0, 32).unwrap_or(0),
        version: u32_be(record0, 36).unwrap_or(0),
        title_offset: u32_be(record0, 84).unwrap_or(0),
        title_length: u32_be(record0, 88).unwrap_or(0),
        locale_region: record0.get(94).copied().unwrap_or(0),
        locale_language: record0.get(95).copied().unwrap_or(0),
        resource_start: u32_be(record0, 108).unwrap_or(0xFFFF_FFFF),
        huffcdic: u32_be(record0, 112).unwrap_or(0xFFFF_FFFF),
        num_huffcdic: u32_be(record0, 116).unwrap_or(0),
        exth_flag: u32_be(record0, 128).unwrap_or(0),
        trailing_flags: u32_be(record0, 240).unwrap_or(0),
        frag: u32_be(record0, 248).unwrap_or(0xFFFF_FFFF),
        skel: u32_be(record0, 252).unwrap_or(0xFFFF_FFFF),
    };
    let exth = if mobi.exth_flag & 0x40 != 0 {
        let start = 16usize.saturating_add(mobi.length as usize);
        record0
            .get(start..)
            .map(|bytes| parse_exth(bytes, mobi.encoding))
            .unwrap_or_default()
    } else {
        Exth::default()
    };
    Ok(Headers {
        palmdoc,
        mobi,
        exth,
    })
}

fn parse_exth(bytes: &[u8], encoding: u32) -> Exth {
    let mut exth = Exth::default();
    if bytes.len() < 12 || &bytes[0..4] != b"EXTH" {
        return exth;
    }
    let count = u32_be(bytes, 8).unwrap_or(0) as usize;
    let mut offset = 12usize;
    for _ in 0..count {
        let Some(kind) = u32_be(bytes, offset) else {
            break;
        };
        let Some(length) = u32_be(bytes, offset + 4).map(|value| value as usize) else {
            break;
        };
        if length < 8 || offset + length > bytes.len() {
            break;
        }
        let data = &bytes[offset + 8..offset + length];
        match kind {
            100 => exth.creators.push(decode_bytes(data, encoding)),
            113 => exth.asin = Some(decode_bytes(data, encoding)),
            121 => exth.boundary = Some(read_uint(data)),
            201 => exth.cover_offset = Some(read_uint(data)),
            202 => exth.thumbnail_offset = Some(read_uint(data)),
            503 => exth.title = Some(decode_bytes(data, encoding)),
            524 => exth.language = Some(decode_bytes(data, encoding)),
            _ => {}
        }
        offset += length;
    }
    exth
}

fn read_uint(bytes: &[u8]) -> u32 {
    match bytes.len() {
        0 => 0,
        1 => u32::from(bytes[0]),
        2 => u32::from(u16::from_be_bytes([bytes[0], bytes[1]])),
        _ => u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
    }
}

fn decode_bytes(bytes: &[u8], encoding: u32) -> String {
    match encoding {
        65001 => String::from_utf8_lossy(bytes).into_owned(),
        1252 => {
            let mut out = String::with_capacity(bytes.len());
            for &byte in bytes {
                out.push(cp1252_char(byte));
            }
            out
        }
        _ => bytes.iter().map(|&byte| char::from(byte)).collect(),
    }
}

fn cp1252_char(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}',
        '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

enum Decompressor {
    None,
    PalmDoc,
    HuffCdic(HuffCdic),
}

struct HuffCdic {
    table1: Vec<(bool, u8, u32)>,
    table2: Vec<(u32, u32)>,
    dictionary: Vec<(Vec<u8>, bool)>,
}

impl HuffCdic {
    fn build(pdb: &Pdb<'_>, start: usize, mobi: &MobiHeader) -> Result<Self, ConvertError> {
        let load = |index: usize| -> Result<&[u8], ConvertError> {
            pdb.record(start + index)
                .ok_or_else(|| corrupt("a HUFF/CDIC record is missing"))
        };
        let huff = load(mobi.huffcdic as usize)?;
        if huff.len() < 16 || &huff[0..4] != b"HUFF" {
            return Err(corrupt("the HUFF record is invalid"));
        }
        let offset1 = u32_be(huff, 8).unwrap_or(0) as usize;
        let offset2 = u32_be(huff, 12).unwrap_or(0) as usize;
        let mut table1 = Vec::with_capacity(256);
        for index in 0..256 {
            let value = u32_be(huff, offset1 + index * 4).unwrap_or(0);
            table1.push((value & 0x80 != 0, (value & 0x1F) as u8, value >> 8));
        }
        let mut table2 = vec![(0u32, 0u32); 33];
        for (index, entry) in table2.iter_mut().enumerate().skip(1) {
            let offset = offset2 + (index - 1) * 8;
            *entry = (
                u32_be(huff, offset).unwrap_or(0),
                u32_be(huff, offset + 4).unwrap_or(0),
            );
        }
        let mut dictionary = Vec::new();
        for index in 1..mobi.num_huffcdic as usize {
            let record = load(mobi.huffcdic as usize + index)?;
            if record.len() < 16 || &record[0..4] != b"CDIC" {
                return Err(corrupt("a CDIC record is invalid"));
            }
            let length = u32_be(record, 4).unwrap_or(0) as usize;
            let num_entries = u32_be(record, 8).unwrap_or(0) as usize;
            let code_length = u32_be(record, 12).unwrap_or(0);
            let available = num_entries.saturating_sub(dictionary.len());
            let entries = (1usize << code_length.min(16)).min(available);
            let buffer = record
                .get(length..)
                .ok_or_else(|| corrupt("the CDIC record is truncated"))?;
            for entry in 0..entries {
                let offset = u16_be(buffer, entry * 2).unwrap_or(0) as usize;
                let header = u16_be(buffer, offset).unwrap_or(0);
                let value_length = usize::from(header & 0x7FFF);
                let decompressed = header & 0x8000 != 0;
                let value = buffer
                    .get(offset + 2..offset + 2 + value_length)
                    .ok_or_else(|| corrupt("a CDIC dictionary entry is truncated"))?;
                dictionary.push((value.to_vec(), decompressed));
            }
        }
        Ok(Self {
            table1,
            table2,
            dictionary,
        })
    }

    fn decompress(&mut self, input: &[u8], depth: usize) -> Result<Vec<u8>, ConvertError> {
        if depth > MAX_HUFF_DEPTH {
            return Err(corrupt("the HUFF/CDIC dictionary nests too deeply"));
        }
        let bit_length = input.len() * 8;
        let mut output = Vec::new();
        let mut position = 0usize;
        while position < bit_length {
            let bits = read32_bits(input, position);
            let (found, mut code_length, mut value) = self.table1[(bits >> 24) as usize];
            if !found {
                if code_length == 0 {
                    code_length = 1;
                }
                while code_length <= 32
                    && (bits >> (32 - u32::from(code_length))) < self.table2[code_length as usize].0
                {
                    code_length += 1;
                }
                if code_length > 32 {
                    return Err(corrupt("the HUFF/CDIC code length is invalid"));
                }
                value = self.table2[code_length as usize].1;
            }
            if code_length == 0 {
                return Err(corrupt("the HUFF/CDIC code length is zero"));
            }
            position += usize::from(code_length);
            if position > bit_length {
                break;
            }
            let code = value.wrapping_sub(bits >> (32 - u32::from(code_length))) as usize;
            let Some((result, decompressed)) = self.dictionary.get(code).cloned() else {
                return Err(corrupt("the HUFF/CDIC dictionary index is out of range"));
            };
            let result = if decompressed {
                result
            } else {
                let expanded = self.decompress(&result, depth + 1)?;
                if let Some(entry) = self.dictionary.get_mut(code) {
                    *entry = (expanded.clone(), true);
                }
                expanded
            };
            if output.len().saturating_add(result.len()) > MAX_TEXT_BYTES {
                return Err(ConvertError::EbookTooLarge {
                    max: MAX_TEXT_BYTES as u64,
                });
            }
            output.extend_from_slice(&result);
        }
        Ok(output)
    }
}

fn read32_bits(bytes: &[u8], from: usize) -> u32 {
    let start_byte = from >> 3;
    let end = from + 32;
    let end_byte = end >> 3;
    let mut bits = 0u64;
    for index in start_byte..=end_byte {
        bits = (bits << 8) | u64::from(bytes.get(index).copied().unwrap_or(0));
    }
    let shift = 8 - (end & 7);
    ((bits >> shift) & 0xFFFF_FFFF) as u32
}

pub(crate) fn decompress_palmdoc(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let mut output = Vec::with_capacity(input.len().saturating_mul(2));
    let mut index = 0usize;
    while index < input.len() {
        let byte = input[index];
        index += 1;
        match byte {
            0 => output.push(0),
            1..=8 => {
                let count = usize::from(byte);
                let end = index
                    .checked_add(count)
                    .filter(|end| *end <= input.len())
                    .ok_or_else(|| corrupt("a PalmDOC literal run is truncated"))?;
                output.extend_from_slice(&input[index..end]);
                index = end;
            }
            9..=0x7F => output.push(byte),
            0x80..=0xBF => {
                let next = *input
                    .get(index)
                    .ok_or_else(|| corrupt("a PalmDOC back-reference is truncated"))?;
                index += 1;
                let combined = (u16::from(byte) << 8) | u16::from(next);
                let distance = usize::from((combined & 0x3FFF) >> 3);
                let length = usize::from((combined & 7) + 3);
                if distance == 0 || distance > output.len() {
                    return Err(corrupt("a PalmDOC back-reference points before the output"));
                }
                for _ in 0..length {
                    let value = output[output.len() - distance];
                    output.push(value);
                }
            }
            _ => {
                output.push(b' ');
                output.push(byte ^ 0x80);
            }
        }
        if output.len() > MAX_TEXT_BYTES {
            return Err(ConvertError::EbookTooLarge {
                max: MAX_TEXT_BYTES as u64,
            });
        }
    }
    Ok(output)
}

fn varint_from_end(data: &[u8]) -> usize {
    let start = data.len().saturating_sub(4);
    let mut value = 0usize;
    for &byte in &data[start..] {
        if byte & 0x80 != 0 {
            value = 0;
        }
        value = (value << 7) | usize::from(byte & 0x7F);
    }
    value
}

fn remove_trailing_entries(mut data: &[u8], flags: u32) -> &[u8] {
    let multibyte = flags & 1 != 0;
    let count = (flags >> 1).count_ones();
    for _ in 0..count {
        let length = varint_from_end(data);
        if length == 0 || length > data.len() {
            break;
        }
        data = &data[..data.len() - length];
    }
    if multibyte && !data.is_empty() {
        let length = usize::from(data[data.len() - 1] & 0b11) + 1;
        if length <= data.len() {
            data = &data[..data.len() - length];
        }
    }
    data
}

struct Book<'a> {
    pdb: Pdb<'a>,
    start: usize,
    headers: Headers,
    decompressor: Decompressor,
}

impl<'a> Book<'a> {
    fn open(input: &'a [u8]) -> Result<Self, ConvertError> {
        if !is_mobi_container(input) {
            return Err(corrupt("the file is not a PalmDOC/MOBI container"));
        }
        let pdb = Pdb::new(input)?;
        let record0 = pdb
            .record(0)
            .ok_or_else(|| corrupt("the Palm database has no record 0"))?;
        let mut headers = parse_headers(record0)?;
        let mut start = 0usize;
        if headers.mobi.version < 8 {
            if let Some(boundary) = headers.exth.boundary {
                if boundary < 0xFFFF_FFFF {
                    if let Some(kf8_record) = pdb.record(boundary as usize) {
                        if let Ok(kf8_headers) = parse_headers(kf8_record) {
                            if kf8_headers.mobi.version >= 8 {
                                headers = kf8_headers;
                                start = boundary as usize;
                            }
                        }
                    }
                }
            }
        }
        if headers.palmdoc.encryption != 0 {
            return Err(ConvertError::EbookDrm {
                scheme: "Mobipocket".to_owned(),
            });
        }
        let decompressor = match headers.palmdoc.compression {
            1 => Decompressor::None,
            2 => Decompressor::PalmDoc,
            17480 => Decompressor::HuffCdic(HuffCdic::build(&pdb, start, &headers.mobi)?),
            other => {
                return Err(corrupt(format!(
                    "the PalmDOC compression type {other} is not supported"
                )))
            }
        };
        Ok(Self {
            pdb,
            start,
            headers,
            decompressor,
        })
    }

    fn load_text(&mut self, index: usize) -> Result<Vec<u8>, ConvertError> {
        let record = self
            .pdb
            .record(self.start + index + 1)
            .ok_or_else(|| corrupt("a text record is missing"))?;
        let data = remove_trailing_entries(record, self.headers.mobi.trailing_flags);
        match &mut self.decompressor {
            Decompressor::None => Ok(data.to_vec()),
            Decompressor::PalmDoc => decompress_palmdoc(data),
            Decompressor::HuffCdic(huff) => huff.decompress(data, 0),
        }
    }

    fn all_text(&mut self) -> Result<Vec<u8>, ConvertError> {
        let count = usize::from(self.headers.palmdoc.num_text_records);
        let mut text = Vec::new();
        for index in 0..count {
            let record = self.load_text(index)?;
            if text.len().saturating_add(record.len()) > MAX_TEXT_BYTES {
                return Err(ConvertError::EbookTooLarge {
                    max: MAX_TEXT_BYTES as u64,
                });
            }
            text.extend_from_slice(&record);
        }
        Ok(text)
    }

    fn load_resource(&self, index: usize) -> Option<&'a [u8]> {
        let resource_start = self.headers.mobi.resource_start;
        if resource_start == 0xFFFF_FFFF {
            return None;
        }
        let record = self.pdb.record(resource_start as usize + index)?;
        if record.len() >= 4
            && (&record[0..4] == b"FONT" || &record[0..4] == b"VIDE" || &record[0..4] == b"AUDI")
        {
            return None;
        }
        Some(record)
    }

    fn title(&self, input_name: &str) -> String {
        if let Some(title) = &self.headers.exth.title {
            let title = title.trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
        let record0 = self.pdb.record(self.start).unwrap_or_default();
        let offset = self.headers.mobi.title_offset as usize;
        let length = self.headers.mobi.title_length as usize;
        if let Some(bytes) = record0.get(offset..offset.saturating_add(length)) {
            let title = decode_bytes(bytes, self.headers.mobi.encoding);
            let title = title.trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
        ebook::title_from_name(input_name)
    }

    fn language(&self) -> String {
        if let Some(language) = &self.headers.exth.language {
            let language = language.trim();
            if !language.is_empty() {
                return language.to_owned();
            }
        }
        mobi_language(
            self.headers.mobi.locale_language,
            self.headers.mobi.locale_region,
        )
        .to_owned()
    }

    fn identifier(&self, input: &[u8]) -> String {
        if let Some(asin) = &self.headers.exth.asin {
            let asin = asin.trim();
            if !asin.is_empty() {
                return asin.to_owned();
            }
        }
        if self.headers.mobi.uid != 0 {
            return self.headers.mobi.uid.to_string();
        }
        ebook::identifier_for(input)
    }
}

fn mobi_language(language: u8, region: u8) -> &'static str {
    let base = match language {
        1 => "ar",
        2 => "bg",
        3 => "ca",
        4 => "zh",
        5 => "cs",
        6 => "da",
        7 => "de",
        8 => "el",
        9 => "en",
        10 => "es",
        11 => "fi",
        12 => "fr",
        13 => "he",
        14 => "hu",
        15 => "is",
        16 => "it",
        17 => "ja",
        18 => "ko",
        19 => "nl",
        20 => "no",
        21 => "pl",
        22 => "pt",
        23 => "rm",
        24 => "ro",
        25 => "ru",
        26 => "hr",
        27 => "sk",
        28 => "sq",
        29 => "sv",
        30 => "th",
        31 => "tr",
        32 => "ur",
        33 => "id",
        34 => "uk",
        35 => "be",
        36 => "sl",
        37 => "et",
        38 => "lv",
        39 => "lt",
        41 => "fa",
        42 => "vi",
        43 => "hy",
        44 => "az",
        45 => "eu",
        47 => "mk",
        54 => "af",
        55 => "ka",
        57 => "hi",
        62 => "ms",
        63 => "kk",
        65 => "sw",
        67 => "uz",
        68 => "tt",
        69 => "bn",
        70 => "pa",
        71 => "gu",
        73 => "ta",
        74 => "te",
        75 => "kn",
        76 => "ml",
        78 => "mr",
        82 => "cy",
        83 => "gl",
        97 => "ne",
        98 => "fy",
        _ => "und",
    };
    let _ = region;
    base
}

struct ResourceMap {
    by_index: HashMap<usize, String>,
    resources: Vec<(String, Vec<u8>)>,
}

impl ResourceMap {
    fn new() -> Self {
        Self {
            by_index: HashMap::new(),
            resources: Vec::new(),
        }
    }

    fn add(&mut self, index: usize, bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() || bytes.len() > MAX_RESOURCE_BYTES {
            return None;
        }
        if let Some(href) = self.by_index.get(&index) {
            return Some(href.clone());
        }
        let (extension, _media_type) = image_kind(bytes);
        let href = format!("images/img{}.{}", self.resources.len(), extension);
        self.resources.push((href.clone(), bytes.to_vec()));
        self.by_index.insert(index, href.clone());
        Some(href)
    }
}

fn image_kind(bytes: &[u8]) -> (&'static str, &'static str) {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        ("png", "image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ("jpg", "image/jpeg")
    } else if bytes.starts_with(b"GIF8") {
        ("gif", "image/gif")
    } else if bytes.starts_with(b"BM") {
        ("bmp", "image/bmp")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ("webp", "image/webp")
    } else if bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml") {
        ("svg", "image/svg+xml")
    } else {
        ("jpg", "image/jpeg")
    }
}

struct ChapterData {
    title: String,
    body: String,
}

fn pagebreak_starts(bytes: &[u8]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'<' {
            if let Some(end) = pagebreak_tag_end(bytes, index) {
                starts.push(index);
                index = end;
                continue;
            }
        }
        index += 1;
    }
    starts
}

fn pagebreak_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    if bytes
        .get(index..index + 4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"mbp:"))
    {
        index += 4;
    }
    if !bytes
        .get(index..index + 9)
        .is_some_and(|name| name.eq_ignore_ascii_case(b"pagebreak"))
    {
        return None;
    }
    index += 9;
    while index < bytes.len() && bytes[index] != b'>' {
        index += 1;
    }
    (index < bytes.len()).then_some(index + 1)
}

fn remove_pagebreak_tags(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'<' {
            if let Some(end) = pagebreak_tag_end(bytes, index) {
                out.push_str(&html[cursor..index]);
                cursor = end;
                index = end;
                continue;
            }
        }
        index += 1;
    }
    out.push_str(&html[cursor..]);
    out
}

fn collect_filepos(bytes: &[u8]) -> Vec<u32> {
    let mut values = BTreeMap::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        let Some(relative_end) = bytes[index..].iter().position(|&byte| byte == b'>') else {
            break;
        };
        let end = index + relative_end;
        let tag = &bytes[index..end];
        if let Some(value) = filepos_in_tag(tag) {
            values.insert(value, ());
        }
        index = end + 1;
    }
    values.into_keys().collect()
}

fn filepos_in_tag(tag: &[u8]) -> Option<u32> {
    let mut index = 0usize;
    while index + 7 <= tag.len() {
        if tag[index..index + 7].eq_ignore_ascii_case(b"filepos") {
            let mut cursor = index + 7;
            while cursor < tag.len() && tag[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if tag.get(cursor) == Some(&b'=') {
                cursor += 1;
            }
            while cursor < tag.len() && tag[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if matches!(tag.get(cursor), Some(b'\'') | Some(b'"')) {
                cursor += 1;
            }
            let start = cursor;
            while cursor < tag.len() && tag[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor > start {
                if let Ok(text) = std::str::from_utf8(&tag[start..cursor]) {
                    if let Ok(value) = text.parse::<u32>() {
                        return Some(value);
                    }
                }
            }
        }
        index += 1;
    }
    None
}

fn insert_anchors(section: &[u8], section_start: usize, filepos: &[u32]) -> Vec<u8> {
    let section_end = section_start + section.len();
    let anchors: Vec<(usize, u32)> = filepos
        .iter()
        .copied()
        .filter(|value| {
            let value = *value as usize;
            value >= section_start && value < section_end
        })
        .map(|value| (value as usize - section_start, value))
        .collect();
    if anchors.is_empty() {
        return section.to_vec();
    }
    let mut out = Vec::with_capacity(section.len() + anchors.len() * 24);
    let mut cursor = 0usize;
    for (offset, value) in anchors {
        let offset = offset.min(section.len());
        if offset >= cursor {
            out.extend_from_slice(&section[cursor..offset]);
            cursor = offset;
        }
        out.extend_from_slice(format!("<a id=\"filepos{value}\"></a>").as_bytes());
    }
    out.extend_from_slice(&section[cursor..]);
    out
}

fn mobi6_chapters(
    book: &mut Book<'_>,
    resources: &mut ResourceMap,
) -> Result<Vec<ChapterData>, ConvertError> {
    let raw = book.all_text()?;
    let starts = pagebreak_starts(&raw);
    let mut section_starts = vec![0usize];
    section_starts.extend(starts);
    let filepos = collect_filepos(&raw);
    let mut chapters = Vec::new();
    for (index, start) in section_starts.iter().copied().enumerate() {
        let end = section_starts.get(index + 1).copied().unwrap_or(raw.len());
        if start >= end {
            continue;
        }
        let with_anchors = insert_anchors(&raw[start..end], start, &filepos);
        let html = decode_bytes(&with_anchors, book.headers.mobi.encoding);
        let html = remove_pagebreak_tags(&html);
        if let Some(chapter) = build_chapter(book, &html, chapters.len() + 1, resources)? {
            chapters.push(chapter);
        }
    }
    Ok(chapters)
}

fn build_chapter(
    book: &Book<'_>,
    html: &str,
    number: usize,
    resources: &mut ResourceMap,
) -> Result<Option<ChapterData>, ConvertError> {
    let dom = ebook::parse_html(html);
    rewrite_images(&dom.document, book, resources);
    let nodes = ebook::body_nodes(&dom);
    let fragment = ebook::xhtml_fragment(&nodes, Some(&|_| None::<ResolvedImage>));
    let text = ebook::text_nodes(&nodes);
    if text.trim().is_empty() && !fragment.contains("<img") {
        return Ok(None);
    }
    let title = ebook::heading_text(&nodes).unwrap_or_else(|| format!("Chapter {number}"));
    Ok(Some(ChapterData {
        title,
        body: fragment,
    }))
}

fn rewrite_images(node: &Handle, book: &Book<'_>, resources: &mut ResourceMap) {
    if let NodeData::Element { name, attrs, .. } = &node.data {
        let local = name.local.to_string().to_ascii_lowercase();
        if local == "img" || local == "image" {
            let mut attrs = attrs.borrow_mut();
            let mut recindex = None;
            let mut embed = None;
            for attribute in attrs.iter() {
                let attr_name = attribute.name.local.to_string().to_ascii_lowercase();
                let value = attribute.value.to_string();
                if attr_name == "recindex" {
                    recindex = value.trim().parse::<usize>().ok();
                } else if (attr_name == "src" || attr_name == "href" || attr_name == "xlink:href")
                    && value.starts_with("kindle:embed:")
                {
                    embed = parse_kindle_embed(&value);
                }
            }
            let resolved = recindex
                .and_then(|recindex| {
                    let index = recindex.checked_sub(1)?;
                    let bytes = book.load_resource(index)?;
                    resources.add(index, bytes)
                })
                .or_else(|| {
                    embed.and_then(|id| {
                        let index = id.checked_sub(1)?;
                        let bytes = book.load_resource(index)?;
                        resources.add(index, bytes)
                    })
                });
            if let Some(href) = resolved {
                let mut has_src = false;
                for attribute in attrs.iter_mut() {
                    let attr_name = attribute.name.local.to_string().to_ascii_lowercase();
                    if attr_name == "src" || attr_name == "href" || attr_name == "xlink:href" {
                        attribute.value = href.clone().into();
                        has_src = true;
                    }
                }
                if !has_src {
                    attrs.push(markup5ever::Attribute {
                        name: markup5ever::QualName::new(
                            None,
                            markup5ever::ns!(),
                            markup5ever::LocalName::from("src"),
                        ),
                        value: href.into(),
                    });
                }
            }
            attrs.retain(|attribute| attribute.name.local.to_string() != "recindex");
        }
    }
    for child in node.children.borrow().iter() {
        rewrite_images(child, book, resources);
    }
}

fn parse_kindle_embed(value: &str) -> Option<usize> {
    let rest = value.strip_prefix("kindle:embed:")?;
    let id = rest.split('?').next().unwrap_or(rest);
    usize::from_str_radix(id, 32).ok()
}

struct IndexEntry {
    name: String,
    tags: HashMap<u32, Vec<u32>>,
}

struct IndexData {
    table: Vec<IndexEntry>,
}

fn read_varint(bytes: &[u8], start: usize) -> (u32, usize) {
    let mut value = 0u32;
    let mut length = 0usize;
    for &byte in bytes.get(start..start + 4).unwrap_or_default() {
        value = (value << 7) | u32::from(byte & 0x7F);
        length += 1;
        if byte & 0x80 != 0 {
            break;
        }
    }
    (value, length.max(1))
}

fn get_index_data(book: &Book<'_>, indx_index: usize) -> Result<IndexData, ConvertError> {
    let load = |index: usize| -> Result<&[u8], ConvertError> {
        book.pdb
            .record(book.start + index)
            .ok_or_else(|| corrupt("an INDX record is missing"))
    };
    let indx_record = load(indx_index)?;
    if indx_record.len() < 56 || &indx_record[0..4] != b"INDX" {
        return Err(corrupt("the INDX record is invalid"));
    }
    let length = u32_be(indx_record, 4).unwrap_or(0) as usize;
    let num_records = u32_be(indx_record, 24).unwrap_or(0) as usize;
    let tagx = indx_record
        .get(length..)
        .ok_or_else(|| corrupt("the TAGX section is missing"))?;
    if tagx.len() < 12 || &tagx[0..4] != b"TAGX" {
        return Err(corrupt("the TAGX section is invalid"));
    }
    let tagx_length = u32_be(tagx, 4).unwrap_or(0) as usize;
    let num_control_bytes = u32_be(tagx, 8).unwrap_or(0) as usize;
    let num_tags = tagx_length.saturating_sub(12) / 4;
    let mut tag_table = Vec::with_capacity(num_tags);
    for index in 0..num_tags {
        let offset = 12 + index * 4;
        let tag = u32::from(tagx.get(offset).copied().unwrap_or(0));
        let num_values = u32::from(tagx.get(offset + 1).copied().unwrap_or(0));
        let mask = tagx.get(offset + 2).copied().unwrap_or(0);
        let end = tagx.get(offset + 3).copied().unwrap_or(0);
        tag_table.push((tag, num_values, mask, end));
    }
    let mut table = Vec::new();
    for index in 0..num_records {
        let record = load(indx_index + 1 + index)?;
        if record.len() < 56 || &record[0..4] != b"INDX" {
            return Err(corrupt("an INDX data record is invalid"));
        }
        let record_idxt = u32_be(record, 20).unwrap_or(0) as usize;
        let record_count = u32_be(record, 24).unwrap_or(0) as usize;
        for entry in 0..record_count {
            let offset_offset = record_idxt + 4 + 2 * entry;
            let offset = u16_be(record, offset_offset).unwrap_or(0) as usize;
            let name_length = usize::from(*record.get(offset).unwrap_or(&0));
            let name_start = offset + 1;
            let name_end = name_start + name_length;
            let name =
                String::from_utf8_lossy(record.get(name_start..name_end).unwrap_or_default())
                    .into_owned();
            let start_pos = name_end;
            let mut control_byte_index = 0usize;
            let mut position = start_pos + num_control_bytes;
            let mut tags: Vec<(u32, Option<u32>, Option<u32>, u32)> = Vec::new();
            for &(tag, num_values, mask, end) in &tag_table {
                if end & 1 != 0 {
                    control_byte_index += 1;
                    continue;
                }
                let control = *record.get(start_pos + control_byte_index).unwrap_or(&0);
                let value = control & mask;
                if value == mask {
                    if mask.count_ones() > 1 {
                        let (value, length) = read_varint(record, position);
                        tags.push((tag, None, Some(value), num_values));
                        position += length;
                    } else {
                        tags.push((tag, Some(1), None, num_values));
                    }
                } else {
                    let shift = mask.trailing_zeros();
                    tags.push((tag, Some(u32::from(value >> shift)), None, num_values));
                }
            }
            let mut tag_map: HashMap<u32, Vec<u32>> = HashMap::new();
            for (tag, value_count, value_bytes, num_values) in tags {
                let mut values = Vec::new();
                if let Some(count) = value_count {
                    for _ in 0..count.saturating_mul(num_values) {
                        let (value, length) = read_varint(record, position);
                        values.push(value);
                        position += length;
                    }
                } else if let Some(bytes) = value_bytes {
                    let mut consumed = 0u32;
                    while consumed < bytes {
                        let (value, length) = read_varint(record, position);
                        values.push(value);
                        position += length;
                        consumed = consumed.saturating_add(length as u32);
                    }
                }
                tag_map.insert(tag, values);
            }
            table.push(IndexEntry {
                name,
                tags: tag_map,
            });
        }
    }
    Ok(IndexData { table })
}

struct Skeleton {
    num_frag: usize,
    offset: usize,
    length: usize,
}

struct Fragment {
    insert_offset: usize,
    offset: usize,
    length: usize,
}

fn kf8_chapters(
    book: &mut Book<'_>,
    resources: &mut ResourceMap,
) -> Result<Vec<ChapterData>, ConvertError> {
    let kf8 = book.headers.mobi;
    let skel_data = get_index_data(book, kf8.skel as usize)?;
    let frag_data = get_index_data(book, kf8.frag as usize)?;
    let skeletons: Vec<Skeleton> = skel_data
        .table
        .iter()
        .map(|entry| Skeleton {
            num_frag: entry
                .tags
                .get(&1)
                .and_then(|values| values.first())
                .copied()
                .unwrap_or(0) as usize,
            offset: entry
                .tags
                .get(&6)
                .and_then(|values| values.first())
                .copied()
                .unwrap_or(0) as usize,
            length: entry
                .tags
                .get(&6)
                .and_then(|values| values.get(1))
                .copied()
                .unwrap_or(0) as usize,
        })
        .collect();
    let fragments: Vec<Fragment> = frag_data
        .table
        .iter()
        .map(|entry| Fragment {
            insert_offset: entry.name.trim().parse::<usize>().unwrap_or(0),
            offset: entry
                .tags
                .get(&6)
                .and_then(|values| values.first())
                .copied()
                .unwrap_or(0) as usize,
            length: entry
                .tags
                .get(&6)
                .and_then(|values| values.get(1))
                .copied()
                .unwrap_or(0) as usize,
        })
        .collect();
    let raw = book.all_text()?;
    let mut chapters = Vec::new();
    let mut frag_cursor = 0usize;
    for skeleton in skeletons {
        let frag_end = frag_cursor.saturating_add(skeleton.num_frag);
        let section_frags = fragments
            .get(frag_cursor..frag_end.min(fragments.len()))
            .unwrap_or_default();
        frag_cursor = frag_end;
        if section_frags.is_empty() {
            continue;
        }
        let section_length = skeleton.length
            + section_frags
                .iter()
                .map(|fragment| fragment.length)
                .sum::<usize>();
        let section_end = skeleton.offset.saturating_add(section_length);
        let section = raw
            .get(skeleton.offset..section_end.min(raw.len()))
            .unwrap_or_default();
        if section.len() < skeleton.length {
            continue;
        }
        let mut assembled = section[..skeleton.length].to_vec();
        for fragment in section_frags {
            let insert_offset = fragment
                .insert_offset
                .saturating_sub(skeleton.offset)
                .min(assembled.len());
            let fragment_start = skeleton.length + fragment.offset;
            let fragment_end = fragment_start + fragment.length;
            let fragment_bytes = section
                .get(fragment_start..fragment_end)
                .unwrap_or_default();
            assembled.splice(insert_offset..insert_offset, fragment_bytes.iter().copied());
        }
        let html = decode_bytes(&assembled, kf8.encoding);
        if let Some(chapter) = build_chapter(book, &html, chapters.len() + 1, resources)? {
            chapters.push(chapter);
        }
    }
    Ok(chapters)
}

/// Builds the EPUB bytes for a MOBI or AZW3 input.
fn build_epub(input_name: &str, input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let mut book = Book::open(input)?;
    let is_kf8 = book.headers.mobi.version >= 8;
    let mut resources = ResourceMap::new();
    let chapters = if is_kf8 {
        kf8_chapters(&mut book, &mut resources)?
    } else {
        mobi6_chapters(&mut book, &mut resources)?
    };
    if chapters.is_empty() {
        return Err(ConvertError::EbookEmpty);
    }
    let title = book.title(input_name);
    let language = book.language();
    let identifier = book.identifier(input);
    let mut builder = Epub::builder()
        .identifier(identifier)
        .title(title.clone())
        .language(language);
    if !book.headers.exth.creators.is_empty() {
        let authors = book.headers.exth.creators.join(", ");
        builder = builder.author(authors);
    }
    for (href, bytes) in &resources.resources {
        builder = builder.resource((href.as_str(), bytes.as_slice()));
    }
    let chapter_count = chapters.len();
    for (index, chapter) in chapters.into_iter().enumerate() {
        builder = builder.chapter(
            EpubChapter::new(chapter.title)
                .href(format!("part{index}.xhtml"))
                .xhtml_body(chapter.body.into_bytes()),
        );
    }
    let epub = builder.build();
    let bytes = epub
        .write()
        .compression(6)
        .to_vec()
        .map_err(|error| ConvertError::EbookWrite(error.to_string()))?;
    ebook::validate_written_epub(&bytes, chapter_count)?;
    Ok(bytes)
}

/// Converts a MOBI or AZW3 input by building an EPUB in memory and handing it
/// to the normal EPUB conversion path.
pub(crate) fn convert_mobi(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let epub_bytes = build_epub(input_name, input)?;
    if target == OutputFormat::Epub {
        return Ok(vec![ConvertedFile {
            name: crate::shared::output_name(input_name, "epub"),
            bytes: epub_bytes,
        }]);
    }
    let stem = std::path::Path::new(input_name)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "book".to_owned());
    let epub_name = format!("{stem}.epub");
    crate::convert::convert_bytes_with_video_control(
        &epub_name,
        &epub_bytes,
        target,
        options,
        video,
        control,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use crate::input_format::InputFormat;
    use std::path::PathBuf;

    fn mobi_fixture(version: u32, encryption: u16, text: &[u8]) -> Vec<u8> {
        let title = b"Test Book";
        let mobi_length = 232u32;
        let title_offset = 16 + mobi_length;
        let mut record0 = vec![0u8; title_offset as usize];
        record0[0..2].copy_from_slice(&1u16.to_be_bytes());
        record0[4..8].copy_from_slice(&(text.len() as u32).to_be_bytes());
        record0[8..10].copy_from_slice(&1u16.to_be_bytes());
        record0[10..12].copy_from_slice(&4096u16.to_be_bytes());
        record0[12..14].copy_from_slice(&encryption.to_be_bytes());
        record0[16..20].copy_from_slice(b"MOBI");
        record0[20..24].copy_from_slice(&mobi_length.to_be_bytes());
        record0[28..32].copy_from_slice(&65001u32.to_be_bytes());
        record0[32..36].copy_from_slice(&12345u32.to_be_bytes());
        record0[36..40].copy_from_slice(&version.to_be_bytes());
        record0[84..88].copy_from_slice(&title_offset.to_be_bytes());
        record0[88..92].copy_from_slice(&(title.len() as u32).to_be_bytes());
        record0[95] = 9;
        record0[108..112].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        record0[112..116].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        record0.extend_from_slice(title);

        let mut pdb = vec![0u8; 78];
        pdb[0..9].copy_from_slice(b"Test Book");
        pdb[60..68].copy_from_slice(b"BOOKMOBI");
        pdb[76..78].copy_from_slice(&2u16.to_be_bytes());
        let record0_offset = 78 + 2 * 8;
        let record1_offset = record0_offset + record0.len();
        pdb.extend_from_slice(&(record0_offset as u32).to_be_bytes());
        pdb.extend_from_slice(&0u32.to_be_bytes());
        pdb.extend_from_slice(&(record1_offset as u32).to_be_bytes());
        pdb.extend_from_slice(&0u32.to_be_bytes());
        pdb.extend_from_slice(&record0);
        pdb.extend_from_slice(text);
        pdb
    }

    #[test]
    fn reads_mobi6_text_and_builds_an_epub() {
        let text = b"<html><body><h1>Chapter One</h1><p>Hello MOBI world.</p><mbp:pagebreak/><h1>Chapter Two</h1><p>Second chapter text.</p></body></html>";
        let bytes = mobi_fixture(6, 0, text);
        assert!(is_mobi_container(&bytes));
        assert_eq!(kind(&bytes), Some(InputFormat::Mobi));

        let converted = convert_bytes("book.mobi", &bytes, OutputFormat::Text).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("book.txt"));
        let output = String::from_utf8(converted[0].bytes.clone()).unwrap();
        assert!(output.contains("Hello MOBI world."), "{output}");
        assert!(output.contains("Second chapter text."), "{output}");

        let epub = convert_bytes("book.mobi", &bytes, OutputFormat::Epub).unwrap();
        assert_eq!(epub[0].name, PathBuf::from("book.epub"));
        assert!(crate::ebook::is_epub_container(&epub[0].bytes));
        let back = convert_bytes("book.epub", &epub[0].bytes, OutputFormat::Text).unwrap();
        let back = String::from_utf8(back[0].bytes.clone()).unwrap();
        assert!(back.contains("Hello MOBI world."), "{back}");
    }

    #[test]
    fn refuses_drm_and_non_container_mobi_inputs() {
        let drm = mobi_fixture(6, 2, b"<html><body><p>secret</p></body></html>");
        let error = convert_bytes("book.mobi", &drm, OutputFormat::Text).unwrap_err();
        assert!(
            matches!(error, ConvertError::EbookDrm { ref scheme } if scheme == "Mobipocket"),
            "{error}"
        );

        let error = convert_bytes("book.mobi", b"not a book", OutputFormat::Text).unwrap_err();
        assert!(
            matches!(error, ConvertError::EbookCorrupt { .. }),
            "{error}"
        );
    }

    #[test]
    fn classifies_kf8_headers_as_azw3() {
        let kf8 = mobi_fixture(8, 0, b"<html><body><p>kf8</p></body></html>");
        assert_eq!(kind(&kf8), Some(InputFormat::Azw3));
    }

    #[test]
    fn decompresses_palmdoc_literals_and_back_references() {
        let literal = decompress_palmdoc(&[5, b'h', b'e', b'l', b'l', b'o']).unwrap();
        assert_eq!(literal, b"hello");
        let repeated = decompress_palmdoc(&[5, b'a', b'b', b'c', b'd', b'e', 0x80, 0x28]).unwrap();
        assert_eq!(repeated, b"abcdeabc");
    }
}

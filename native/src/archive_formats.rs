// SPDX-License-Identifier: GPL-2.0-or-later

//! Archive containers and compressed streams beyond ZIP, TAR and GZIP.
//!
//! Every reader here is pure Rust and returns the same [`ConvertedFile`] list
//! the ZIP/TAR/RAR/7z readers do, through [`MemberSink`], so the path, size,
//! entry-count and duplicate-name limits are shared by every archive format.
//! The writers build the same entry list into 7z, bzip2-compressed TAR and
//! XZ-compressed TAR containers.

use crate::archive::{
    archive_entry_name, create_tar, extract_tar_entries, MAX_ARCHIVE_BYTES, MAX_ARCHIVE_ENTRY_BYTES,
};
use crate::archive_readers::MemberSink;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::options::ConversionOptions;
use std::collections::HashSet;
use std::io::{Cursor, Read, Write};
use std::path::Path;

/// The memory a single-file LZMA/PPMd decoder may use for its dictionary.
const MAX_DICTIONARY_KIB: u32 = 512 * 1024;

fn decoder_error(format: &'static str, error: impl std::fmt::Display) -> ConvertError {
    ConvertError::ArchiveDecoder {
        format,
        message: error.to_string(),
    }
}

/// Reads a decoder to the end while enforcing a byte budget and turning the
/// decoder's own errors into the typed archive error.
fn read_decoder<R: Read>(
    reader: &mut R,
    limit: u64,
    format: &'static str,
) -> Result<Vec<u8>, ConvertError> {
    let mut data = Vec::new();
    let mut chunk = [0_u8; 64 * 1024];
    loop {
        let read = reader
            .read(&mut chunk)
            .map_err(|error| decoder_error(format, error))?;
        if read == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..read]);
        if data.len() as u64 > limit {
            return Err(ConvertError::ArchiveTooLarge { max: limit });
        }
    }
    Ok(data)
}

fn strip_compressed_name(input_name: &str, suffixes: &[&str]) -> String {
    let file_name = Path::new(input_name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("extracted");
    let lower = file_name.to_ascii_lowercase();
    for suffix in suffixes {
        if lower.ends_with(suffix) && file_name.len() > suffix.len() {
            return file_name[..file_name.len() - suffix.len()].to_owned();
        }
    }
    file_name.to_owned()
}

/// Whether the decompressed bytes look like a TAR archive: either a ustar
/// marker or a valid v7 header checksum.
fn looks_like_tar(bytes: &[u8]) -> bool {
    if bytes.len() < 512 {
        return false;
    }
    if &bytes[257..262] == b"ustar" {
        return true;
    }
    let header = &bytes[..512];
    let Some(stored) = std::str::from_utf8(&header[148..156])
        .ok()
        .and_then(|field| {
            field
                .trim_matches(|c: char| c == '\0' || c == ' ')
                .parse::<u32>()
                .ok()
        })
    else {
        return false;
    };
    let sum: u32 = header
        .iter()
        .enumerate()
        .map(|(index, &byte)| {
            if (148..156).contains(&index) {
                u32::from(b' ')
            } else {
                u32::from(byte)
            }
        })
        .sum();
    sum == stored
}

fn extract_tar_or_single(
    input_name: &str,
    decompressed: Vec<u8>,
    suffixes: &[&str],
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if looks_like_tar(&decompressed) {
        let mut outputs = Vec::new();
        let mut names = HashSet::new();
        let mut total_bytes = 0_u64;
        extract_tar_entries(
            Cursor::new(&decompressed),
            &mut outputs,
            &mut names,
            &mut total_bytes,
        )?;
        if outputs.is_empty() {
            return Err(ConvertError::NoArchiveEntries);
        }
        Ok(outputs)
    } else {
        let name = strip_compressed_name(input_name, suffixes);
        let mut sink = MemberSink::default();
        sink.push(&name, decompressed)?;
        sink.finish()
    }
}

fn single_entry(name: &str, bytes: Vec<u8>) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut sink = MemberSink::default();
    sink.push(name, bytes)?;
    sink.finish()
}

fn is_bzip2(bytes: &[u8]) -> bool {
    bytes.starts_with(b"BZh")
}

fn is_xz(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00])
}

fn is_zstd(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
}

fn is_compress_z(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1F, 0x9D])
}

fn is_ar(bytes: &[u8]) -> bool {
    bytes.starts_with(b"!<arch>\n")
}

fn is_cpio(bytes: &[u8]) -> bool {
    bytes.starts_with(b"070701")
        || bytes.starts_with(b"070702")
        || bytes.starts_with(b"070707")
        || (bytes.len() >= 2
            && (u16::from_le_bytes([bytes[0], bytes[1]]) == 0x71C7
                || u16::from_be_bytes([bytes[0], bytes[1]]) == 0x71C7))
}

fn is_arj(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x60 && bytes[1] == 0xEA
}

fn is_cab(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MSCF")
}

fn is_iso(bytes: &[u8]) -> bool {
    bytes.len() >= 0x8006 && &bytes[0x8001..0x8006] == b"CD001"
}

fn is_chm(bytes: &[u8]) -> bool {
    bytes.starts_with(b"ITSF")
}

fn is_xar(bytes: &[u8]) -> bool {
    bytes.starts_with(b"xar!")
}

fn is_rpm(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xED, 0xAB, 0xEE, 0xDB])
}

fn is_pmd(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x8F, 0xAF, 0xAC, 0x84])
}

fn is_mslz(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x53, 0x5A, 0x44, 0x44, 0x88, 0xF0, 0x27, 0x33, 0x41])
}

fn is_simg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x3A, 0xFF, 0x26, 0xED])
}

fn is_wim(bytes: &[u8]) -> bool {
    crate::wim::is_wim(bytes)
}

fn is_lpimg(bytes: &[u8]) -> bool {
    crate::lpimg::is_lpimg(bytes)
}

fn is_nsis(bytes: &[u8]) -> bool {
    crate::nsis::is_nsis(bytes)
}

/// Whether `bytes` carry the magic of one of the archive formats this module
/// reads. Used by the archive-target path to decide whether an input should be
/// unpacked and re-packed instead of nested whole.
pub(crate) fn is_archive_bytes(bytes: &[u8]) -> bool {
    is_bzip2(bytes)
        || is_xz(bytes)
        || is_zstd(bytes)
        || is_compress_z(bytes)
        || is_ar(bytes)
        || is_arj(bytes)
        || is_cpio(bytes)
        || is_cab(bytes)
        || is_iso(bytes)
        || is_chm(bytes)
        || is_xar(bytes)
        || is_rpm(bytes)
        || is_pmd(bytes)
        || is_mslz(bytes)
        || is_simg(bytes)
        || is_wim(bytes)
        || is_lpimg(bytes)
        || is_nsis(bytes)
        || crate::filesystem_images::is_filesystem_image(bytes)
}

/// Magic-only archive sniffing for inputs whose extension is unknown. Formats
/// whose magic is ambiguous (OLE2/MSI, Java-class/Mub, raw LZMA) are left to
/// their extension.
pub(crate) fn sniff_archive(bytes: &[u8]) -> bool {
    is_archive_bytes(bytes)
}

/// Dispatches the formats this module owns. Returns `None` when the name and
/// bytes do not match any of them, so the caller can report the unsupported
/// extension.
pub(crate) fn extract_known(
    input_name: &str,
    input: &[u8],
) -> Option<Result<Vec<ConvertedFile>, ConvertError>> {
    if let Some(result) = crate::filesystem_images::extract_known(input_name, input) {
        return Some(result);
    }
    let lower = input_name.to_ascii_lowercase();
    if is_bzip2(input)
        || lower.ends_with(".bz2")
        || lower.ends_with(".tbz2")
        || lower.ends_with(".tar.bz2")
    {
        return Some(extract_bzip2(input_name, input));
    }
    if is_xz(input)
        || lower.ends_with(".xz")
        || lower.ends_with(".txz")
        || lower.ends_with(".tar.xz")
    {
        return Some(extract_xz(input_name, input));
    }
    if is_zstd(input)
        || lower.ends_with(".zst")
        || lower.ends_with(".tzst")
        || lower.ends_with(".tar.zst")
    {
        return Some(extract_zstd(input_name, input));
    }
    if is_compress_z(input)
        || lower.ends_with(".z")
        || lower.ends_with(".taz")
        || lower.ends_with(".tar.z")
    {
        return Some(extract_z(input_name, input));
    }
    if is_ar(input) || lower.ends_with(".ar") {
        return Some(extract_ar(input));
    }
    if is_cpio(input) || lower.ends_with(".cpio") {
        return Some(extract_cpio(input));
    }
    if lower.ends_with(".lzh") || lower.ends_with(".lha") {
        return Some(extract_lzh(input));
    }
    if is_cab(input) || lower.ends_with(".cab") {
        return Some(extract_cab(input));
    }
    if is_iso(input) || lower.ends_with(".iso") {
        return Some(extract_iso(input));
    }
    if is_chm(input) || lower.ends_with(".chm") {
        return Some(extract_chm(input));
    }
    if is_arj(input) || lower.ends_with(".arj") {
        return Some(extract_arj(input));
    }
    if is_xar(input) || lower.ends_with(".xar") {
        return Some(extract_xar(input));
    }
    if is_rpm(input) || lower.ends_with(".rpm") {
        return Some(extract_rpm(input));
    }
    if lower.ends_with(".msi") {
        return Some(extract_msi(input));
    }
    if lower.ends_with(".lzma86") {
        return Some(extract_lzma86(input_name, input));
    }
    if lower.ends_with(".lzma") {
        return Some(extract_lzma(input_name, input));
    }
    if lower.ends_with(".b64") {
        return Some(extract_b64(input_name, input));
    }
    if lower.ends_with(".ihex") || lower.ends_with(".hex") {
        return Some(extract_ihex(input_name, input));
    }
    if is_pmd(input) || lower.ends_with(".pmd") {
        return Some(extract_pmd(input_name, input));
    }
    if is_mslz(input) || lower.ends_with(".mslz") {
        return Some(extract_mslz(input_name, input));
    }
    if lower.ends_with(".mub") {
        return Some(extract_mub(input));
    }
    if is_simg(input) || lower.ends_with(".simg") {
        return Some(extract_simg(input_name, input));
    }
    if is_wim(input) || lower.ends_with(".wim") {
        return Some(crate::wim::extract_wim(input));
    }
    if is_lpimg(input) || lower.ends_with(".lpimg") {
        return Some(crate::lpimg::extract_lpimg(input));
    }
    if is_nsis(input) || lower.ends_with(".nsis") {
        return Some(crate::nsis::extract_nsis(input));
    }
    None
}

fn extract_bzip2(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut decoder = bzip2::read::MultiBzDecoder::new(Cursor::new(input));
    let data = read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "bzip2")?;
    extract_tar_or_single(input_name, data, &[".tar.bz2", ".tbz2", ".bz2"])
}

fn extract_xz(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut decoder = lzma_rust2::XzReader::new(Cursor::new(input), true);
    let data = read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "XZ")?;
    extract_tar_or_single(input_name, data, &[".tar.xz", ".txz", ".xz"])
}

fn extract_zstd(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(Cursor::new(input))
        .map_err(|error| decoder_error("Zstandard", error))?;
    let data = read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "Zstandard")?;
    extract_tar_or_single(input_name, data, &[".tar.zst", ".tzst", ".zst"])
}

fn extract_z(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let data =
        lzw_z::decompress_slice(input).map_err(|error| decoder_error("compress (.Z)", error))?;
    if data.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_BYTES,
        });
    }
    extract_tar_or_single(input_name, data, &[".tar.z", ".taz", ".z"])
}

fn extract_ar(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if !is_ar(input) {
        return Err(decoder_error("AR", "missing !<arch> header"));
    }
    let mut position = 8_usize;
    let mut long_names: Option<&[u8]> = None;
    let mut sink = MemberSink::default();
    while position < input.len() {
        if input.len() - position < 60 {
            break;
        }
        let header = &input[position..position + 60];
        if &header[58..60] != b"`\n" {
            return Err(decoder_error("AR", "bad member header"));
        }
        let raw_name =
            std::str::from_utf8(&header[0..16]).map_err(|error| decoder_error("AR", error))?;
        let size = std::str::from_utf8(&header[48..58])
            .map_err(|error| decoder_error("AR", error))?
            .trim()
            .parse::<usize>()
            .map_err(|error| decoder_error("AR", error))?;
        position += 60;
        let mut data_start = position;
        let mut data_len = size;
        let mut name = raw_name.trim_end_matches(' ').to_owned();
        if let Some(rest) = name.strip_prefix("#1/") {
            let name_len = rest
                .trim()
                .parse::<usize>()
                .map_err(|error| decoder_error("AR", error))?;
            if name_len > data_len || data_start + name_len > input.len() {
                return Err(decoder_error("AR", "truncated BSD long name"));
            }
            name = String::from_utf8_lossy(&input[data_start..data_start + name_len])
                .trim_end_matches('\0')
                .trim_end_matches('/')
                .to_owned();
            data_start += name_len;
            data_len -= name_len;
        } else if name == "//" {
            if data_start + data_len > input.len() {
                return Err(decoder_error("AR", "truncated long-name table"));
            }
            long_names = Some(&input[data_start..data_start + data_len]);
            position = data_start + data_len;
            if position % 2 == 1 {
                position += 1;
            }
            continue;
        } else if name == "/" || name == "/SYM64/" || name.is_empty() {
            position = data_start + data_len;
            if position % 2 == 1 {
                position += 1;
            }
            continue;
        } else if let Some(offset) = name
            .strip_prefix('/')
            .and_then(|rest| rest.trim().parse::<usize>().ok())
        {
            let table = long_names.ok_or_else(|| decoder_error("AR", "long name before table"))?;
            if offset >= table.len() {
                return Err(decoder_error("AR", "long-name offset out of range"));
            }
            let end = table[offset..]
                .iter()
                .position(|&byte| byte == b'\n' || byte == 0)
                .map(|index| offset + index)
                .unwrap_or(table.len());
            let mut long = &table[offset..end];
            if long.ends_with(b"/") {
                long = &long[..long.len() - 1];
            }
            name = String::from_utf8_lossy(long).into_owned();
        } else {
            name = name.trim_end_matches('/').to_owned();
        }
        if data_start + data_len > input.len() {
            return Err(decoder_error("AR", "truncated member data"));
        }
        if data_len as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }
        sink.push(&name, input[data_start..data_start + data_len].to_vec())?;
        position = data_start + data_len;
        if position % 2 == 1 {
            position += 1;
        }
    }
    sink.finish()
}

fn parse_ascii_octal(bytes: &[u8], format: &'static str) -> Result<u64, ConvertError> {
    let text = std::str::from_utf8(bytes).map_err(|error| decoder_error(format, error))?;
    let text = text.trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|error| decoder_error(format, error))
}

fn parse_ascii_hex(bytes: &[u8], format: &'static str) -> Result<u64, ConvertError> {
    let text = std::str::from_utf8(bytes).map_err(|error| decoder_error(format, error))?;
    let text = text.trim_matches(|c: char| c == '\0' || c == ' ');
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 16).map_err(|error| decoder_error(format, error))
}

fn cpio_regular(mode: u64) -> bool {
    let kind = mode & 0o170000;
    kind == 0o100000 || kind == 0
}

fn extract_cpio(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut sink = MemberSink::default();
    if input.starts_with(b"070701") || input.starts_with(b"070702") {
        let mut position = 0_usize;
        while position + 110 <= input.len() {
            let header = &input[position..position + 110];
            let mode = parse_ascii_hex(&header[14..22], "CPIO")?;
            let filesize = parse_ascii_hex(&header[54..62], "CPIO")? as usize;
            let namesize = parse_ascii_hex(&header[94..102], "CPIO")? as usize;
            if namesize == 0 {
                return Err(decoder_error("CPIO", "empty entry name"));
            }
            let name_start = position + 110;
            let name_end = name_start
                .checked_add(namesize)
                .filter(|&end| end <= input.len())
                .ok_or_else(|| decoder_error("CPIO", "truncated entry name"))?;
            let raw_name = &input[name_start..name_end];
            let name =
                String::from_utf8_lossy(raw_name.split(|&byte| byte == 0).next().unwrap_or(&[]))
                    .into_owned();
            if name == "TRAILER!!!" {
                break;
            }
            let data_start = (name_end + 3) & !3;
            let data_end = data_start
                .checked_add(filesize)
                .filter(|&end| end <= input.len())
                .ok_or_else(|| decoder_error("CPIO", "truncated entry data"))?;
            if cpio_regular(mode) {
                if filesize as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(ConvertError::ArchiveTooLarge {
                        max: MAX_ARCHIVE_ENTRY_BYTES,
                    });
                }
                sink.push(&name, input[data_start..data_end].to_vec())?;
            }
            position = (data_end + 3) & !3;
        }
    } else if input.starts_with(b"070707") {
        let mut position = 0_usize;
        while position + 76 <= input.len() {
            let header = &input[position..position + 76];
            let mode = parse_ascii_octal(&header[18..24], "CPIO")?;
            let namesize = parse_ascii_octal(&header[59..65], "CPIO")? as usize;
            let filesize = parse_ascii_octal(&header[65..76], "CPIO")? as usize;
            if namesize == 0 {
                return Err(decoder_error("CPIO", "empty entry name"));
            }
            let name_start = position + 76;
            let name_end = name_start
                .checked_add(namesize)
                .filter(|&end| end <= input.len())
                .ok_or_else(|| decoder_error("CPIO", "truncated entry name"))?;
            let raw_name = &input[name_start..name_end];
            let name =
                String::from_utf8_lossy(raw_name.split(|&byte| byte == 0).next().unwrap_or(&[]))
                    .into_owned();
            if name == "TRAILER!!!" {
                break;
            }
            let data_end = name_end
                .checked_add(filesize)
                .filter(|&end| end <= input.len())
                .ok_or_else(|| decoder_error("CPIO", "truncated entry data"))?;
            if cpio_regular(mode) {
                if filesize as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(ConvertError::ArchiveTooLarge {
                        max: MAX_ARCHIVE_ENTRY_BYTES,
                    });
                }
                sink.push(&name, input[name_end..data_end].to_vec())?;
            }
            position = data_end;
        }
    } else if input.len() >= 2
        && (u16::from_le_bytes([input[0], input[1]]) == 0x71C7
            || u16::from_be_bytes([input[0], input[1]]) == 0x71C7)
    {
        let little = u16::from_le_bytes([input[0], input[1]]) == 0x71C7;
        let read_u16 = |bytes: &[u8]| {
            if little {
                u16::from_le_bytes([bytes[0], bytes[1]])
            } else {
                u16::from_be_bytes([bytes[0], bytes[1]])
            }
        };
        let mut position = 0_usize;
        while position + 26 <= input.len() {
            let header = &input[position..position + 26];
            let mode = u64::from(read_u16(&header[6..8]));
            let namesize = read_u16(&header[20..22]) as usize;
            let filesize = if little {
                u32::from_le_bytes(header[22..26].try_into().unwrap())
            } else {
                u32::from_be_bytes(header[22..26].try_into().unwrap())
            } as usize;
            if namesize == 0 {
                return Err(decoder_error("CPIO", "empty entry name"));
            }
            let name_start = position + 26;
            let name_end = name_start
                .checked_add(namesize)
                .filter(|&end| end <= input.len())
                .ok_or_else(|| decoder_error("CPIO", "truncated entry name"))?;
            let raw_name = &input[name_start..name_end];
            let name =
                String::from_utf8_lossy(raw_name.split(|&byte| byte == 0).next().unwrap_or(&[]))
                    .into_owned();
            if name == "TRAILER!!!" {
                break;
            }
            let data_start = (name_end + 1) & !1;
            let data_end = data_start
                .checked_add(filesize)
                .filter(|&end| end <= input.len())
                .ok_or_else(|| decoder_error("CPIO", "truncated entry data"))?;
            if cpio_regular(mode) {
                if filesize as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(ConvertError::ArchiveTooLarge {
                        max: MAX_ARCHIVE_ENTRY_BYTES,
                    });
                }
                sink.push(&name, input[data_start..data_end].to_vec())?;
            }
            position = (data_end + 1) & !1;
        }
    } else {
        return Err(decoder_error("CPIO", "unrecognized CPIO header"));
    }
    sink.finish()
}

fn extract_lzh(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut reader = delharc::LhaDecodeReader::new(Cursor::new(input))
        .map_err(|error| decoder_error("LZH", error))?;
    let mut sink = MemberSink::default();
    loop {
        let is_directory = reader.header().is_directory();
        let supported = reader.is_decoder_supported();
        let name = reader.header().parse_pathname_to_str();
        if !is_directory && !supported {
            return Err(decoder_error("LZH", "unsupported compression method"));
        }
        if !is_directory {
            let data = read_decoder(&mut reader, MAX_ARCHIVE_ENTRY_BYTES, "LZH")?;
            reader
                .crc_check()
                .map_err(|error| decoder_error("LZH", error))?;
            sink.push(&name, data)?;
        }
        if !reader
            .seek_next_file()
            .map_err(|error| decoder_error("LZH", error))?
        {
            break;
        }
    }
    sink.finish()
}

fn extract_cab(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut cabinet =
        cab::Cabinet::new(Cursor::new(input)).map_err(|error| decoder_error("CAB", error))?;
    let mut names = Vec::new();
    for folder in cabinet.folder_entries() {
        for file in folder.file_entries() {
            names.push(file.name().to_owned());
        }
    }
    let mut sink = MemberSink::default();
    for name in names {
        let mut reader = cabinet
            .read_file(&name)
            .map_err(|error| decoder_error("CAB", error))?;
        let data = read_decoder(&mut reader, MAX_ARCHIVE_ENTRY_BYTES, "CAB")?;
        sink.push(&name, data)?;
    }
    sink.finish()
}

struct IsoDevice(Vec<u8>);

impl iso9660_simple::Read for IsoDevice {
    fn read(&mut self, position: usize, buffer: &mut [u8]) -> Option<()> {
        let end = position.checked_add(buffer.len())?;
        let slice = self.0.get(position..end)?;
        buffer.copy_from_slice(slice);
        Some(())
    }
}

fn walk_iso(
    iso: &mut iso9660_simple::ISO9660,
    lba: u32,
    size: u32,
    prefix: &str,
    depth: usize,
    sink: &mut MemberSink,
) -> Result<(), ConvertError> {
    if depth > 64 {
        return Err(decoder_error("ISO", "directory nesting is too deep"));
    }
    let entries: Vec<iso9660_simple::ISODirectoryEntry> = {
        let iter = iso.read_directory_sized(lba as usize, size as usize);
        (&iter).collect()
    };
    for entry in entries {
        if entry.name == "." || entry.name == ".." {
            continue;
        }
        let name = if prefix.is_empty() {
            entry.name.clone()
        } else {
            format!("{prefix}/{}", entry.name)
        };
        if entry.is_folder() {
            walk_iso(
                iso,
                entry.lsb_position(),
                entry.file_size(),
                &name,
                depth + 1,
                sink,
            )?;
        } else {
            let size = entry.file_size() as usize;
            if size as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                return Err(ConvertError::ArchiveTooLarge {
                    max: MAX_ARCHIVE_ENTRY_BYTES,
                });
            }
            let mut data = vec![0_u8; size];
            let mut offset = 0_usize;
            while offset < size {
                let read = iso
                    .read_file(&entry, offset, &mut data[offset..])
                    .ok_or_else(|| decoder_error("ISO", "could not read file extent"))?;
                if read == 0 {
                    break;
                }
                offset += read;
            }
            data.truncate(offset);
            sink.push(&name, data)?;
        }
    }
    Ok(())
}

fn extract_iso(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut iso = iso9660_simple::ISO9660::from_device(IsoDevice(input.to_vec()))
        .ok_or_else(|| decoder_error("ISO", "not an ISO 9660 image"))?;
    let root_lba = iso.root().lba.get();
    let root_size = iso.root().data_length.get();
    let mut sink = MemberSink::default();
    walk_iso(&mut iso, root_lba, root_size, "", 0, &mut sink)?;
    sink.finish()
}

fn extract_chm(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let archive = chm_rs::Chm::from_source(Cursor::new(input))
        .map_err(|error| decoder_error("CHM", error))?;
    let entries: Vec<_> = archive
        .root_entry()
        .children_tree()
        .filter(|entry| !entry.is_dir() && !entry.is_internal())
        .collect();
    let mut sink = MemberSink::default();
    for entry in entries {
        let path = entry.path();
        let name = String::from_utf8_lossy(path.as_bytes())
            .trim_start_matches('/')
            .to_owned();
        if name.is_empty() {
            continue;
        }
        if entry.len() > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }
        let mut reader = archive
            .open_entry(&entry)
            .map_err(|error| decoder_error("CHM", error))?;
        let data = read_decoder(&mut reader, MAX_ARCHIVE_ENTRY_BYTES, "CHM")?;
        sink.push(&name, data)?;
    }
    sink.finish()
}

fn extract_arj(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    use unarj_rs::arj_archive::ArjArchieve;
    use unarj_rs::local_file_header::FileType;

    let mut archive =
        ArjArchieve::new(Cursor::new(input)).map_err(|error| decoder_error("ARJ", error))?;
    let mut sink = MemberSink::default();
    loop {
        let Some(entry) = archive
            .get_next_entry()
            .map_err(|error| decoder_error("ARJ", error))?
        else {
            break;
        };
        if entry.is_garbled() {
            return Err(ConvertError::ArchiveEncrypted);
        }
        if !matches!(entry.file_type, FileType::Binary | FileType::Text7Bit) {
            archive
                .skip(&entry)
                .map_err(|error| decoder_error("ARJ", error))?;
            continue;
        }
        if u64::from(entry.original_size) > MAX_ARCHIVE_ENTRY_BYTES
            || u64::from(entry.compressed_size) > MAX_ARCHIVE_ENTRY_BYTES
        {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }
        let data = archive
            .read(&entry)
            .map_err(|error| decoder_error("ARJ", error))?;
        sink.push(&entry.name, data)?;
    }
    sink.finish()
}

fn extract_xar(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut archive =
        xara::XarArchive::open(Cursor::new(input)).map_err(|error| decoder_error("XAR", error))?;
    let files: Vec<xara::XarFile> = archive
        .files()
        .iter()
        .filter(|file| file.file_type == xara::XarFileType::File && file.data.is_some())
        .cloned()
        .collect();
    let mut sink = MemberSink::default();
    for file in files {
        if file
            .data
            .as_ref()
            .is_some_and(|data| data.size > MAX_ARCHIVE_ENTRY_BYTES)
        {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }
        let bytes = archive
            .read_file(&file)
            .map_err(|error| decoder_error("XAR", error))?;
        let name = file.path.trim_start_matches('/');
        sink.push(name, bytes)?;
    }
    sink.finish()
}

fn rpm_header_end(input: &[u8], offset: usize) -> Result<usize, ConvertError> {
    if input.len() < offset + 16 {
        return Err(decoder_error("RPM", "truncated header"));
    }
    if &input[offset..offset + 4] != b"\x8e\xad\xe8\x01" {
        return Err(decoder_error("RPM", "bad header magic"));
    }
    let nindex = u32::from_be_bytes(input[offset + 8..offset + 12].try_into().unwrap()) as usize;
    let hsize = u32::from_be_bytes(input[offset + 12..offset + 16].try_into().unwrap()) as usize;
    let end = offset
        .checked_add(16)
        .and_then(|value| value.checked_add(nindex.checked_mul(16)?))
        .and_then(|value| value.checked_add(hsize))
        .ok_or_else(|| decoder_error("RPM", "header size overflow"))?;
    if end > input.len() {
        return Err(decoder_error("RPM", "truncated header"));
    }
    Ok(end)
}

fn decompress_rpm_payload(payload: &[u8]) -> Result<Vec<u8>, ConvertError> {
    if payload.starts_with(&[0x1F, 0x8B]) {
        let mut decoder = flate2::read::GzDecoder::new(Cursor::new(payload));
        read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "RPM")
    } else if payload.starts_with(b"BZh") {
        let mut decoder = bzip2::read::MultiBzDecoder::new(Cursor::new(payload));
        read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "RPM")
    } else if is_xz(payload) {
        let mut decoder = lzma_rust2::XzReader::new(Cursor::new(payload), true);
        read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "RPM")
    } else if is_zstd(payload) {
        let mut decoder = ruzstd::decoding::StreamingDecoder::new(Cursor::new(payload))
            .map_err(|error| decoder_error("RPM", error))?;
        read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "RPM")
    } else if payload.starts_with(&[0x5D, 0x00, 0x00]) {
        let mut decoder =
            lzma_rust2::LzmaReader::new_mem_limit(Cursor::new(payload), MAX_DICTIONARY_KIB, None)
                .map_err(|error| decoder_error("RPM", error))?;
        read_decoder(&mut decoder, MAX_ARCHIVE_BYTES, "RPM")
    } else {
        if payload.len() as u64 > MAX_ARCHIVE_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_BYTES,
            });
        }
        Ok(payload.to_vec())
    }
}

fn extract_rpm(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 96 || !is_rpm(input) {
        return Err(decoder_error("RPM", "bad RPM lead"));
    }
    let signature_end = (rpm_header_end(input, 96)? + 7) & !7;
    let main_end = rpm_header_end(input, signature_end)?;
    let payload = decompress_rpm_payload(&input[main_end..])?;
    extract_cpio(&payload)
}

fn extract_msi(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut compound =
        cfb::CompoundFile::open(Cursor::new(input)).map_err(|error| decoder_error("MSI", error))?;
    let streams: Vec<(String, String, u64)> = compound
        .walk()
        .filter(|entry| entry.is_stream())
        .map(|entry| {
            let full = entry.path().to_string_lossy().into_owned();
            let name = full.trim_start_matches('/').to_owned();
            (full, name, entry.len())
        })
        .collect();
    let mut sink = MemberSink::default();
    for (full, name, len) in streams {
        if len > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }
        let mut stream = compound
            .open_stream(&full)
            .map_err(|error| decoder_error("MSI", error))?;
        let data = read_decoder(&mut stream, MAX_ARCHIVE_ENTRY_BYTES, "MSI")?;
        sink.push(&name, data)?;
    }
    sink.finish()
}

fn extract_lzma(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut reader =
        lzma_rust2::LzmaReader::new_mem_limit(Cursor::new(input), MAX_DICTIONARY_KIB, None)
            .map_err(|error| decoder_error("LZMA", error))?;
    let data = read_decoder(&mut reader, MAX_ARCHIVE_ENTRY_BYTES, "LZMA")?;
    let name = strip_compressed_name(input_name, &[".lzma"]);
    single_entry(&name, data)
}

fn extract_lzma86(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 14 {
        return Err(decoder_error("LZMA86", "truncated header"));
    }
    let filter = input[0];
    if filter > 1 {
        return Err(decoder_error("LZMA86", "unknown filter"));
    }
    let props = input[1];
    let dict_size = u32::from_le_bytes(input[2..6].try_into().unwrap());
    let uncomp_size = u64::from_le_bytes(input[6..14].try_into().unwrap());
    let mut reader = lzma_rust2::LzmaReader::new_with_props(
        Cursor::new(&input[14..]),
        uncomp_size,
        props,
        dict_size,
        None,
    )
    .map_err(|error| decoder_error("LZMA86", error))?;
    let data = read_decoder(&mut reader, MAX_ARCHIVE_ENTRY_BYTES, "LZMA86")?;
    let data = if filter == 1 {
        let mut bcj = lzma_rust2::filter::bcj::BcjReader::new_x86(Cursor::new(data), 0);
        read_decoder(&mut bcj, MAX_ARCHIVE_ENTRY_BYTES, "LZMA86")?
    } else {
        data
    };
    let name = strip_compressed_name(input_name, &[".lzma86"]);
    single_entry(&name, data)
}

fn extract_b64(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    use base64::Engine as _;
    let cleaned: Vec<u8> = input
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&cleaned))
        .map_err(|error| decoder_error("Base64", error))?;
    if decoded.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_ENTRY_BYTES,
        });
    }
    let name = strip_compressed_name(input_name, &[".b64"]);
    single_entry(&name, decoded)
}

fn extract_ihex(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let text = std::str::from_utf8(input).map_err(|error| decoder_error("Intel HEX", error))?;
    let mut base = 0_u64;
    let mut chunks: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut max_end = 0_u64;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let hex = line
            .strip_prefix(':')
            .ok_or_else(|| decoder_error("Intel HEX", "line does not start with ':'"))?;
        if hex.len() % 2 != 0 {
            return Err(decoder_error("Intel HEX", "odd number of hex digits"));
        }
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|index| {
                u8::from_str_radix(&hex[index..index + 2], 16)
                    .map_err(|error| decoder_error("Intel HEX", error))
            })
            .collect::<Result<_, _>>()?;
        if bytes.len() < 5 {
            return Err(decoder_error("Intel HEX", "short record"));
        }
        let count = bytes[0] as usize;
        if bytes.len() != count + 5 {
            return Err(decoder_error("Intel HEX", "record length mismatch"));
        }
        let sum = bytes.iter().fold(0_u8, |acc, &byte| acc.wrapping_add(byte));
        if sum != 0 {
            return Err(decoder_error("Intel HEX", "checksum mismatch"));
        }
        let address = u64::from(u16::from_be_bytes([bytes[1], bytes[2]]));
        let record_type = bytes[3];
        let data = &bytes[4..4 + count];
        match record_type {
            0x00 => {
                let start = base + address;
                let end = start + data.len() as u64;
                if end > MAX_ARCHIVE_ENTRY_BYTES {
                    return Err(ConvertError::ArchiveTooLarge {
                        max: MAX_ARCHIVE_ENTRY_BYTES,
                    });
                }
                chunks.push((start, data.to_vec()));
                max_end = max_end.max(end);
            }
            0x01 => break,
            0x02 => {
                if data.len() != 2 {
                    return Err(decoder_error("Intel HEX", "bad segment record"));
                }
                base = u64::from(u16::from_be_bytes([data[0], data[1]])) << 4;
            }
            0x04 => {
                if data.len() != 2 {
                    return Err(decoder_error("Intel HEX", "bad linear-address record"));
                }
                base = u64::from(u16::from_be_bytes([data[0], data[1]])) << 16;
            }
            0x03 | 0x05 => {}
            other => {
                return Err(decoder_error(
                    "Intel HEX",
                    format!("unknown record type {other:#x}"),
                ));
            }
        }
    }
    let mut output = vec![0_u8; max_end as usize];
    for (start, data) in chunks {
        let start = start as usize;
        output[start..start + data.len()].copy_from_slice(&data);
    }
    let name = format!(
        "{}.bin",
        strip_compressed_name(input_name, &[".ihex", ".hex"])
    );
    single_entry(&name, output)
}

fn extract_pmd(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 16 || !is_pmd(input) {
        return Err(decoder_error("PPMd", "bad header"));
    }
    let info = u16::from_le_bytes(input[8..10].try_into().unwrap());
    let order = u32::from(info & 0xF) + 1;
    let mem_mb = u32::from((info >> 4) & 0xFF) + 1;
    let version = u32::from(info >> 12);
    let name_len_raw = u16::from_le_bytes(input[10..12].try_into().unwrap());
    let restore = u32::from(name_len_raw >> 14);
    let name_len = if version >= 8 {
        usize::from(name_len_raw & 0x3FFF)
    } else {
        usize::from(name_len_raw)
    };
    if name_len > 512 || input.len() < 16 + name_len {
        return Err(decoder_error("PPMd", "bad name length"));
    }
    let stored_name = String::from_utf8_lossy(&input[16..16 + name_len]).into_owned();
    let data = &input[16 + name_len..];
    let mem_size = mem_mb
        .checked_mul(1024 * 1024)
        .ok_or_else(|| decoder_error("PPMd", "memory size overflow"))?;
    let output = if version == 7 {
        let mut decoder = ppmd_rust::Ppmd7aDecoder::new(Cursor::new(data), order, mem_size)
            .map_err(|error| decoder_error("PPMd", error))?;
        read_decoder(&mut decoder, MAX_ARCHIVE_ENTRY_BYTES, "PPMd")?
    } else if version == 8 && restore < 2 {
        let restore_method = if restore == 0 {
            ppmd_rust::RestoreMethod::Restart
        } else {
            ppmd_rust::RestoreMethod::CutOff
        };
        let mut decoder =
            ppmd_rust::Ppmd8Decoder::new(Cursor::new(data), order, mem_size, restore_method)
                .map_err(|error| decoder_error("PPMd", error))?;
        read_decoder(&mut decoder, MAX_ARCHIVE_ENTRY_BYTES, "PPMd")?
    } else {
        return Err(decoder_error(
            "PPMd",
            format!("unsupported PPMd version {version}"),
        ));
    };
    let name = if stored_name.is_empty() {
        strip_compressed_name(input_name, &[".pmd"])
    } else {
        stored_name
    };
    single_entry(&name, output)
}

fn extract_mslz(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 14 || !is_mslz(input) {
        return Err(decoder_error("MSLZ", "bad header"));
    }
    let replace_byte = input[9];
    let unpack_size = u32::from_le_bytes(input[10..14].try_into().unwrap()) as usize;
    if unpack_size as u64 > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_ENTRY_BYTES,
        });
    }
    let mut ring = [b' '; 4096];
    let mut output = Vec::with_capacity(unpack_size);
    let mut position = 14_usize;
    let mut dest = 0_usize;
    while dest < unpack_size {
        let control = *input
            .get(position)
            .ok_or_else(|| decoder_error("MSLZ", "truncated stream"))?;
        position += 1;
        let mut mask = u32::from(control) | 0x100;
        while mask > 1 && dest < unpack_size {
            let byte = *input
                .get(position)
                .ok_or_else(|| decoder_error("MSLZ", "truncated stream"))?;
            position += 1;
            if mask & 1 == 1 {
                ring[dest & 0xFFF] = byte;
                output.push(byte);
                dest += 1;
            } else {
                let next = *input
                    .get(position)
                    .ok_or_else(|| decoder_error("MSLZ", "truncated stream"))?;
                position += 1;
                let mut source = ((((u32::from(next) & 0xF0) << 4) | u32::from(byte)) + 16) & 0xFFF;
                let length = usize::from(next & 0x0F) + 3;
                if length > 16 || dest + length > unpack_size {
                    return Err(decoder_error("MSLZ", "invalid match"));
                }
                for _ in 0..length {
                    let value = ring[source as usize & 0xFFF];
                    ring[dest & 0xFFF] = value;
                    output.push(value);
                    source = (source + 1) & 0xFFF;
                    dest += 1;
                }
            }
            mask >>= 1;
        }
    }
    let mut name = strip_compressed_name(input_name, &[".mslz"]);
    if name.ends_with('_') && (0x20..0x80).contains(&replace_byte) {
        name.pop();
        name.push(char::from(replace_byte));
    }
    single_entry(&name, output)
}

fn extract_mub(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 8 {
        return Err(decoder_error("Mub", "truncated header"));
    }
    let (big_endian, count) = if input.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE]) {
        (true, u32::from_be_bytes(input[4..8].try_into().unwrap()))
    } else if input.starts_with(&[0xB9, 0xFA, 0xF1, 0x0E]) {
        (false, u32::from_le_bytes(input[4..8].try_into().unwrap()))
    } else {
        return Err(decoder_error("Mub", "bad signature"));
    };
    let count = count as usize;
    if count == 0 || count > 6 {
        return Err(decoder_error("Mub", "unsupported item count"));
    }
    let header_size = 8 + count * 20;
    if input.len() < header_size {
        return Err(decoder_error("Mub", "truncated item table"));
    }
    let read_u32 = |bytes: &[u8]| {
        if big_endian {
            u32::from_be_bytes(bytes.try_into().unwrap())
        } else {
            u32::from_le_bytes(bytes.try_into().unwrap())
        }
    };
    let mut sink = MemberSink::default();
    let mut used_names = HashSet::new();
    for index in 0..count {
        let record = &input[8 + index * 20..8 + (index + 1) * 20];
        let cpu_type = read_u32(&record[0..4]);
        let subtype = read_u32(&record[4..8]);
        let offset = read_u32(&record[8..12]) as usize;
        let size = read_u32(&record[12..16]) as usize;
        let align = read_u32(&record[16..20]);
        if align > 31
            || offset < header_size
            || (cpu_type & !0x0100_0000) >= 0x100
            || (subtype & !0x8000_0000) >= 0x100
        {
            return Err(decoder_error("Mub", "invalid item record"));
        }
        let end = offset
            .checked_add(size)
            .filter(|&end| end <= input.len())
            .ok_or_else(|| decoder_error("Mub", "item outside archive"))?;
        if size as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }
        let base = match cpu_type {
            7 => "x86".to_owned(),
            12 => "arm".to_owned(),
            14 => "sparc".to_owned(),
            18 => "ppc".to_owned(),
            0x0100_0007 => "x64".to_owned(),
            0x0100_000C => "arm64".to_owned(),
            0x0100_0012 => "ppc64".to_owned(),
            other => {
                let plain = other & !0x0100_0000;
                if other & 0x0100_0000 != 0 {
                    format!("cpu{plain}_64")
                } else {
                    format!("cpu{plain}")
                }
            }
        };
        let mut name = if subtype != 0
            && !((cpu_type == 7 || cpu_type == 0x0100_0007) && (subtype & !0x8000_0000) == 3)
        {
            format!("{base}-{subtype}")
        } else {
            base
        };
        if !used_names.insert(name.clone()) {
            name = format!("{name}-{index}");
            used_names.insert(name.clone());
        }
        sink.push(&name, input[offset..end].to_vec())?;
    }
    sink.finish()
}

fn extract_simg(input_name: &str, input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 28 || !is_simg(input) {
        return Err(decoder_error("Sparse image", "bad header"));
    }
    let major = u16::from_le_bytes(input[4..6].try_into().unwrap());
    if major != 1 {
        return Err(decoder_error("Sparse image", "unsupported major version"));
    }
    let file_header_size = u16::from_le_bytes(input[8..10].try_into().unwrap()) as usize;
    let chunk_header_size = u16::from_le_bytes(input[10..12].try_into().unwrap()) as usize;
    let block_size = u32::from_le_bytes(input[12..16].try_into().unwrap()) as usize;
    let total_blocks = u32::from_le_bytes(input[16..20].try_into().unwrap()) as usize;
    let total_chunks = u32::from_le_bytes(input[20..24].try_into().unwrap()) as usize;
    if file_header_size < 28
        || chunk_header_size < 12
        || block_size == 0
        || !block_size.is_multiple_of(4)
    {
        return Err(decoder_error("Sparse image", "invalid header fields"));
    }
    let output_size = total_blocks
        .checked_mul(block_size)
        .ok_or_else(|| decoder_error("Sparse image", "image size overflow"))?;
    if output_size as u64 > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_ENTRY_BYTES,
        });
    }
    let mut output = Vec::with_capacity(output_size);
    let mut position = file_header_size;
    for _ in 0..total_chunks {
        if position + chunk_header_size > input.len() {
            return Err(decoder_error("Sparse image", "truncated chunk header"));
        }
        let chunk_type = u16::from_le_bytes(input[position..position + 2].try_into().unwrap());
        let chunk_blocks =
            u32::from_le_bytes(input[position + 4..position + 8].try_into().unwrap()) as usize;
        let total_size =
            u32::from_le_bytes(input[position + 8..position + 12].try_into().unwrap()) as usize;
        if total_size < chunk_header_size || position + total_size > input.len() {
            return Err(decoder_error("Sparse image", "truncated chunk"));
        }
        let data = &input[position + chunk_header_size..position + total_size];
        let bytes = chunk_blocks
            .checked_mul(block_size)
            .ok_or_else(|| decoder_error("Sparse image", "chunk size overflow"))?;
        match chunk_type {
            0xCAC1 => {
                if data.len() < bytes {
                    return Err(decoder_error("Sparse image", "truncated raw chunk"));
                }
                output.extend_from_slice(&data[..bytes]);
            }
            0xCAC2 => {
                if data.len() < 4 {
                    return Err(decoder_error("Sparse image", "truncated fill chunk"));
                }
                let pattern = &data[..4];
                for index in 0..bytes {
                    output.push(pattern[index % 4]);
                }
            }
            0xCAC3 => output.resize(output.len() + bytes, 0),
            0xCAC4 => {}
            other => {
                return Err(decoder_error(
                    "Sparse image",
                    format!("unknown chunk type {other:#x}"),
                ));
            }
        }
        if output.len() > output_size {
            return Err(decoder_error("Sparse image", "chunks exceed image size"));
        }
        position += total_size;
    }
    output.resize(output_size, 0);
    let name = format!("{}.img", strip_compressed_name(input_name, &[".simg"]));
    single_entry(&name, output)
}

/// Writes a bzip2 stream at the requested level (1-9).
pub(crate) fn bzip2_bytes(input: &[u8], compression: Option<u8>) -> Result<Vec<u8>, ConvertError> {
    let level = compression
        .unwrap_or(ConversionOptions::DEFAULT_COMPRESSION_LEVEL)
        .clamp(1, 9);
    let mut encoder =
        bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::new(u32::from(level)));
    encoder.write_all(input)?;
    Ok(encoder.finish()?)
}

/// Writes an XZ stream at the requested level (0-9).
pub(crate) fn xz_bytes(input: &[u8], compression: Option<u8>) -> Result<Vec<u8>, ConvertError> {
    let level = compression
        .unwrap_or(ConversionOptions::DEFAULT_COMPRESSION_LEVEL)
        .min(9);
    let options = lzma_rust2::XzOptions::with_preset(u32::from(level));
    let mut encoder = lzma_rust2::XzWriter::new(Vec::new(), options)
        .map_err(|error| decoder_error("XZ", error))?;
    encoder.write_all(input)?;
    encoder.finish().map_err(|error| decoder_error("XZ", error))
}

fn lzh_crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xA001
            } else {
                crc >> 1
            };
        }
    }
    crc
}

pub(crate) fn create_lzh(
    entries: &[(std::path::PathBuf, Vec<u8>)],
) -> Result<Vec<u8>, ConvertError> {
    let mut output = Vec::new();
    for (path, data) in entries {
        let mut name = archive_entry_name(path);
        if name.is_empty() {
            name = "file".to_owned();
        }
        while name.len() > 233 {
            name.pop();
        }
        let name_bytes = name.as_bytes();
        let compressed_size = u32::try_from(data.len())
            .map_err(|_| decoder_error("LZH", "entry is too large for an LZH archive"))?;
        let header_size = 22 + name_bytes.len();
        let mut header = Vec::with_capacity(2 + header_size);
        header.push(header_size as u8);
        header.push(0);
        header.extend_from_slice(b"-lh0-");
        header.extend_from_slice(&compressed_size.to_le_bytes());
        header.extend_from_slice(&compressed_size.to_le_bytes());
        header.extend_from_slice(&0u16.to_le_bytes());
        header.extend_from_slice(&33u16.to_le_bytes());
        header.push(0x20);
        header.push(0);
        header.push(name_bytes.len() as u8);
        header.extend_from_slice(name_bytes);
        header.extend_from_slice(&lzh_crc16(data).to_le_bytes());
        let checksum = header[2..]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        header[1] = checksum;
        output.extend_from_slice(&header);
        output.extend_from_slice(data);
    }
    output.push(0);
    Ok(output)
}

pub(crate) fn create_tar_bz2(
    entries: &[(std::path::PathBuf, Vec<u8>)],
    compression: Option<u8>,
) -> Result<Vec<u8>, ConvertError> {
    let tar = create_tar(entries, false, None)?;
    bzip2_bytes(&tar, compression)
}

pub(crate) fn create_tar_xz(
    entries: &[(std::path::PathBuf, Vec<u8>)],
    compression: Option<u8>,
) -> Result<Vec<u8>, ConvertError> {
    let tar = create_tar(entries, false, None)?;
    xz_bytes(&tar, compression)
}

pub(crate) fn create_seven_zip(
    entries: &[(std::path::PathBuf, Vec<u8>)],
    compression: Option<u8>,
) -> Result<Vec<u8>, ConvertError> {
    let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new()))
        .map_err(|error| decoder_error("7z", error))?;
    let level = u32::from(
        compression
            .unwrap_or(ConversionOptions::DEFAULT_COMPRESSION_LEVEL)
            .min(9),
    );
    let options = sevenz_rust2::encoder_options::Lzma2Options::from_level(level);
    writer.set_content_methods(vec![options.into()]);
    for (name, bytes) in entries {
        let name = archive_entry_name(name);
        let entry = sevenz_rust2::ArchiveEntry::new_file(&name);
        writer
            .push_archive_entry(entry, Some(Cursor::new(bytes.as_slice())))
            .map_err(|error| decoder_error("7z", error))?;
    }
    let cursor = writer
        .finish()
        .map_err(|error| decoder_error("7z", error))?;
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::extract_archive;
    use crate::convert::{convert_batch, convert_bytes};
    use crate::format::OutputFormat;
    use std::io::{Cursor, Read, Write};
    use std::path::PathBuf;

    const HELLO: &[u8] = b"hello from convert2it\n";
    const NOTE: &[u8] = b"nested note\n";
    const BCJ_DATA: &[u8] = b"\x55\x48\x89\xe5\xe8\x10\x00\x00\x00\x90\x90\x90\x90\x90\x90\x90\x90\x90\x90\x90\x90\x5d\xc3hello from convert2it\n";

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(name),
        )
        .unwrap()
    }

    fn names_and_bytes(files: &[ConvertedFile]) -> Vec<(String, Vec<u8>)> {
        files
            .iter()
            .map(|file| (archive_entry_name(&file.name), file.bytes.clone()))
            .collect()
    }

    fn assert_two_entries(files: &[ConvertedFile]) {
        assert_eq!(
            names_and_bytes(files),
            vec![
                ("hello.txt".to_owned(), HELLO.to_vec()),
                ("nested/note.txt".to_owned(), NOTE.to_vec()),
            ]
        );
    }

    #[test]
    fn extracts_compressed_tar_streams() {
        for name in [
            "sample.tar.bz2",
            "sample.tar.xz",
            "sample.tar.zst",
            "sample.tar.Z",
        ] {
            let files = extract_archive(name, &fixture(name)).unwrap();
            assert_two_entries(&files);
        }
    }

    #[test]
    fn extracts_single_compressed_streams() {
        let files = extract_archive("sample-abc.txt.zst", &fixture("sample-abc.txt.zst")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![(
                "sample-abc.txt".to_owned(),
                b"abcdefghijklmnopqrstuvwxyz".to_vec()
            )]
        );

        let files = extract_archive("sample.lzma", &fixture("sample.lzma")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![("sample".to_owned(), HELLO.to_vec())]
        );

        let files = extract_archive("sample.lzma86", &fixture("sample.lzma86")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![("sample".to_owned(), HELLO.to_vec())]
        );

        let files = extract_archive("sample-bcj.lzma86", &fixture("sample-bcj.lzma86")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![("sample-bcj".to_owned(), BCJ_DATA.to_vec())]
        );

        let files = extract_archive("sample.b64", &fixture("sample.b64")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![("sample".to_owned(), HELLO.to_vec())]
        );
    }

    #[test]
    fn extracts_mslz_and_restores_the_missing_name_character() {
        let files = extract_archive("sample.mslz", &fixture("sample.mslz")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![("sample".to_owned(), HELLO.to_vec())]
        );

        let files = extract_archive("HELLO.TX_", &fixture("sample.mslz")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![("HELLO.TXT".to_owned(), HELLO.to_vec())]
        );
    }

    #[test]
    fn extracts_intel_hex_with_gaps_and_extended_addresses() {
        let files = extract_archive("sample.ihex", &fixture("sample.ihex")).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, PathBuf::from("sample.bin"));
        assert_eq!(files[0].bytes.len(), 0x1003c);
        assert_eq!(&files[0].bytes[0x10010..0x10010 + HELLO.len()], HELLO);
        assert_eq!(&files[0].bytes[0x10030..0x10030 + NOTE.len()], NOTE);
        assert!(files[0].bytes[..0x10010].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn extracts_ar_and_cpio_archives() {
        let files = extract_archive("sample.ar", &fixture("sample.ar")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![
                ("hello.txt".to_owned(), HELLO.to_vec()),
                ("note.txt".to_owned(), NOTE.to_vec()),
            ]
        );

        let files = extract_archive("sample.cpio", &fixture("sample.cpio")).unwrap();
        assert_two_entries(&files);
    }

    #[test]
    fn extracts_lzh_and_arj_archives() {
        let files = extract_archive("sample.lzh", &fixture("sample.lzh")).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, PathBuf::from("GPL-2"));
        assert_eq!(files[0].bytes.len(), 18092);
        assert!(files[0]
            .bytes
            .windows(b"GNU GENERAL PUBLIC LICENSE".len())
            .any(|window| window == b"GNU GENERAL PUBLIC LICENSE"));

        for name in ["sample.arj", "sample-stored.arj"] {
            let files = extract_archive(name, &fixture(name)).unwrap();
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].name, PathBuf::from("LICENSE"));
            assert_eq!(files[0].bytes.len(), 11357);
            assert!(files[0]
                .bytes
                .windows(b"Apache License".len())
                .any(|window| window == b"Apache License"));
        }
    }

    #[test]
    fn extracts_iso_and_chm_archives() {
        let files = extract_archive("sample.iso", &fixture("sample.iso")).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![
                ("HELLO.TXT".to_owned(), HELLO.to_vec()),
                ("NESTED/NOTE.TXT".to_owned(), NOTE.to_vec()),
            ]
        );

        let files = extract_archive("sample.chm", &fixture("sample.chm")).unwrap();
        assert_two_entries(&files);
    }

    #[test]
    fn extracts_xar_and_rpm_archives() {
        let files = extract_archive("sample.xar", &fixture("sample.xar")).unwrap();
        assert_two_entries(&files);

        let files = extract_archive("sample.rpm", &fixture("sample.rpm")).unwrap();
        assert_eq!(files.len(), 6);
        let by_name: std::collections::HashMap<String, Vec<u8>> =
            names_and_bytes(&files).into_iter().collect();
        assert_eq!(
            by_name
                .get("etc/rpm-basic/example_config.toml")
                .unwrap()
                .as_slice(),
            b"[check]\ndate = true\ntime = true"
        );
        assert_eq!(
            by_name
                .get("usr/share/doc/rpm-basic/README")
                .unwrap()
                .as_slice(),
            b"No more half measures, Walter.\n"
        );
        assert_eq!(
            by_name
                .get("usr/lib/rpm-basic/module/__init__.py")
                .unwrap()
                .as_slice(),
            b""
        );
    }

    #[test]
    fn extracts_mub_and_sparse_images() {
        for name in ["sample.mub", "sample-le.mub"] {
            let files = extract_archive(name, &fixture(name)).unwrap();
            assert_eq!(
                names_and_bytes(&files),
                vec![
                    ("x86".to_owned(), HELLO.to_vec()),
                    ("arm".to_owned(), NOTE.to_vec()),
                ]
            );
        }

        let files = extract_archive("sample.simg", &fixture("sample.simg")).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, PathBuf::from("sample.img"));
        assert_eq!(files[0].bytes.len(), 4 * 4096);
        assert_eq!(&files[0].bytes[..HELLO.len()], HELLO);
        assert!(files[0].bytes[HELLO.len()..4096].iter().all(|&b| b == 0));
        assert!(files[0].bytes[4096..8192]
            .chunks(4)
            .all(|chunk| chunk == &[0x44, 0x33, 0x22, 0x11][..]));
        assert!(files[0].bytes[8192..12288].iter().all(|&b| b == 0));
        assert_eq!(&files[0].bytes[12288..12288 + NOTE.len()], NOTE);
    }

    #[test]
    fn extracts_cab_archives() {
        let mut builder = cab::CabinetBuilder::new();
        {
            let folder = builder.add_folder(cab::CompressionType::MsZip);
            folder.add_file("hello.txt");
            folder.add_file("note.txt");
        }
        let mut writer = builder.build(Cursor::new(Vec::new())).unwrap();
        while let Some(mut file) = writer.next_file().unwrap() {
            let data = if file.file_name() == "hello.txt" {
                HELLO
            } else {
                NOTE
            };
            file.write_all(data).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        let files = extract_archive("sample.cab", &bytes).unwrap();
        assert_eq!(
            names_and_bytes(&files),
            vec![
                ("hello.txt".to_owned(), HELLO.to_vec()),
                ("note.txt".to_owned(), NOTE.to_vec()),
            ]
        );
    }

    #[test]
    fn extracts_msi_compound_files() {
        let mut compound = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        compound.create_storage("/nested").unwrap();
        compound
            .create_stream("/hello.txt")
            .unwrap()
            .write_all(HELLO)
            .unwrap();
        compound
            .create_stream("/nested/note.txt")
            .unwrap()
            .write_all(NOTE)
            .unwrap();
        compound.flush().unwrap();
        let bytes = compound.into_inner().into_inner();
        let files = extract_archive("sample.msi", &bytes).unwrap();
        let mut entries = names_and_bytes(&files);
        entries.sort();
        assert_eq!(
            entries,
            vec![
                ("hello.txt".to_owned(), HELLO.to_vec()),
                ("nested/note.txt".to_owned(), NOTE.to_vec()),
            ]
        );
    }

    fn pmd_v7(name: &str, data: &[u8]) -> Vec<u8> {
        let mut encoder = ppmd_rust::Ppmd7aEncoder::new(Vec::new(), 4, 1 << 20).unwrap();
        encoder.write_all(data).unwrap();
        let compressed = encoder.finish(true).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&[0x8F, 0xAF, 0xAC, 0x84]);
        out.extend_from_slice(&0_u32.to_le_bytes());
        let info: u16 = (7 << 12) | (4 - 1);
        out.extend_from_slice(&info.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&compressed);
        out
    }

    fn pmd_v8(name: &str, data: &[u8]) -> Vec<u8> {
        let mut encoder =
            ppmd_rust::Ppmd8Encoder::new(Vec::new(), 4, 1 << 20, ppmd_rust::RestoreMethod::Restart)
                .unwrap();
        encoder.write_all(data).unwrap();
        let compressed = encoder.finish(true).unwrap();
        let mut out = Vec::new();
        out.extend_from_slice(&[0x8F, 0xAF, 0xAC, 0x84]);
        out.extend_from_slice(&0_u32.to_le_bytes());
        let info: u16 = (8 << 12) | (4 - 1);
        out.extend_from_slice(&info.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&compressed);
        out
    }

    #[test]
    fn extracts_ppmd_archives() {
        for bytes in [pmd_v7("hello.txt", HELLO), pmd_v8("hello.txt", HELLO)] {
            let files = extract_archive("sample.pmd", &bytes).unwrap();
            assert_eq!(
                names_and_bytes(&files),
                vec![("hello.txt".to_owned(), HELLO.to_vec())]
            );
        }
    }

    #[test]
    fn writes_seven_zip_bzip2_and_xz_archives() {
        let entries = vec![
            (PathBuf::from("hello.txt"), HELLO.to_vec()),
            (PathBuf::from("nested/note.txt"), NOTE.to_vec()),
        ];

        let seven = create_seven_zip(&entries, Some(5)).unwrap();
        assert!(seven.starts_with(b"7z\xBC\xAF\x27\x1C"));
        assert_two_entries(&extract_archive("out.7z", &seven).unwrap());

        let bz2 = create_tar_bz2(&entries, Some(5)).unwrap();
        assert!(bz2.starts_with(b"BZh"));
        assert_two_entries(&extract_archive("out.bz2", &bz2).unwrap());

        let xz = create_tar_xz(&entries, Some(5)).unwrap();
        assert!(xz.starts_with(&[0xFD, 0x37, 0x7A, 0x58, 0x5A, 0x00]));
        assert_two_entries(&extract_archive("out.xz", &xz).unwrap());
    }

    #[test]
    fn converts_single_and_batch_inputs_to_new_archive_targets() {
        for (target, extension) in [
            (OutputFormat::SevenZip, "7z"),
            (OutputFormat::Bz2, "bz2"),
            (OutputFormat::Xz, "xz"),
        ] {
            let converted = convert_bytes("note.txt", b"hello", target).unwrap();
            assert_eq!(converted.len(), 1);
            assert_eq!(
                converted[0].name,
                PathBuf::from(format!("note.{extension}"))
            );
            let files = extract_archive(&format!("note.{extension}"), &converted[0].bytes).unwrap();
            assert_eq!(
                names_and_bytes(&files),
                vec![("note.txt".to_owned(), b"hello".to_vec())]
            );

            let inputs = vec![
                (PathBuf::from("one.txt"), b"one".to_vec()),
                (PathBuf::from("two.txt"), b"two".to_vec()),
            ];
            let batch = convert_batch(&inputs, target).unwrap();
            assert_eq!(batch.len(), 1);
            assert_eq!(
                batch[0].name,
                PathBuf::from(format!("converted.{extension}"))
            );
            let files =
                extract_archive(&format!("converted.{extension}"), &batch[0].bytes).unwrap();
            assert_eq!(
                names_and_bytes(&files),
                vec![
                    ("one.txt".to_owned(), b"one".to_vec()),
                    ("two.txt".to_owned(), b"two".to_vec()),
                ]
            );
        }
    }

    #[test]
    fn rejects_malformed_new_archive_inputs() {
        for name in [
            "bad.bz2",
            "bad.tar.bz2",
            "bad.xz",
            "bad.tar.xz",
            "bad.zst",
            "bad.tar.zst",
            "bad.z",
            "bad.tar.Z",
            "bad.ar",
            "bad.cpio",
            "bad.lzh",
            "bad.cab",
            "bad.iso",
            "bad.chm",
            "bad.arj",
            "bad.xar",
            "bad.rpm",
            "bad.msi",
            "bad.lzma",
            "bad.lzma86",
            "bad.ihex",
            "bad.pmd",
            "bad.mslz",
            "bad.mub",
            "bad.simg",
        ] {
            let result = extract_archive(name, b"not a valid archive");
            assert!(
                matches!(result, Err(ConvertError::ArchiveDecoder { .. })),
                "{name}: {result:?}"
            );
        }
        assert!(matches!(
            extract_archive("bad.b64", b"!!!"),
            Err(ConvertError::ArchiveDecoder { .. })
        ));
    }

    #[test]
    fn rejects_unsafe_cpio_paths() {
        let mut cpio = Vec::new();
        let name = b"../evil.txt\0";
        cpio.extend_from_slice(b"070701");
        for field in [
            1_u32,
            0o100644,
            0,
            0,
            1,
            0,
            3,
            0,
            0,
            0,
            0,
            name.len() as u32,
            0,
        ] {
            cpio.extend_from_slice(format!("{field:08X}").as_bytes());
        }
        cpio.extend_from_slice(name);
        while cpio.len() % 4 != 0 {
            cpio.push(0);
        }
        cpio.extend_from_slice(b"bad");
        while cpio.len() % 4 != 0 {
            cpio.push(0);
        }
        let trailer = b"TRAILER!!!\0";
        cpio.extend_from_slice(b"070701");
        for field in [0_u32, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, trailer.len() as u32, 0] {
            cpio.extend_from_slice(format!("{field:08X}").as_bytes());
        }
        cpio.extend_from_slice(trailer);
        while cpio.len() % 4 != 0 {
            cpio.push(0);
        }
        assert!(matches!(
            extract_archive("evil.cpio", &cpio),
            Err(ConvertError::UnsafeArchivePath(_))
        ));
    }

    #[test]
    fn sniffs_new_archive_magics() {
        for name in [
            "sample.tar.bz2",
            "sample.tar.xz",
            "sample.tar.zst",
            "sample.tar.Z",
            "sample.ar",
            "sample.cpio",
            "sample.iso",
            "sample.chm",
            "sample.xar",
            "sample.rpm",
            "sample.mslz",
            "sample.simg",
            "sample.nsis",
        ] {
            let bytes = fixture(name);
            assert!(is_archive_bytes(&bytes), "{name}");
            assert!(sniff_archive(&bytes), "{name}");
        }
        assert!(!is_archive_bytes(b"plain text"));
        assert!(!sniff_archive(b"plain text"));
    }

    #[test]
    fn enforces_the_entry_byte_limit() {
        let mut decoder = Cursor::new(b"0123456789".as_slice());
        let error = read_decoder(&mut decoder, 4, "test").unwrap_err();
        assert!(matches!(error, ConvertError::ArchiveTooLarge { max: 4 }));
    }

    #[test]
    fn reads_tar_like_bytes_only_when_they_look_like_tar() {
        assert!(!looks_like_tar(b"short"));
        let mut header = vec![0_u8; 512];
        header[257..262].copy_from_slice(b"ustar");
        assert!(looks_like_tar(&header));
    }

    #[test]
    fn strips_known_compressed_suffixes() {
        assert_eq!(
            strip_compressed_name("dir/file.tar.bz2", &[".tar.bz2", ".bz2"]),
            "file"
        );
        assert_eq!(strip_compressed_name("file.bz2", &[".bz2"]), "file");
        assert_eq!(strip_compressed_name(".bz2", &[".bz2"]), ".bz2");
    }

    #[test]
    fn parses_ascii_octal_and_hex_fields() {
        assert_eq!(parse_ascii_octal(b"000644\0 ", "test").unwrap(), 0o644);
        assert_eq!(parse_ascii_hex(b"0000000A", "test").unwrap(), 10);
        assert_eq!(parse_ascii_octal(b"    ", "test").unwrap(), 0);
        assert_eq!(parse_ascii_hex(b"", "test").unwrap(), 0);
        assert!(parse_ascii_octal(b"9", "test").is_err());
        assert!(parse_ascii_hex(b"G", "test").is_err());
    }

    #[test]
    fn identifies_regular_cpio_modes() {
        assert!(cpio_regular(0o100644));
        assert!(cpio_regular(0));
        assert!(!cpio_regular(0o040755));
        assert!(!cpio_regular(0o120777));
    }

    #[test]
    fn reads_single_entry_through_the_sink() {
        let files = single_entry("note.txt", b"hello".to_vec()).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, PathBuf::from("note.txt"));
        assert_eq!(files[0].bytes, b"hello");
    }

    #[test]
    fn rejects_empty_single_entry_sinks() {
        let sink = MemberSink::default();
        assert!(matches!(sink.finish(), Err(ConvertError::NoArchiveEntries)));
    }

    #[test]
    fn reads_reader_errors_from_a_failing_source() {
        struct Failing;
        impl Read for Failing {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("boom"))
            }
        }
        let mut failing = Failing;
        let error = read_decoder(&mut failing, 10, "test").unwrap_err();
        assert!(matches!(error, ConvertError::ArchiveDecoder { .. }));
    }
}

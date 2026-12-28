// SPDX-License-Identifier: GPL-2.0-or-later

//! Minecraft Bedrock `.brarchive` containers.
//!
//! The format is a small uncompressed archive: an 8-byte magic, a little-endian
//! entry count, four reserved bytes, then one fixed 256-byte entry per file
//! (a length byte, a 247-byte padded name, a relative data offset and a data
//! size), followed by the concatenated file bytes. The relative offset is the
//! sum of the sizes of the files before it, so the absolute offset is that
//! value plus the header and entry table. The website's `brarchive` handler
//! documents the layout; this module reads and writes the same bytes.

use crate::archive::{
    push_archive_entry, MAX_ARCHIVE_BYTES, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_ENTRY_BYTES,
};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use std::collections::HashSet;
use std::path::PathBuf;

const MAGIC: [u8; 8] = [0x7d, 0x27, 0x25, 0xb1, 0xa0, 0x52, 0x70, 0x26];
const HEADER_SIZE: usize = 16;
const ENTRY_SIZE: usize = 1 + 247 + 4 + 4;
const NAME_BYTES: usize = 247;

pub(crate) fn is_brarchive(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER_SIZE && bytes[..8] == MAGIC
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|field| u32::from_le_bytes([field[0], field[1], field[2], field[3]]))
}

fn brarchive_error(message: impl Into<String>) -> ConvertError {
    ConvertError::ArchiveDecoder {
        format: "BRARCHIVE",
        message: message.into(),
    }
}

/// Extracts every entry, applying the same path and size checks as the other
/// archive readers.
pub(crate) fn extract(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if !is_brarchive(input) {
        return Err(brarchive_error(
            "the file does not start with the BRARCHIVE magic",
        ));
    }
    let count = read_u32_le(input, 8)
        .ok_or_else(|| brarchive_error("the entry count is missing"))? as usize;
    if count > MAX_ARCHIVE_ENTRIES {
        return Err(ConvertError::ArchiveTooManyEntries {
            count,
            max: MAX_ARCHIVE_ENTRIES,
        });
    }
    let table_end = HEADER_SIZE
        .checked_add(count.saturating_mul(ENTRY_SIZE))
        .ok_or_else(|| brarchive_error("the entry table overflows"))?;
    if table_end > input.len() {
        return Err(brarchive_error("the entry table is truncated"));
    }
    let mut outputs = Vec::with_capacity(count);
    let mut names = HashSet::new();
    let mut total_bytes = 0_u64;
    for index in 0..count {
        let entry = HEADER_SIZE + index * ENTRY_SIZE;
        let name_length = usize::from(input[entry]);
        if name_length > NAME_BYTES {
            return Err(brarchive_error("an entry name is longer than 247 bytes"));
        }
        let name = String::from_utf8_lossy(&input[entry + 1..entry + 1 + name_length]).into_owned();
        let relative = read_u32_le(input, entry + 1 + NAME_BYTES)
            .ok_or_else(|| brarchive_error("an entry offset is truncated"))?
            as usize;
        let size = read_u32_le(input, entry + 1 + NAME_BYTES + 4)
            .ok_or_else(|| brarchive_error("an entry size is truncated"))?
            as usize;
        if size as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_BYTES,
            });
        }
        let start = table_end
            .checked_add(relative)
            .ok_or_else(|| brarchive_error("an entry offset overflows"))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| brarchive_error("an entry size overflows"))?;
        let data = input
            .get(start..end)
            .ok_or_else(|| brarchive_error("an entry's data is truncated"))?;
        if data.is_empty() {
            continue;
        }
        push_archive_entry(
            &mut outputs,
            &mut names,
            &mut total_bytes,
            &name,
            data.to_vec(),
        )?;
    }
    if outputs.is_empty() {
        return Err(ConvertError::NoArchiveEntries);
    }
    Ok(outputs)
}

/// Packs entries into a BRARCHIVE container. Names are truncated to the 247
/// bytes the fixed entry record holds.
pub(crate) fn pack(entries: &[(PathBuf, Vec<u8>)]) -> Result<Vec<u8>, ConvertError> {
    if entries.len() > MAX_ARCHIVE_ENTRIES {
        return Err(ConvertError::ArchiveTooManyEntries {
            count: entries.len(),
            max: MAX_ARCHIVE_ENTRIES,
        });
    }
    let total: u64 = entries
        .iter()
        .map(|(_, bytes)| bytes.len() as u64)
        .sum::<u64>();
    if total > MAX_ARCHIVE_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_BYTES,
        });
    }
    let mut out = Vec::with_capacity(HEADER_SIZE + entries.len() * ENTRY_SIZE + total as usize);
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0x01, 0x00, 0x00, 0x00]);
    let mut relative_offset = 0_u32;
    for (name, bytes) in entries {
        let name = name.to_string_lossy().replace('\\', "/");
        let mut name_bytes = name.as_bytes();
        if name_bytes.len() > NAME_BYTES {
            let mut end = NAME_BYTES;
            while end > 0 && !name.is_char_boundary(end) {
                end -= 1;
            }
            name_bytes = &name_bytes[..end];
        }
        out.push(name_bytes.len() as u8);
        out.extend_from_slice(name_bytes);
        out.resize(out.len() + (NAME_BYTES - name_bytes.len()), 0);
        out.extend_from_slice(&relative_offset.to_le_bytes());
        out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        relative_offset = relative_offset.saturating_add(bytes.len() as u32);
    }
    for (_, bytes) in entries {
        out.extend_from_slice(bytes);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;

    #[test]
    fn packs_and_extracts_entries() {
        let entries = vec![
            (PathBuf::from("folder/one.txt"), b"one".to_vec()),
            (PathBuf::from("two.bin"), vec![0, 1, 2, 3]),
        ];
        let bytes = pack(&entries).unwrap();
        assert!(is_brarchive(&bytes));
        let extracted = extract(&bytes).unwrap();
        assert_eq!(extracted.len(), 2);
        assert_eq!(extracted[0].name, PathBuf::from("folder/one.txt"));
        assert_eq!(extracted[0].bytes, b"one");
        assert_eq!(extracted[1].name, PathBuf::from("two.bin"));
        assert_eq!(extracted[1].bytes, vec![0, 1, 2, 3]);
    }

    #[test]
    fn converts_text_to_brarchive_and_back_to_zip() {
        let archive = convert_bytes("note.txt", b"hello", OutputFormat::Brarchive).unwrap();
        assert_eq!(archive[0].name, PathBuf::from("note.brarchive"));
        assert!(is_brarchive(&archive[0].bytes));
        let zip = convert_bytes("note.brarchive", &archive[0].bytes, OutputFormat::Zip).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&zip[0].bytes)).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut zip.by_name("note.txt").unwrap(), &mut text).unwrap();
        assert_eq!(text, "hello");
    }
}

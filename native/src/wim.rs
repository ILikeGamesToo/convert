// SPDX-License-Identifier: GPL-2.0-or-later

//! Windows Imaging Format (`.wim`) archives.
//!
//! The site's `sevenZip` handler reads and writes WIM images with 7-Zip, which
//! only stores entries uncompressed when writing. This module reads WIM images
//! in pure Rust through `wim-format` — including XPRESS, LZX and LZMS
//! compressed resources and solid streams — and writes the same single-image,
//! uncompressed WIM: the header, lookup table, XML data, metadata tree and file
//! blobs are all built in memory, with no external tool. File names keep their
//! relative paths as a directory tree under the image root, and an empty file
//! uses the format's zero hash.
//!
//! Reading extracts the files of image 1, matching 7-Zip's default image
//! selection. Alternate data streams and reparse points are skipped; encrypted
//! files are reported as unsupported.

use crate::archive::{MAX_ARCHIVE_BYTES, MAX_ARCHIVE_ENTRIES, MAX_ARCHIVE_ENTRY_BYTES};
use crate::archive_readers::MemberSink;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use wim_format::archive::Archive;
use wim_format::image_build::{ImageBuilder, NewImage};
use wim_format::metadata::{Metadata, StreamType};
use wim_format::metadata_write::{OwnedDentry, OwnedMetadata};
use wim_format::repack::WriteOptions;
use wim_format::Compression;

fn wim_error(error: impl std::fmt::Display) -> ConvertError {
    ConvertError::ArchiveDecoder {
        format: "WIM",
        message: error.to_string(),
    }
}

/// Whether the bytes begin with the WIM signature.
pub(crate) fn is_wim(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MSWIM\0\0\0")
}

fn metadata_name(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let mut name = String::from_utf16_lossy(&units);
    while name.ends_with('\0') {
        name.pop();
    }
    name
}

/// Extracts the files of the first image in a WIM archive into the standard
/// member list, enforcing the shared archive entry and byte budgets.
pub(crate) fn extract_wim(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let archive = Archive::open(input).map_err(wim_error)?;
    if archive.header.image_count == 0 {
        return Err(wim_error("WIM archive has no images"));
    }
    let raw = archive.read_metadata(1).map_err(wim_error)?;
    let metadata = Metadata::parse(&raw).map_err(wim_error)?;
    let mut sink = MemberSink::default();
    let mut stack = vec![(0_usize, String::new())];
    while let Some((index, prefix)) = stack.pop() {
        let node = &metadata.nodes[index];
        if index != 0 {
            if node.entry.attributes & 0x4000 != 0 {
                return Err(ConvertError::ArchiveEncrypted);
            }
            if !node.entry.is_directory() {
                let stream = node
                    .entry
                    .streams
                    .iter()
                    .find(|stream| stream.kind == StreamType::Data && stream.name.is_empty());
                if let Some(stream) = stream {
                    let data = if stream.hash == [0; 20] {
                        Vec::new()
                    } else {
                        if let Some(blob) = archive.lookup.find(&stream.hash) {
                            if blob.size > MAX_ARCHIVE_ENTRY_BYTES {
                                return Err(ConvertError::ArchiveTooLarge {
                                    max: MAX_ARCHIVE_ENTRY_BYTES,
                                });
                            }
                        }
                        archive.read_blob(&stream.hash).map_err(wim_error)?
                    };
                    sink.push(&prefix, data)?;
                }
            }
        }
        for &child in node.children.iter().rev() {
            let name = metadata_name(metadata.nodes[child].entry.name);
            if name.is_empty() {
                continue;
            }
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            stack.push((child, path));
        }
    }
    sink.finish()
}

fn utf16_name(name: &str) -> Vec<u8> {
    name.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// A deterministic image GUID derived from the entry list, so the same input
/// produces the same WIM bytes.
fn archive_guid(entries: &[(PathBuf, Vec<u8>)]) -> [u8; 16] {
    let mut low = DefaultHasher::new();
    let mut high = DefaultHasher::new();
    0_u8.hash(&mut high);
    for (path, bytes) in entries {
        let name = path.to_string_lossy();
        name.hash(&mut low);
        bytes.hash(&mut low);
        name.hash(&mut high);
        bytes.len().hash(&mut high);
    }
    let mut guid = [0_u8; 16];
    guid[..8].copy_from_slice(&low.finish().to_le_bytes());
    guid[8..].copy_from_slice(&high.finish().to_le_bytes());
    guid
}

/// Builds an uncompressed single-image WIM holding `entries`, with `image_name`
/// as the image's NAME property.
pub(crate) fn create_wim(
    entries: &[(PathBuf, Vec<u8>)],
    image_name: &str,
) -> Result<Vec<u8>, ConvertError> {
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

    let mut builder = ImageBuilder::new(archive_guid(entries));
    let mut nodes = vec![OwnedDentry::new(Vec::new(), 0x10)];
    let mut directories: HashMap<String, usize> = HashMap::new();
    for (path, bytes) in entries {
        let name = path.to_string_lossy().replace('\\', "/");
        let components: Vec<&str> = name
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".")
            .collect();
        let Some((file_name, directories_path)) = components.split_last() else {
            return Err(wim_error("an entry has no file name"));
        };
        let mut parent = 0_usize;
        let mut prefix = String::new();
        for component in directories_path {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            if let Some(&existing) = directories.get(&prefix) {
                parent = existing;
                continue;
            }
            let index = nodes.len();
            nodes.push(OwnedDentry::new(utf16_name(component), 0x10));
            nodes[parent].children.push(index);
            directories.insert(prefix.clone(), index);
            parent = index;
        }
        let hash = builder.add_blob(bytes).map_err(wim_error)?;
        let mut file = OwnedDentry::new(utf16_name(file_name), 0x80);
        file.main_hash = hash;
        let index = nodes.len();
        nodes.push(file);
        nodes[parent].children.push(index);
    }

    let name = image_name.trim();
    let name = if name.is_empty() { "Image" } else { name };
    builder
        .add_image(NewImage {
            metadata: OwnedMetadata {
                security_descriptors: Vec::new(),
                nodes,
            },
            name: Some(name.to_owned()),
            description: None,
            properties: Vec::new(),
        })
        .map_err(wim_error)?;
    builder
        .write(WriteOptions {
            compression: Compression::None,
            chunk_size: 0,
            integrity: true,
        })
        .map_err(wim_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use wim_format::archive::Archive;
    use wim_format::metadata::Metadata;

    fn utf16_to_string(bytes: &[u8]) -> String {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16(&units).unwrap()
    }

    fn tree_paths(metadata: &Metadata<'_>) -> Vec<String> {
        fn walk(metadata: &Metadata<'_>, node: usize, prefix: &str, paths: &mut Vec<String>) {
            for &child in &metadata.nodes[node].children {
                let name = utf16_to_string(metadata.nodes[child].entry.name);
                let path = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                paths.push(path.clone());
                walk(metadata, child, &path, paths);
            }
        }
        let mut paths = Vec::new();
        walk(metadata, 0, "", &mut paths);
        paths.sort();
        paths
    }

    #[test]
    fn packs_entries_into_a_readable_wim() {
        let entries = vec![
            (PathBuf::from("folder/one.txt"), b"one".to_vec()),
            (PathBuf::from("folder/empty.txt"), Vec::new()),
            (PathBuf::from("two.bin"), vec![0, 1, 2, 3]),
        ];
        let bytes = create_wim(&entries, "sample").unwrap();
        assert!(bytes.starts_with(b"MSWIM\0\0\0"));
        let archive = Archive::open(&bytes).unwrap();
        assert_eq!(archive.header.image_count, 1);
        let xml = archive.xml().unwrap();
        assert_eq!(xml.name(1), Some("sample"));
        assert_eq!(xml.get_property(1, "DIRCOUNT"), Some("2"));
        assert_eq!(xml.get_property(1, "FILECOUNT"), Some("3"));
        let mut blobs: Vec<Vec<u8>> = archive
            .lookup
            .blobs
            .iter()
            .map(|blob| archive.read_blob(&blob.hash).unwrap())
            .collect();
        blobs.sort();
        assert_eq!(blobs, vec![vec![0, 1, 2, 3], b"one".to_vec()]);

        let raw = archive.read_metadata(1).unwrap();
        let metadata = Metadata::parse(&raw).unwrap();
        assert_eq!(
            tree_paths(&metadata),
            vec!["folder", "folder/empty.txt", "folder/one.txt", "two.bin"]
        );
        assert_eq!(
            archive.check_integrity().unwrap(),
            wim_format::integrity::IntegrityStatus::Ok
        );
    }

    fn extract_names_and_bytes(files: &[ConvertedFile]) -> Vec<(String, Vec<u8>)> {
        let mut entries: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|file| (file.name.to_string_lossy().into_owned(), file.bytes.clone()))
            .collect();
        entries.sort();
        entries
    }

    #[test]
    fn extracts_entries_from_wim_archives() {
        let entries = vec![
            (PathBuf::from("folder/one.txt"), b"one".to_vec()),
            (PathBuf::from("folder/empty.txt"), Vec::new()),
            (PathBuf::from("two.bin"), vec![0, 1, 2, 3]),
        ];
        let bytes = create_wim(&entries, "sample").unwrap();
        assert!(crate::archive::is_archive_bytes(&bytes));
        assert!(crate::archive_formats::sniff_archive(&bytes));
        let extracted = extract_wim(&bytes).unwrap();
        assert_eq!(
            extract_names_and_bytes(&extracted),
            vec![
                ("folder/empty.txt".to_owned(), Vec::new()),
                ("folder/one.txt".to_owned(), b"one".to_vec()),
                ("two.bin".to_owned(), vec![0, 1, 2, 3]),
            ]
        );
    }

    fn compressed_wim(compression: Compression) -> Vec<u8> {
        let mut builder = ImageBuilder::new([7; 16]);
        let first = builder.add_blob(b"first image payload").unwrap();
        let second = builder.add_blob(b"second image payload").unwrap();
        let mut first_nodes = vec![OwnedDentry::new(Vec::new(), 0x10)];
        let mut first_file = OwnedDentry::new(utf16_name("first.txt"), 0x80);
        first_file.main_hash = first;
        first_nodes.push(first_file);
        first_nodes[0].children.push(1);
        builder
            .add_image(NewImage {
                metadata: OwnedMetadata {
                    security_descriptors: Vec::new(),
                    nodes: first_nodes,
                },
                name: Some("First".to_owned()),
                description: None,
                properties: Vec::new(),
            })
            .unwrap();
        let mut second_nodes = vec![OwnedDentry::new(Vec::new(), 0x10)];
        let mut second_file = OwnedDentry::new(utf16_name("second.txt"), 0x80);
        second_file.main_hash = second;
        second_nodes.push(second_file);
        second_nodes[0].children.push(1);
        builder
            .add_image(NewImage {
                metadata: OwnedMetadata {
                    security_descriptors: Vec::new(),
                    nodes: second_nodes,
                },
                name: Some("Second".to_owned()),
                description: None,
                properties: Vec::new(),
            })
            .unwrap();
        builder
            .write(WriteOptions {
                compression,
                chunk_size: 32_768,
                integrity: true,
            })
            .unwrap()
    }

    #[test]
    fn extracts_compressed_multi_image_wims_first_image() {
        for compression in [Compression::Xpress, Compression::Lzx, Compression::Lzms] {
            let bytes = compressed_wim(compression);
            let extracted = extract_wim(&bytes).unwrap();
            assert_eq!(
                extract_names_and_bytes(&extracted),
                vec![("first.txt".to_owned(), b"first image payload".to_vec())],
                "{compression:?}"
            );
        }
    }

    #[test]
    fn rejects_non_wim_bytes() {
        assert!(matches!(
            extract_wim(b"not a wim archive"),
            Err(ConvertError::ArchiveDecoder { format: "WIM", .. })
        ));
    }

    #[test]
    fn converts_text_and_repacks_archives_into_wim() {
        let converted = convert_bytes("note.txt", b"hello wim", OutputFormat::Wim).unwrap();
        assert_eq!(converted[0].name, PathBuf::from("note.wim"));
        assert!(converted[0].bytes.starts_with(b"MSWIM\0\0\0"));
        let archive = Archive::open(&converted[0].bytes).unwrap();
        assert_eq!(archive.xml().unwrap().name(1), Some("note"));

        let zip = convert_bytes("note.txt", b"hello wim", OutputFormat::Zip).unwrap();
        let repacked = convert_bytes("note.zip", &zip[0].bytes, OutputFormat::Wim).unwrap();
        assert_eq!(repacked[0].name, PathBuf::from("note.wim"));
        let archive = Archive::open(&repacked[0].bytes).unwrap();
        let raw = archive.read_metadata(1).unwrap();
        let metadata = Metadata::parse(&raw).unwrap();
        assert_eq!(tree_paths(&metadata), vec!["note.txt"]);
    }
}

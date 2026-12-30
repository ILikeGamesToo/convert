// SPDX-License-Identifier: GPL-2.0-or-later

//! Android Logical Partition super images (`.lpimg`).
//!
//! The site's `sevenZip` handler reads `super.img` images made by `lpmake`:
//! the geometry and metadata tables describe each dynamic partition as a list
//! of 512-byte-sector extents that are either copied from the image (linear)
//! or zero-filled. This module parses the metadata in pure Rust through
//! `liblp-rs` and reconstructs each partition as an `.img` entry, matching
//! 7-Zip's extraction.

use crate::archive::MAX_ARCHIVE_ENTRY_BYTES;
use crate::archive_readers::MemberSink;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use liblp::{LP_SECTOR_SIZE, LP_TARGET_TYPE_LINEAR, LP_TARGET_TYPE_ZERO};
use std::io::{Cursor, Seek, SeekFrom};

/// The 8-byte geometry header signature at the start of the reserved block.
const GEOMETRY_SIGNATURE: &[u8; 8] = b"gDla4\0\0\0";

/// The reserved bytes at the start of a super image, where the geometry lives.
const GEOMETRY_OFFSET: usize = 4096;

fn lp_error(error: impl std::fmt::Display) -> ConvertError {
    ConvertError::ArchiveDecoder {
        format: "LP",
        message: error.to_string(),
    }
}

/// Whether the bytes carry the Android Logical Partition geometry signature.
pub(crate) fn is_lpimg(bytes: &[u8]) -> bool {
    bytes.len() >= GEOMETRY_OFFSET + GEOMETRY_SIGNATURE.len()
        && &bytes[GEOMETRY_OFFSET..GEOMETRY_OFFSET + GEOMETRY_SIGNATURE.len()] == GEOMETRY_SIGNATURE
}

/// Extracts each logical partition of the first metadata slot as an `.img`
/// entry, enforcing the shared archive entry and byte budgets.
pub(crate) fn extract_lpimg(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut cursor = Cursor::new(input);
    let geometry = liblp::read_logical_partition_geometry(&mut cursor).map_err(lp_error)?;
    let offset = liblp::get_primary_metadata_offset(&geometry, 0);
    cursor.seek(SeekFrom::Start(offset)).map_err(lp_error)?;
    let metadata = liblp::parse_metadata(&geometry, &mut cursor).map_err(lp_error)?;

    let mut sink = MemberSink::default();
    for (index, partition) in metadata.partitions.iter().enumerate() {
        let start = partition.first_extent_index as usize;
        let count = partition.num_extents as usize;
        let extents = start
            .checked_add(count)
            .filter(|&end| end <= metadata.extents.len())
            .and_then(|end| metadata.extents.get(start..end))
            .ok_or_else(|| lp_error("partition extent range is out of bounds"))?;

        let mut size = 0_u64;
        for extent in extents {
            let bytes = extent
                .num_sectors
                .checked_mul(LP_SECTOR_SIZE)
                .ok_or_else(|| lp_error("extent size overflows"))?;
            size = size
                .checked_add(bytes)
                .ok_or_else(|| lp_error("partition size overflows"))?;
        }
        if size > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
        }

        let mut data = Vec::with_capacity(size as usize);
        for extent in extents {
            let bytes = extent.num_sectors * LP_SECTOR_SIZE;
            match extent.target_type {
                LP_TARGET_TYPE_LINEAR => {
                    if extent.target_source as usize >= metadata.block_devices.len() {
                        return Err(lp_error("extent references an unknown block device"));
                    }
                    let offset = extent
                        .target_data
                        .checked_mul(LP_SECTOR_SIZE)
                        .ok_or_else(|| lp_error("extent offset overflows"))?;
                    let end = offset
                        .checked_add(bytes)
                        .ok_or_else(|| lp_error("extent range overflows"))?;
                    let (offset, end) = (offset as usize, end as usize);
                    let slice = input
                        .get(offset..end)
                        .ok_or_else(|| lp_error("extent data lies outside the image"))?;
                    data.extend_from_slice(slice);
                }
                LP_TARGET_TYPE_ZERO => {
                    data.resize(data.len() + bytes as usize, 0);
                }
                other => {
                    return Err(lp_error(format!("unsupported extent target type {other}")));
                }
            }
        }

        let mut name = partition.name.clone();
        if name.is_empty() {
            name = index.to_string();
        }
        if count != 0 {
            name.push_str(".img");
        }
        sink.push(&name, data)?;
    }
    sink.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::extract_archive;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use liblp::{BlockDeviceInfo, MetadataBuilder, LP_PARTITION_ATTR_READONLY};

    fn super_image() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let device_size = 8 * 1024 * 1024_u64;
        let devices = vec![BlockDeviceInfo::new("super", device_size, 4096, 0, 4096)];
        let mut builder = MetadataBuilder::new(&devices, "super", 65536, 2).unwrap();
        builder.add_group("main", 4 * 1024 * 1024).unwrap();
        builder
            .add_partition("system_a", "main", LP_PARTITION_ATTR_READONLY)
            .unwrap();
        builder.resize_partition("system_a", 4096).unwrap();
        builder
            .add_partition("vendor_a", "main", LP_PARTITION_ATTR_READONLY)
            .unwrap();
        builder.resize_partition("vendor_a", 8192).unwrap();
        let mut metadata = builder.export().unwrap();

        let first_payload: Vec<u8> = (0..4096).map(|i| (i % 251) as u8).collect();
        let second_payload: Vec<u8> = (0..4096).map(|i| ((i * 7) % 253) as u8).collect();

        let first_sector = metadata.extents[0].target_data;
        assert_eq!(metadata.extents[0].num_sectors, 8);
        assert_eq!(metadata.extents[0].target_type, LP_TARGET_TYPE_LINEAR);
        let second_sector = metadata.extents[1].target_data;
        let vendor = metadata
            .partitions
            .iter_mut()
            .find(|partition| partition.name == "vendor_a")
            .unwrap();
        vendor.num_extents = 2;
        metadata.extents[1] = liblp::LpMetadataExtent {
            num_sectors: 8,
            target_type: LP_TARGET_TYPE_LINEAR,
            target_data: second_sector,
            target_source: 0,
        };
        metadata.extents.push(liblp::LpMetadataExtent {
            num_sectors: 8,
            target_type: LP_TARGET_TYPE_ZERO,
            target_data: 0,
            target_source: 0,
        });

        let geometry = liblp::serialize_geometry(&metadata.geometry);
        let metadata_bytes = liblp::serialize_metadata(&metadata).unwrap();
        let metadata_max_size = metadata.geometry.metadata_max_size as usize;
        let slot_count = metadata.geometry.metadata_slot_count as usize;
        let mut image = vec![0_u8; device_size as usize];
        image[4096..4096 + geometry.len()].copy_from_slice(&geometry);
        image[8192..8192 + geometry.len()].copy_from_slice(&geometry);
        let primary = 4096 + 8192;
        image[primary..primary + metadata_bytes.len()].copy_from_slice(&metadata_bytes);
        let backup = primary + metadata_max_size * slot_count;
        image[backup..backup + metadata_bytes.len()].copy_from_slice(&metadata_bytes);
        let first_offset = (first_sector * LP_SECTOR_SIZE) as usize;
        image[first_offset..first_offset + first_payload.len()].copy_from_slice(&first_payload);
        let second_offset = (second_sector * LP_SECTOR_SIZE) as usize;
        image[second_offset..second_offset + second_payload.len()].copy_from_slice(&second_payload);
        (image, first_payload, second_payload)
    }

    #[test]
    fn extracts_linear_and_zero_extent_partitions() {
        let (image, first_payload, second_payload) = super_image();
        assert!(is_lpimg(&image));
        assert!(crate::archive::is_archive_bytes(&image));
        assert!(crate::archive_formats::sniff_archive(&image));
        let files = extract_lpimg(&image).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, std::path::PathBuf::from("system_a.img"));
        assert_eq!(files[0].bytes, first_payload);
        assert_eq!(files[1].name, std::path::PathBuf::from("vendor_a.img"));
        let mut expected = second_payload;
        expected.extend_from_slice(&[0_u8; 4096]);
        assert_eq!(files[1].bytes, expected);
    }

    #[test]
    fn routes_lpimg_through_archive_conversion() {
        let (image, first_payload, _) = super_image();
        let zip = convert_bytes("super.lpimg", &image, OutputFormat::Zip).unwrap();
        assert_eq!(zip[0].name, std::path::PathBuf::from("super.zip"));
        let files = extract_archive("super.zip", &zip[0].bytes).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|file| file.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["system_a.img", "vendor_a.img"]);
        assert_eq!(files[0].bytes, first_payload);
    }

    #[test]
    fn rejects_non_lpimg_bytes() {
        assert!(!is_lpimg(b"not an lp image"));
        assert!(extract_lpimg(b"not an lp image").is_err());
    }
}

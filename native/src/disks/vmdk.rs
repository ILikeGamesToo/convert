// SPDX-License-Identifier: GPL-2.0-or-later

//! VMware VMDK disk images: monolithic sparse, streamOptimized and embedded
//! flat descriptors.

use super::{disk_error, OpenDisk, ReadSeek};
use crate::error::ConvertError;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

struct FlatExtent<'a> {
    data: &'a [u8],
    size: u64,
    pos: u64,
}

impl Read for FlatExtent<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let start = self.pos as usize;
        let available = (self.size - self.pos).min(buf.len() as u64) as usize;
        let end = start + available;
        let bytes = self.data.get(start..end).unwrap_or(&[]);
        buf[..bytes.len()].copy_from_slice(bytes);
        self.pos += bytes.len() as u64;
        Ok(bytes.len())
    }
}

impl Seek for FlatExtent<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => self.size as i128 + offset as i128,
            SeekFrom::Current(offset) => self.pos as i128 + offset as i128,
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the VMDK extent",
            ));
        }
        self.pos = target.min(self.size as i128) as u64;
        Ok(self.pos)
    }
}

fn parse_embedded_flat(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    let descriptor_end = input
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(input.len())
        .min(64 * 1024);
    let text = String::from_utf8_lossy(&input[..descriptor_end]);
    let mut extents = Vec::new();
    let mut create_type = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(value) = line.strip_prefix("createType=") {
            create_type = value.trim_matches('"').to_owned();
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        if !matches!(tokens[0], "RW" | "RDONLY" | "NOACCESS") {
            continue;
        }
        let sectors = tokens[1]
            .parse::<u64>()
            .map_err(|_| disk_error("vmdk", "an extent line has an invalid sector count"))?;
        let kind = tokens[2];
        let filename = tokens[3].trim_matches('"');
        let offset_sectors = tokens
            .get(4)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        extents.push((
            sectors,
            kind.to_owned(),
            filename.to_owned(),
            offset_sectors,
        ));
    }
    if extents.len() != 1 {
        return Err(disk_error(
            "vmdk",
            format!(
                "this VMDK descriptor lists {} extents; only single-file VMDKs can be converted",
                extents.len()
            ),
        ));
    }
    let (sectors, kind, filename, offset_sectors) = extents.pop().expect("one extent");
    if kind != "FLAT" {
        return Err(disk_error(
            "vmdk",
            format!(
                "this VMDK descriptor uses a {kind} extent ({create_type}) that lives in another file; \
                 only single-file VMDKs can be converted"
            ),
        ));
    }
    let size = sectors
        .checked_mul(512)
        .ok_or_else(|| disk_error("vmdk", "the VMDK extent size overflows"))?;
    let size_usize =
        usize::try_from(size).map_err(|_| disk_error("vmdk", "the VMDK extent is too large"))?;
    let declared_offset = offset_sectors
        .checked_mul(512)
        .and_then(|offset| usize::try_from(offset).ok());
    let data_offset = match declared_offset {
        Some(offset)
            if offset
                .checked_add(size_usize)
                .is_some_and(|end| end <= input.len()) =>
        {
            Some(offset)
        }
        _ => {
            let aligned_end = descriptor_end.div_ceil(512) * 512;
            if aligned_end
                .checked_add(size_usize)
                .is_some_and(|end| end <= input.len())
            {
                Some(aligned_end)
            } else {
                None
            }
        }
    };
    let Some(data_offset) = data_offset else {
        return Err(disk_error(
            "vmdk",
            format!(
                "the flat extent {filename:?} is not embedded in this file; multi-file VMDKs cannot be converted"
            ),
        ));
    };
    Ok(OpenDisk {
        size,
        reader: Box::new(FlatExtent {
            data: &input[data_offset..data_offset + size_usize],
            size,
            pos: 0,
        }),
    })
}

pub(crate) fn open(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    if input.len() < 512 {
        return Err(disk_error("vmdk", "the file is shorter than a VMDK header"));
    }
    let head = &input[..input.len().min(64)];
    let trimmed = head
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .map(|at| &head[at..])
        .unwrap_or(head);
    if trimmed.starts_with(b"# Disk DescriptorFile") {
        return parse_embedded_flat(input);
    }
    let reader = vmdk::VmdkReader::open(Cursor::new(input))
        .map_err(|error| disk_error("vmdk", format!("{error}")))?;
    let size = reader.virtual_disk_size();
    Ok(OpenDisk {
        size,
        reader: Box::new(reader),
    })
}

pub(crate) fn write(reader: &mut dyn ReadSeek, size: u64) -> Result<Vec<u8>, ConvertError> {
    if size == 0 || !size.is_multiple_of(512) {
        return Err(disk_error(
            "vmdk",
            "the VMDK disk size must be a non-zero multiple of 512 bytes",
        ));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| disk_error("vmdk", format!("could not seek the source disk: {error}")))?;
    let mut cursor = Cursor::new(Vec::new());
    let mut source: &mut dyn ReadSeek = reader;
    dsk_vm::vmdk_sparse::export_vmdk_sparse(
        &mut source,
        &mut cursor,
        size,
        0,
        &mut |_| {},
        &|| false,
    )
    .map_err(|error| disk_error("vmdk", format!("{error:#}")))?;
    let mut output = cursor.into_inner();
    output[4..8].copy_from_slice(&1u32.to_le_bytes());
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_vmdk_round_trips() {
        let mut disk = vec![0u8; 2 * 1024 * 1024];
        disk[0..12].copy_from_slice(b"VMDK-HEADER!");
        disk[512 * 1024..512 * 1024 + 11].copy_from_slice(b"secondgrain");
        let mut source = Cursor::new(disk.clone());
        let vmdk = write(&mut source, disk.len() as u64).unwrap();
        assert_eq!(&vmdk[..4], b"KDMV");
        let mut opened = open(&vmdk).unwrap();
        assert_eq!(opened.size, disk.len() as u64);
        let mut read_back = vec![0u8; disk.len()];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(read_back, disk);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Microsoft VHD (Virtual Hard Disk) fixed and dynamic images.

use super::{disk_error, OpenDisk, ReadSeek};
use crate::error::ConvertError;
use dsk_vm::vhd::{
    build_vhd_dynamic_header, build_vhd_footer_with_type, DynamicVhdReader, VHD_DEFAULT_BLOCK_SIZE,
    VHD_TYPE_DYNAMIC, VHD_TYPE_FIXED,
};
use std::io::{self, Cursor, Read, Seek, SeekFrom};

struct FixedVhd<'a> {
    data: &'a [u8],
    size: u64,
    pos: u64,
}

impl Read for FixedVhd<'_> {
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

impl Seek for FixedVhd<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => self.size as i128 + offset as i128,
            SeekFrom::Current(offset) => self.pos as i128 + offset as i128,
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the VHD",
            ));
        }
        self.pos = target.min(self.size as i128) as u64;
        Ok(self.pos)
    }
}

pub(crate) fn open(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    if input.len() < 512 {
        return Err(disk_error("vhd", "the file is shorter than a VHD footer"));
    }
    let footer = &input[input.len() - 512..];
    if &footer[0..8] != b"conectix" {
        return Err(disk_error(
            "vhd",
            "the VHD footer cookie (\"conectix\") is missing",
        ));
    }
    let disk_type = u32::from_be_bytes(footer[60..64].try_into().expect("four bytes"));
    let disk_size = u64::from_be_bytes(footer[48..56].try_into().expect("eight bytes"));
    match disk_type {
        VHD_TYPE_FIXED => {
            if disk_size > (input.len() - 512) as u64 {
                return Err(disk_error(
                    "vhd",
                    "the fixed VHD's data is shorter than its declared disk size",
                ));
            }
            Ok(OpenDisk {
                size: disk_size,
                reader: Box::new(FixedVhd {
                    data: &input[..disk_size as usize],
                    size: disk_size,
                    pos: 0,
                }),
            })
        }
        VHD_TYPE_DYNAMIC => {
            let reader = DynamicVhdReader::open(Cursor::new(input))
                .map_err(|error| disk_error("vhd", format!("{error:#}")))?;
            let size = reader.len();
            Ok(OpenDisk {
                size,
                reader: Box::new(reader),
            })
        }
        4 => Err(disk_error(
            "vhd",
            "differencing VHDs depend on a parent disk and cannot be converted on their own",
        )),
        other => Err(disk_error("vhd", format!("unknown VHD disk type {other}"))),
    }
}

pub(crate) fn write(reader: &mut dyn ReadSeek, size: u64) -> Result<Vec<u8>, ConvertError> {
    if !size.is_multiple_of(512) {
        return Err(disk_error(
            "vhd",
            "the VHD disk size must be a multiple of 512 bytes",
        ));
    }
    let block_size = VHD_DEFAULT_BLOCK_SIZE;
    let block_size_u64 = u64::from(block_size);
    let block_count = size.div_ceil(block_size_u64);
    if block_count > u64::from(u32::MAX) {
        return Err(disk_error(
            "vhd",
            "the disk is too large for a VHD block table",
        ));
    }
    let block_count = block_count as usize;
    let footer = build_vhd_footer_with_type(size, VHD_TYPE_DYNAMIC, 512);
    let header = build_vhd_dynamic_header(1536, block_count as u32, block_size);
    let bat_offset = 1536usize;
    let bat_bytes = block_count * 4;
    let bat_padded = bat_bytes.div_ceil(512) * 512;
    let mut output = vec![0u8; bat_offset + bat_padded];
    output[..512].copy_from_slice(&footer);
    output[512..1536].copy_from_slice(&header);
    for index in 0..block_count {
        let entry = bat_offset + index * 4;
        output[entry..entry + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    }
    let sectors_per_block = block_size_u64 / 512;
    let bitmap_bytes = (sectors_per_block.div_ceil(8) as usize).div_ceil(512) * 512;
    let mut block = vec![0u8; block_size as usize];
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| disk_error("vhd", format!("could not seek the source disk: {error}")))?;
    let mut offset = output.len() as u64;
    for index in 0..block_count {
        let remaining = size - index as u64 * block_size_u64;
        let wanted = remaining.min(block_size_u64) as usize;
        if wanted < block.len() {
            block[wanted..].fill(0);
        }
        reader.read_exact(&mut block[..wanted]).map_err(|error| {
            disk_error("vhd", format!("could not read the source disk: {error}"))
        })?;
        if block.iter().all(|&byte| byte == 0) {
            continue;
        }
        let sector = offset / 512;
        if sector > u64::from(u32::MAX) {
            return Err(disk_error(
                "vhd",
                "the dynamic VHD data exceeds the 2 TiB sector limit",
            ));
        }
        let entry = bat_offset + index * 4;
        output[entry..entry + 4].copy_from_slice(&(sector as u32).to_be_bytes());
        let mut bitmap = vec![0u8; bitmap_bytes];
        bitmap[..(sectors_per_block / 8) as usize].fill(0xFF);
        output.extend_from_slice(&bitmap);
        output.extend_from_slice(&block);
        offset = output.len() as u64;
    }
    output.extend_from_slice(&footer);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_vhd_round_trips() {
        let mut disk = vec![0u8; 3 * 1024 * 1024];
        disk[0..16].copy_from_slice(b"VHD-TEST-HEADER!");
        disk[2 * 1024 * 1024..2 * 1024 * 1024 + 12].copy_from_slice(b"second-block");
        let mut source = Cursor::new(disk.clone());
        let vhd = write(&mut source, disk.len() as u64).unwrap();
        let mut opened = open(&vhd).unwrap();
        assert_eq!(opened.size, disk.len() as u64);
        let mut read_back = vec![0u8; disk.len()];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(read_back, disk);
    }

    #[test]
    fn fixed_vhd_reads_its_raw_data() {
        let mut disk = vec![0u8; 4096];
        disk[..8].copy_from_slice(b"FIXEDVHD");
        let footer = build_vhd_footer_with_type(disk.len() as u64, VHD_TYPE_FIXED, u64::MAX);
        disk.extend_from_slice(&footer);
        let mut opened = open(&disk).unwrap();
        assert_eq!(opened.size, 4096);
        let mut read_back = vec![0u8; 4096];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(&read_back[..8], b"FIXEDVHD");
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! VirtualBox VDI disk images.

use super::{disk_error, OpenDisk, ReadSeek};
use crate::error::ConvertError;
use dsk_vm::mapped::{MappedKind, MappedReader};
use std::io::{Cursor, SeekFrom};

const VDI_SIGNATURE: u32 = 0xBEDA_107F;
const VDI_BLOCK_SIZE: usize = 1024 * 1024;

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn pseudo_uuid(seed: u64) -> [u8; 16] {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&splitmix64(seed).to_le_bytes());
    bytes[8..].copy_from_slice(&splitmix64(seed ^ 0xA5A5_5A5A_1234_5678).to_le_bytes());
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    bytes
}

pub(crate) fn open(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    if input.len() < 512 {
        return Err(disk_error("vdi", "the file is shorter than a VDI header"));
    }
    if le32(input, 64) != VDI_SIGNATURE {
        return Err(disk_error(
            "vdi",
            "the VDI signature at offset 64 is missing",
        ));
    }
    let reader = MappedReader::open(Cursor::new(input))
        .map_err(|error| disk_error("vdi", format!("{error:#}")))?;
    if reader.kind() != MappedKind::Vdi {
        return Err(disk_error("vdi", "the file is not a VirtualBox VDI image"));
    }
    let size = reader.len();
    Ok(OpenDisk {
        size,
        reader: Box::new(reader),
    })
}

pub(crate) fn write(reader: &mut dyn ReadSeek, size: u64) -> Result<Vec<u8>, ConvertError> {
    if !size.is_multiple_of(512) {
        return Err(disk_error(
            "vdi",
            "the VDI disk size must be a multiple of 512 bytes",
        ));
    }
    let block_size = VDI_BLOCK_SIZE;
    let block_count = size.div_ceil(block_size as u64);
    if block_count > u64::from(u32::MAX) {
        return Err(disk_error(
            "vdi",
            "the disk is too large for a VDI block map",
        ));
    }
    let block_count = block_count as usize;
    let bmap_offset = 512usize;
    let bmap_bytes = block_count * 4;
    let bmap_padded = bmap_bytes.div_ceil(512) * 512;
    let data_offset = bmap_offset + bmap_padded;
    if data_offset > u32::MAX as usize {
        return Err(disk_error("vdi", "the VDI block map is too large"));
    }
    let mut output = vec![0u8; data_offset];
    for index in 0..block_count {
        let at = bmap_offset + index * 4;
        output[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| disk_error("vdi", format!("could not seek the source disk: {error}")))?;
    let mut block = vec![0u8; block_size];
    let mut allocated = 0u32;
    for index in 0..block_count {
        let remaining = size - index as u64 * block_size as u64;
        let wanted = remaining.min(block_size as u64) as usize;
        if wanted < block.len() {
            block[wanted..].fill(0);
        }
        reader.read_exact(&mut block[..wanted]).map_err(|error| {
            disk_error("vdi", format!("could not read the source disk: {error}"))
        })?;
        if block.iter().all(|&byte| byte == 0) {
            continue;
        }
        let at = bmap_offset + index * 4;
        output[at..at + 4].copy_from_slice(&allocated.to_le_bytes());
        output.extend_from_slice(&block);
        allocated = allocated
            .checked_add(1)
            .ok_or_else(|| disk_error("vdi", "the VDI block map overflowed"))?;
    }
    let mut header = [0u8; 512];
    let signature = b"<<< QEMU VM Virtual Disk Image >>>\n";
    header[..signature.len()].copy_from_slice(signature);
    put_u32(&mut header, 64, VDI_SIGNATURE);
    put_u32(&mut header, 68, 0x0001_0001);
    put_u32(&mut header, 72, 0x180);
    put_u32(&mut header, 76, 1);
    put_u32(&mut header, 340, bmap_offset as u32);
    put_u32(&mut header, 344, data_offset as u32);
    put_u32(&mut header, 360, 512);
    put_u64(&mut header, 368, size);
    put_u32(&mut header, 376, block_size as u32);
    put_u32(&mut header, 384, block_count as u32);
    put_u32(&mut header, 388, allocated);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ size.rotate_left(7);
    header[392..408].copy_from_slice(&pseudo_uuid(seed));
    header[408..424].copy_from_slice(&pseudo_uuid(seed ^ 0x9E37_79B9));
    output[..512].copy_from_slice(&header);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn dynamic_vdi_round_trips() {
        let mut disk = vec![0u8; 2 * 1024 * 1024 + 512];
        disk[0..12].copy_from_slice(b"VDI-HEADER!!");
        disk[1024 * 1024..1024 * 1024 + 10].copy_from_slice(b"secondblk!");
        let mut source = Cursor::new(disk.clone());
        let vdi = write(&mut source, disk.len() as u64).unwrap();
        assert_eq!(le32(&vdi, 64), VDI_SIGNATURE);
        let mut opened = open(&vdi).unwrap();
        assert_eq!(opened.size, disk.len() as u64);
        let mut read_back = vec![0u8; disk.len()];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(read_back, disk);
    }
}

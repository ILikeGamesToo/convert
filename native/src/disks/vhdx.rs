// SPDX-License-Identifier: GPL-2.0-or-later

//! Hyper-V VHDX disk images: dynamic/fixed reading and dynamic creation.

use super::{disk_error, OpenDisk, ReadSeek};
use crate::error::ConvertError;
use dsk_vm::mapped::{MappedKind, MappedReader};
use std::io::{Cursor, SeekFrom};

const MIB: usize = 1024 * 1024;
const BLOCK_SIZE: usize = MIB;
const SECTOR_SIZE: u32 = 512;
const CHUNK_RATIO_BITS: u32 = 12;

const BAT_REGION: [u8; 16] = guid(0x2DC2_7766, 0xF623, 0x4200, 0x9D64_115E_9BFD_4A08);
const METADATA_REGION: [u8; 16] = guid(0x8B7C_A206, 0x4790, 0x4B9A, 0xB8FE_575F_050F_886E);
const FILE_PARAMETERS: [u8; 16] = guid(0xCAA1_6737, 0xFA36, 0x4D43, 0xB3B6_33F0_AA44_E76B);
const VIRTUAL_DISK_SIZE: [u8; 16] = guid(0x2FA5_4224, 0xCD1B, 0x4876, 0xB211_5DBE_D83B_F4B8);
const PAGE_83_DATA: [u8; 16] = guid(0xBECA_12AB, 0xB2E6, 0x4523, 0x93EF_C309_E000_C746);
const LOGICAL_SECTOR_SIZE: [u8; 16] = guid(0x8141_BF1D, 0xA96F, 0x4709, 0xBA47_F233_A8FA_AB5F);
const PHYSICAL_SECTOR_SIZE: [u8; 16] = guid(0xCDA3_48C7, 0x445D, 0x4471, 0x9CC9_E988_5251_C556);

const META_REQUIRED: u32 = 4;
const META_VIRTUAL_DISK: u32 = 2;
const PAYLOAD_FULLY_PRESENT: u64 = 6;

const fn guid(a: u32, b: u16, c: u16, d: u64) -> [u8; 16] {
    let a = a.to_le_bytes();
    let b = b.to_le_bytes();
    let c = c.to_le_bytes();
    let d = d.to_be_bytes();
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn derived_guid(seed: u64, salt: u64) -> [u8; 16] {
    let a = splitmix64(seed ^ salt) as u32;
    let b = (splitmix64(seed.wrapping_add(salt).wrapping_add(1)) >> 32) as u16;
    let c = ((splitmix64(seed.wrapping_add(salt).wrapping_add(2)) >> 48) as u16 & 0x0FFF) | 0x4000;
    let mut d_bytes = splitmix64(seed.wrapping_add(salt).wrapping_add(3)).to_be_bytes();
    d_bytes[0] = (d_bytes[0] & 0x3F) | 0x80;
    guid(a, b, c, u64::from_be_bytes(d_bytes))
}

fn crc32c(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0x82F6_3B78
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn write_checksum(buffer: &mut [u8], checksum_offset: usize) {
    buffer[checksum_offset..checksum_offset + 4].fill(0);
    let crc = crc32c(buffer);
    buffer[checksum_offset..checksum_offset + 4].copy_from_slice(&crc.to_le_bytes());
}

pub(crate) fn open(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    if !input.starts_with(b"vhdxfile") {
        return Err(disk_error(
            "vhdx",
            "the VHDX file identifier (\"vhdxfile\") is missing",
        ));
    }
    let reader = MappedReader::open(Cursor::new(input))
        .map_err(|error| disk_error("vhdx", format!("{error:#}")))?;
    if reader.kind() != MappedKind::Vhdx {
        return Err(disk_error("vhdx", "the file is not a Hyper-V VHDX image"));
    }
    let size = reader.len();
    Ok(OpenDisk {
        size,
        reader: Box::new(reader),
    })
}

pub(crate) fn write(reader: &mut dyn ReadSeek, size: u64) -> Result<Vec<u8>, ConvertError> {
    if !size.is_multiple_of(u64::from(SECTOR_SIZE)) {
        return Err(disk_error(
            "vhdx",
            "the VHDX disk size must be a multiple of 512 bytes",
        ));
    }
    let data_blocks = size.div_ceil(BLOCK_SIZE as u64);
    if data_blocks == 0 {
        return Err(disk_error("vhdx", "the VHDX disk size is zero"));
    }
    let bat_entries = data_blocks + ((data_blocks - 1) >> CHUNK_RATIO_BITS);
    let bat_bytes = usize::try_from(bat_entries * 8)
        .map_err(|_| disk_error("vhdx", "the VHDX block table is too large"))?;
    let bat_length = bat_bytes.div_ceil(MIB).max(1) * MIB;
    let bat_offset = 2 * MIB;
    let metadata_offset = bat_offset + bat_length;
    let data_start = metadata_offset + MIB;
    if !data_start.is_multiple_of(MIB) {
        return Err(disk_error("vhdx", "the VHDX layout is not 1 MiB aligned"));
    }
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0)
        ^ size.rotate_left(11);

    let mut output = vec![0u8; data_start];
    output[..8].copy_from_slice(b"vhdxfile");
    let creator: Vec<u16> = "convert2it".encode_utf16().collect();
    for (index, unit) in creator.iter().enumerate() {
        let at = 8 + index * 2;
        output[at..at + 2].copy_from_slice(&unit.to_le_bytes());
    }

    let file_write_guid = derived_guid(seed, 0x1001);
    let data_write_guid = derived_guid(seed, 0x1002);
    let mut header = vec![0u8; 4096];
    header[..4].copy_from_slice(b"head");
    put_u64(&mut header, 8, 1);
    header[16..32].copy_from_slice(&file_write_guid);
    header[32..48].copy_from_slice(&data_write_guid);
    put_u64(&mut header, 72, MIB as u64);
    put_u32(&mut header, 68, MIB as u32);
    header[66..68].copy_from_slice(&1u16.to_le_bytes());
    write_checksum(&mut header, 4);
    output[64 * 1024..64 * 1024 + 4096].copy_from_slice(&header);
    put_u64(&mut header, 8, 2);
    write_checksum(&mut header, 4);
    output[128 * 1024..128 * 1024 + 4096].copy_from_slice(&header);

    let mut region = vec![0u8; 64 * 1024];
    region[..4].copy_from_slice(b"regi");
    put_u32(&mut region, 8, 2);
    region[16..32].copy_from_slice(&BAT_REGION);
    put_u64(&mut region, 32, bat_offset as u64);
    put_u32(&mut region, 40, bat_length as u32);
    put_u32(&mut region, 44, 1);
    region[48..64].copy_from_slice(&METADATA_REGION);
    put_u64(&mut region, 64, metadata_offset as u64);
    put_u32(&mut region, 72, MIB as u32);
    put_u32(&mut region, 76, 1);
    write_checksum(&mut region, 4);
    output[192 * 1024..192 * 1024 + 64 * 1024].copy_from_slice(&region);
    output[256 * 1024..256 * 1024 + 64 * 1024].copy_from_slice(&region);

    let mut metadata = vec![0u8; MIB];
    metadata[..8].copy_from_slice(b"metadata");
    metadata[10..12].copy_from_slice(&5u16.to_le_bytes());
    let items: [([u8; 16], usize, u32, u32); 5] = [
        (FILE_PARAMETERS, 0, 8, META_REQUIRED),
        (VIRTUAL_DISK_SIZE, 8, 8, META_REQUIRED | META_VIRTUAL_DISK),
        (PAGE_83_DATA, 16, 16, META_REQUIRED | META_VIRTUAL_DISK),
        (
            LOGICAL_SECTOR_SIZE,
            32,
            4,
            META_REQUIRED | META_VIRTUAL_DISK,
        ),
        (
            PHYSICAL_SECTOR_SIZE,
            36,
            4,
            META_REQUIRED | META_VIRTUAL_DISK,
        ),
    ];
    for (index, (id, item_offset, length, flags)) in items.iter().enumerate() {
        let entry = 32 + index * 32;
        metadata[entry..entry + 16].copy_from_slice(id);
        put_u32(&mut metadata, entry + 16, (64 * 1024 + item_offset) as u32);
        put_u32(&mut metadata, entry + 20, *length);
        put_u32(&mut metadata, entry + 24, *flags);
    }
    let data_at = 64 * 1024;
    put_u32(&mut metadata, data_at, BLOCK_SIZE as u32);
    put_u32(&mut metadata, data_at + 4, 0);
    put_u64(&mut metadata, data_at + 8, size);
    metadata[data_at + 16..data_at + 32].copy_from_slice(&derived_guid(seed, 0x2001));
    put_u32(&mut metadata, data_at + 32, SECTOR_SIZE);
    put_u32(&mut metadata, data_at + 36, SECTOR_SIZE);
    output[metadata_offset..metadata_offset + MIB].copy_from_slice(&metadata);

    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| disk_error("vhdx", format!("could not seek the source disk: {error}")))?;
    let mut block = vec![0u8; BLOCK_SIZE];
    let mut payload_offset = data_start as u64;
    for block_index in 0..data_blocks {
        let remaining = size - block_index * BLOCK_SIZE as u64;
        let wanted = remaining.min(BLOCK_SIZE as u64) as usize;
        if wanted < block.len() {
            block[wanted..].fill(0);
        }
        reader.read_exact(&mut block[..wanted]).map_err(|error| {
            disk_error("vhdx", format!("could not read the source disk: {error}"))
        })?;
        if block.iter().all(|&byte| byte == 0) {
            continue;
        }
        let bat_index = block_index + (block_index >> CHUNK_RATIO_BITS);
        let entry = bat_offset + bat_index as usize * 8;
        if entry + 8 > bat_offset + bat_length {
            return Err(disk_error("vhdx", "the VHDX block table overflowed"));
        }
        let offset_mb = payload_offset >> 20;
        let bat_value = (offset_mb << 20) | PAYLOAD_FULLY_PRESENT;
        output[entry..entry + 8].copy_from_slice(&bat_value.to_le_bytes());
        output.extend_from_slice(&block);
        payload_offset += BLOCK_SIZE as u64;
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn crc32c_matches_the_standard_check_value() {
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    }

    #[test]
    fn dynamic_vhdx_round_trips() {
        let mut disk = vec![0u8; 2 * 1024 * 1024 + 512];
        disk[0..12].copy_from_slice(b"VHDX-HEADER!");
        disk[1024 * 1024..1024 * 1024 + 10].copy_from_slice(b"secondblk!");
        let mut source = Cursor::new(disk.clone());
        let vhdx = write(&mut source, disk.len() as u64).unwrap();
        assert!(vhdx.starts_with(b"vhdxfile"));
        let mut opened = open(&vhdx).unwrap();
        assert_eq!(opened.size, disk.len() as u64);
        let mut read_back = vec![0u8; disk.len()];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(read_back, disk);
    }
}

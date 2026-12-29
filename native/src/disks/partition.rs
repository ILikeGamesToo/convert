// SPDX-License-Identifier: GPL-2.0-or-later

//! MBR and GPT partition tables, read and rewritten in pure Rust.
//!
//! A partition table conversion keeps every partition's start LBA, length,
//! type family and boot flag. The filesystem inside each partition is never
//! touched, so no filesystem driver is needed.

use super::{disk_error, MAX_DISK_BYTES};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;

const SECTOR: usize = 512;
const GPT_ENTRIES: usize = 128;
const GPT_ENTRY_SIZE: usize = 128;
const GPT_HEADER_SIZE: usize = 92;
const GPT_ENTRY_BYTES: usize = GPT_ENTRIES * GPT_ENTRY_SIZE;
const GPT_ENTRY_SECTORS: u64 = (GPT_ENTRY_BYTES / SECTOR) as u64;

const MBR_SIGNATURE: [u8; 2] = [0x55, 0xAA];
const GPT_SIGNATURE: &[u8; 8] = b"EFI PART";

const BASIC_DATA: [u8; 16] = guid(0xEBD0_A0A2, 0xB9E5, 0x4433, 0x87C0_68B6_B726_99C7);
const EFI_SYSTEM: [u8; 16] = guid(0xC12A_7328, 0xF81F, 0x11D2, 0xBA4B_00A0_C93E_C93B);
const LINUX_FS: [u8; 16] = guid(0x0FC6_3DAF, 0x8483, 0x4772, 0x8E79_3D69_D847_7DE4);
const LINUX_SWAP: [u8; 16] = guid(0x0657_FD6D, 0xA4AB, 0x43C4, 0x84E5_0933_C84B_4F4F);
const LINUX_LVM: [u8; 16] = guid(0xE6D6_D379, 0xF507, 0x44C2, 0xA23C_238F_2A3D_F928);
const LINUX_RAID: [u8; 16] = guid(0xA19D_880F, 0x05FC, 0x4D3B, 0xA006_743F_0F84_911E);
const MS_RESERVED: [u8; 16] = guid(0xE3C9_E316, 0x0B5C, 0x4DB8, 0x817D_F92D_F002_15AE);
const BIOS_BOOT: [u8; 16] = guid(0x2168_6148, 0x6449, 0x6E6F, 0x744E_6565_6445_4649);
const APPLE_HFS: [u8; 16] = guid(0x4846_5300, 0x0000, 0x11AA, 0xAA11_0030_6543_ECAC);
const APPLE_APFS: [u8; 16] = guid(0x7C34_57EF, 0x0000, 0x11AA, 0xAA11_0030_6543_ECAC);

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
    let d = u64::from_be_bytes(d_bytes);
    let guid = guid(a, b, c, d);
    if guid.iter().all(|&byte| byte == 0) {
        [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    } else {
        guid
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn le32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn le64(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

#[derive(Debug, Clone)]
struct MbrPartition {
    status: u8,
    kind: u8,
    start_lba: u64,
    sectors: u64,
}

struct MbrTable {
    boot_code: [u8; 440],
    disk_signature: [u8; 4],
    partitions: Vec<MbrPartition>,
}

fn is_extended_kind(kind: u8) -> bool {
    matches!(kind, 0x05 | 0x0F | 0x85)
}

fn parse_mbr_entries(sector: &[u8]) -> Vec<MbrPartition> {
    let mut partitions = Vec::new();
    for index in 0..4 {
        let entry = 446 + index * 16;
        let kind = sector[entry + 4];
        let start = u64::from(le32(sector, entry + 8));
        let sectors = u64::from(le32(sector, entry + 12));
        if kind == 0 || sectors == 0 {
            continue;
        }
        partitions.push(MbrPartition {
            status: sector[entry],
            kind,
            start_lba: start,
            sectors,
        });
    }
    partitions
}

fn parse_mbr(input: &[u8]) -> Result<MbrTable, ConvertError> {
    if input.len() < SECTOR {
        return Err(disk_error(
            "mbr",
            "the file is shorter than one 512-byte sector",
        ));
    }
    let sector = &input[..SECTOR];
    if sector[510..512] != MBR_SIGNATURE {
        return Err(disk_error(
            "mbr",
            "the 0x55AA boot signature is missing from sector 0",
        ));
    }
    let mut boot_code = [0u8; 440];
    boot_code.copy_from_slice(&sector[..440]);
    let mut disk_signature = [0u8; 4];
    disk_signature.copy_from_slice(&sector[440..444]);

    let raw = parse_mbr_entries(sector);
    let mut partitions = Vec::new();
    for entry in raw {
        if !is_extended_kind(entry.kind) {
            partitions.push(entry);
            continue;
        }
        if input.len() <= SECTOR {
            return Err(disk_error(
                "mbr",
                "an extended partition is present, but only the 512-byte MBR sector was given; \
                 supply the full disk image to walk the logical partitions",
            ));
        }
        walk_ebr_chain(input, entry.start_lba, &mut partitions)?;
    }
    Ok(MbrTable {
        boot_code,
        disk_signature,
        partitions,
    })
}

fn raw_mbr_entry(sector: &[u8], index: usize) -> MbrPartition {
    let entry = 446 + index * 16;
    MbrPartition {
        status: sector[entry],
        kind: sector[entry + 4],
        start_lba: u64::from(le32(sector, entry + 8)),
        sectors: u64::from(le32(sector, entry + 12)),
    }
}

fn walk_ebr_chain(
    input: &[u8],
    extended_base: u64,
    partitions: &mut Vec<MbrPartition>,
) -> Result<(), ConvertError> {
    let mut current = extended_base;
    let mut visited = Vec::new();
    for _ in 0..GPT_ENTRIES {
        if visited.contains(&current) {
            return Err(disk_error("mbr", "the extended partition EBR chain loops"));
        }
        visited.push(current);
        let offset = current
            .checked_mul(SECTOR as u64)
            .and_then(|offset| usize::try_from(offset).ok())
            .ok_or_else(|| disk_error("mbr", "an EBR offset overflows"))?;
        let sector = input.get(offset..offset + SECTOR).ok_or_else(|| {
            disk_error(
                "mbr",
                "an extended partition EBR lies past the end of the image",
            )
        })?;
        if sector[510..512] != MBR_SIGNATURE {
            return Err(disk_error(
                "mbr",
                "an extended partition EBR lacks the 0x55AA signature",
            ));
        }
        let logical = raw_mbr_entry(sector, 0);
        if logical.kind != 0 && logical.sectors != 0 {
            let logical_start = current
                .checked_add(logical.start_lba)
                .ok_or_else(|| disk_error("mbr", "a logical partition offset overflows"))?;
            partitions.push(MbrPartition {
                status: logical.status,
                kind: logical.kind,
                start_lba: logical_start,
                sectors: logical.sectors,
            });
        }
        let link = raw_mbr_entry(sector, 1);
        if link.kind == 0 || link.sectors == 0 {
            return Ok(());
        }
        current = extended_base
            .checked_add(link.start_lba)
            .ok_or_else(|| disk_error("mbr", "the EBR chain offset overflows"))?;
    }
    Err(disk_error(
        "mbr",
        "the extended partition has too many logical partitions",
    ))
}

fn gpt_type_for_mbr(kind: u8) -> ([u8; 16], &'static str) {
    match kind {
        0xEF => (EFI_SYSTEM, "EFI System"),
        0x83 => (LINUX_FS, "Linux filesystem"),
        0x82 => (LINUX_SWAP, "Linux swap"),
        0x8E => (LINUX_LVM, "Linux LVM"),
        0xFD => (LINUX_RAID, "Linux RAID"),
        0xAF => (APPLE_HFS, "Apple HFS"),
        0x27 => (MS_RESERVED, "Microsoft reserved"),
        0xDA => (BASIC_DATA, "Non-Filesystem Data"),
        0x01 | 0x04 | 0x06 | 0x07 | 0x0B | 0x0C | 0x0E | 0x42 => {
            (BASIC_DATA, "Microsoft basic data")
        }
        _ => (BASIC_DATA, "Microsoft basic data"),
    }
}

fn mbr_type_for_gpt(type_guid: &[u8; 16]) -> u8 {
    if *type_guid == EFI_SYSTEM {
        0xEF
    } else if *type_guid == LINUX_FS {
        0x83
    } else if *type_guid == LINUX_SWAP {
        0x82
    } else if *type_guid == LINUX_LVM {
        0x8E
    } else if *type_guid == LINUX_RAID {
        0xFD
    } else if *type_guid == APPLE_HFS || *type_guid == APPLE_APFS {
        0xAF
    } else if *type_guid == MS_RESERVED {
        0x27
    } else if *type_guid == BIOS_BOOT {
        0xDA
    } else {
        0x07
    }
}

fn encode_utf16_name(name: &str, output: &mut [u8]) {
    output.fill(0);
    for (index, unit) in name.encode_utf16().take(36).enumerate() {
        output[index * 2..index * 2 + 2].copy_from_slice(&unit.to_le_bytes());
    }
}

fn chs(lba: u64) -> [u8; 3] {
    let heads = 255u64;
    let sectors = 63u64;
    let max_cyl = 1024u64;
    let cylinder = lba / (heads * sectors);
    if cylinder >= max_cyl {
        return [0xFE, 0xFF, 0xFF];
    }
    let head = (lba / sectors) % heads;
    let sector = (lba % sectors) + 1;
    [
        head as u8,
        ((sector & 0x3F) | ((cylinder >> 2) & 0xC0)) as u8,
        (cylinder & 0xFF) as u8,
    ]
}

fn mbr_to_gpt(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let table = parse_mbr(input)?;
    if table.partitions.len() > GPT_ENTRIES {
        return Err(disk_error(
            "mbr",
            format!(
                "the MBR has {} partitions, more than the {GPT_ENTRIES} GPT entries",
                table.partitions.len()
            ),
        ));
    }
    let max_end = table
        .partitions
        .iter()
        .map(|partition| partition.start_lba.saturating_add(partition.sectors))
        .max()
        .unwrap_or(0);
    let table_only = input.len() == SECTOR;
    let disk_sectors = if table_only {
        let sectors = (max_end + GPT_ENTRY_SECTORS + 1).max(2 * (GPT_ENTRY_SECTORS + 2));
        if sectors.saturating_mul(SECTOR as u64) > MAX_DISK_BYTES {
            return Err(disk_error(
                "mbr",
                "the MBR's partitions extend too far for a synthesized GPT image; supply the full disk image",
            ));
        }
        sectors
    } else {
        let total_sectors = (input.len().div_ceil(SECTOR)) as u64;
        if max_end > total_sectors {
            return Err(disk_error(
                "mbr",
                "a partition extends past the end of the disk image",
            ));
        }
        for partition in &table.partitions {
            if partition.start_lba < 34 {
                return Err(disk_error(
                    "mbr",
                    format!(
                        "partition at LBA {} starts inside the GPT header area (LBA 1-33); \
                         GPT needs those sectors for its header and entries",
                        partition.start_lba
                    ),
                ));
            }
        }
        total_sectors
            .max(max_end + GPT_ENTRY_SECTORS + 1)
            .max(2 * (GPT_ENTRY_SECTORS + 2))
    };
    let disk_bytes = usize::try_from(disk_sectors * SECTOR as u64)
        .map_err(|_| disk_error("gpt", "the output disk is too large for this platform"))?;
    if disk_bytes > MAX_DISK_BYTES as usize {
        return Err(disk_error(
            "gpt",
            "the converted GPT image exceeds the in-memory disk limit",
        ));
    }
    let mut output = if table_only {
        vec![0u8; disk_bytes]
    } else {
        let mut output = input.to_vec();
        output.resize(disk_bytes, 0);
        output
    };
    let last_lba = disk_sectors - 1;

    // Protective MBR.
    output[..440].copy_from_slice(&table.boot_code);
    output[440..444].copy_from_slice(&table.disk_signature);
    output[444..446].fill(0);
    output[446..510].fill(0);
    output[446] = 0x00;
    output[447..450].copy_from_slice(&chs(1));
    output[450] = 0xEE;
    output[451..454].copy_from_slice(&chs(last_lba));
    put_u32(&mut output, 454, 1);
    put_u32(&mut output, 458, last_lba.min(u64::from(u32::MAX)) as u32);
    output[510..512].copy_from_slice(&MBR_SIGNATURE);

    let seed = u64::from(le32(&table.disk_signature, 0))
        ^ (max_end.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        ^ ((table.partitions.len() as u64) << 32);
    let disk_guid = derived_guid(seed, 0xD15C_6001);
    let mut entries = vec![0u8; GPT_ENTRY_BYTES];
    for (index, partition) in table.partitions.iter().enumerate() {
        let (type_guid, name) = gpt_type_for_mbr(partition.kind);
        let entry = &mut entries[index * GPT_ENTRY_SIZE..(index + 1) * GPT_ENTRY_SIZE];
        entry[..16].copy_from_slice(&type_guid);
        let unique = derived_guid(
            seed ^ partition.start_lba.rotate_left(17),
            index as u64 + 0x1000,
        );
        entry[16..32].copy_from_slice(&unique);
        put_u64(entry, 32, partition.start_lba);
        put_u64(entry, 40, partition.start_lba + partition.sectors - 1);
        let attributes = if partition.status & 0x80 != 0 {
            1u64 << 2
        } else {
            0
        };
        put_u64(entry, 48, attributes);
        encode_utf16_name(name, &mut entry[56..128]);
    }
    let entries_crc = crc32(&entries);

    let mut header = [0u8; GPT_HEADER_SIZE];
    header[..8].copy_from_slice(GPT_SIGNATURE);
    put_u32(&mut header, 8, 0x0001_0000);
    put_u32(&mut header, 12, GPT_HEADER_SIZE as u32);
    put_u64(&mut header, 24, 1);
    put_u64(&mut header, 32, last_lba);
    put_u64(&mut header, 40, 34);
    put_u64(&mut header, 48, last_lba - GPT_ENTRY_SECTORS - 1);
    header[56..72].copy_from_slice(&disk_guid);
    put_u64(&mut header, 72, 2);
    put_u32(&mut header, 80, GPT_ENTRIES as u32);
    put_u32(&mut header, 84, GPT_ENTRY_SIZE as u32);
    put_u32(&mut header, 88, entries_crc);
    let header_crc = crc32(&header);
    put_u32(&mut header, 16, header_crc);

    output[SECTOR..SECTOR + GPT_HEADER_SIZE].copy_from_slice(&header);
    let entries_offset = 2 * SECTOR;
    output[entries_offset..entries_offset + GPT_ENTRY_BYTES].copy_from_slice(&entries);

    let backup_entries_lba = last_lba - GPT_ENTRY_SECTORS;
    let backup_entries_offset = backup_entries_lba as usize * SECTOR;
    output[backup_entries_offset..backup_entries_offset + GPT_ENTRY_BYTES]
        .copy_from_slice(&entries);
    let mut backup_header = header;
    put_u64(&mut backup_header, 24, last_lba);
    put_u64(&mut backup_header, 32, 1);
    put_u64(&mut backup_header, 72, backup_entries_lba);
    put_u32(&mut backup_header, 16, 0);
    let backup_crc = crc32(&backup_header);
    put_u32(&mut backup_header, 16, backup_crc);
    let backup_header_offset = last_lba as usize * SECTOR;
    output[backup_header_offset..backup_header_offset + GPT_HEADER_SIZE]
        .copy_from_slice(&backup_header);
    Ok(output)
}

struct GptPartition {
    type_guid: [u8; 16],
    first_lba: u64,
    last_lba: u64,
    attributes: u64,
}

struct ParsedGpt {
    header_offset: usize,
    backup_lba: u64,
    partitions: Vec<GptPartition>,
}

fn parse_gpt(input: &[u8]) -> Result<ParsedGpt, ConvertError> {
    let header_offset = if input.len() >= 1024 && &input[512..520] == GPT_SIGNATURE {
        512
    } else if input.len() >= GPT_HEADER_SIZE && &input[..8] == GPT_SIGNATURE {
        0
    } else {
        return Err(disk_error(
            "gpt",
            "no GPT header (\"EFI PART\") was found at LBA 1",
        ));
    };
    let header_end = header_offset + GPT_HEADER_SIZE;
    if input.len() < header_end {
        return Err(disk_error("gpt", "the GPT header is truncated"));
    }
    let header_size = le32(input, header_offset + 12) as usize;
    if !(GPT_HEADER_SIZE..=SECTOR).contains(&header_size)
        || header_offset + header_size > input.len()
    {
        return Err(disk_error("gpt", "the GPT header size is invalid"));
    }
    let mut header_bytes = input[header_offset..header_offset + header_size].to_vec();
    let stored_crc = le32(&header_bytes, 16);
    header_bytes[16..20].fill(0);
    if crc32(&header_bytes) != stored_crc {
        return Err(disk_error("gpt", "the GPT header checksum is invalid"));
    }
    let backup_lba = le64(input, header_offset + 32);
    let entry_lba = le64(input, header_offset + 72);
    let entry_count = le32(input, header_offset + 80) as usize;
    let entry_size = le32(input, header_offset + 84) as usize;
    let entries_crc = le32(input, header_offset + 88);
    if entry_count == 0 || entry_count > 1024 || !(GPT_ENTRY_SIZE..=4096).contains(&entry_size) {
        return Err(disk_error(
            "gpt",
            "the GPT partition entry table geometry is invalid",
        ));
    }
    let entries_bytes = entry_count
        .checked_mul(entry_size)
        .ok_or_else(|| disk_error("gpt", "the GPT partition entry table size overflows"))?;
    let entries_offset = usize::try_from(
        entry_lba
            .checked_mul(SECTOR as u64)
            .ok_or_else(|| disk_error("gpt", "the GPT partition entry offset overflows"))?,
    )
    .map_err(|_| disk_error("gpt", "the GPT partition entry offset overflows"))?;
    let entries = input
        .get(entries_offset..entries_offset + entries_bytes)
        .ok_or_else(|| disk_error("gpt", "the GPT partition entry table is truncated"))?;
    if crc32(entries) != entries_crc {
        return Err(disk_error(
            "gpt",
            "the GPT partition entry checksum is invalid",
        ));
    }
    let mut partitions = Vec::new();
    for index in 0..entry_count {
        let entry = &entries[index * entry_size..index * entry_size + GPT_ENTRY_SIZE];
        let type_guid: [u8; 16] = entry[..16].try_into().expect("sixteen bytes");
        if type_guid.iter().all(|&byte| byte == 0) {
            continue;
        }
        let first_lba = le64(entry, 32);
        let last_lba = le64(entry, 40);
        if first_lba > last_lba {
            return Err(disk_error(
                "gpt",
                "a GPT partition has its end before its start",
            ));
        }
        partitions.push(GptPartition {
            type_guid,
            first_lba,
            last_lba,
            attributes: le64(entry, 48),
        });
    }
    Ok(ParsedGpt {
        header_offset,
        backup_lba,
        partitions,
    })
}

fn gpt_to_mbr(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let gpt = parse_gpt(input)?;
    if gpt.partitions.len() > 4 {
        return Err(disk_error(
            "gpt",
            format!(
                "the GPT has {} partitions; MBR supports at most 4 primary partitions",
                gpt.partitions.len()
            ),
        ));
    }
    for (index, partition) in gpt.partitions.iter().enumerate() {
        if partition.last_lba > u64::from(u32::MAX) {
            return Err(disk_error(
                "mbr",
                format!(
                    "partition {} ends at LBA {}, past the 2 TiB MBR limit",
                    index + 1,
                    partition.last_lba
                ),
            ));
        }
    }
    let full_disk = gpt.header_offset == 512 && input.len() > 34 * SECTOR;
    let mut output = if full_disk {
        let mut bytes = input.to_vec();
        let padded = bytes.len().div_ceil(SECTOR) * SECTOR;
        bytes.resize(padded, 0);
        bytes
    } else {
        vec![0u8; SECTOR]
    };
    if full_disk {
        for partition in &gpt.partitions {
            if partition.first_lba < 34 {
                return Err(disk_error(
                    "mbr",
                    format!(
                        "partition at LBA {} starts inside the GPT header area (LBA 1-33), \
                         which MBR conversion clears",
                        partition.first_lba
                    ),
                ));
            }
        }
        if output.len() >= 34 * SECTOR {
            output[SECTOR..34 * SECTOR].fill(0);
        }
        let backup_entries_lba = gpt.backup_lba.saturating_sub(GPT_ENTRY_SECTORS);
        if let Ok(start) = usize::try_from(backup_entries_lba.saturating_mul(SECTOR as u64)) {
            if start < output.len() {
                let end = usize::try_from(
                    gpt.backup_lba
                        .saturating_add(1)
                        .saturating_mul(SECTOR as u64),
                )
                .unwrap_or(output.len())
                .min(output.len());
                output[start..end].fill(0);
            }
        }
    }
    let boot_code: [u8; 440] = if gpt.header_offset == 512 && input.len() >= 440 {
        input[..440].try_into().expect("440 bytes")
    } else {
        [0u8; 440]
    };
    output[..440].copy_from_slice(&boot_code);
    output[444..446].fill(0);
    output[446..510].fill(0);
    for (index, partition) in gpt.partitions.iter().enumerate() {
        let entry = 446 + index * 16;
        let sectors = partition.last_lba - partition.first_lba + 1;
        output[entry] = if partition.attributes & (1 << 2) != 0 {
            0x80
        } else {
            0x00
        };
        output[entry + 1..entry + 4].copy_from_slice(&chs(partition.first_lba));
        output[entry + 4] = mbr_type_for_gpt(&partition.type_guid);
        output[entry + 5..entry + 8].copy_from_slice(&chs(partition.last_lba));
        put_u32(&mut output, entry + 8, partition.first_lba as u32);
        put_u32(&mut output, entry + 12, sectors as u32);
    }
    output[510..512].copy_from_slice(&MBR_SIGNATURE);
    Ok(output)
}

pub(crate) fn is_partition_extension(extension: &str) -> bool {
    matches!(extension, "mbr" | "gpt")
}

pub(crate) fn is_partition_target(target: OutputFormat) -> bool {
    matches!(target, OutputFormat::Mbr | OutputFormat::Gpt)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    let bytes = match (extension, target) {
        ("mbr", OutputFormat::Gpt) => mbr_to_gpt(input)?,
        ("gpt", OutputFormat::Mbr) => gpt_to_mbr(input)?,
        _ => return Ok(None),
    };
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_mbr() -> Vec<u8> {
        let mut mbr = vec![0u8; 512];
        mbr[..4].copy_from_slice(b"BOOT");
        mbr[440..444].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        // FAT32 partition at LBA 2048, 8192 sectors.
        mbr[446] = 0x80;
        mbr[450] = 0x0C;
        put_u32(&mut mbr, 454, 2048);
        put_u32(&mut mbr, 458, 8192);
        // Linux partition at LBA 10240, 4096 sectors.
        mbr[462 + 4] = 0x83;
        put_u32(&mut mbr, 462 + 8, 10240);
        put_u32(&mut mbr, 462 + 12, 4096);
        mbr[510..512].copy_from_slice(&MBR_SIGNATURE);
        mbr
    }

    fn sample_disk_with_mbr() -> Vec<u8> {
        let mbr = sample_mbr();
        let mut disk = vec![0u8; (10240 + 4096) * 512];
        disk[..512].copy_from_slice(&mbr);
        disk[2048 * 512..2048 * 512 + 9].copy_from_slice(b"FAT32DATA");
        disk[10240 * 512..10240 * 512 + 9].copy_from_slice(b"LINUXDATA");
        disk
    }

    #[test]
    fn mbr_table_only_to_gpt_round_trips() {
        let mbr = sample_mbr();
        let gpt = mbr_to_gpt(&mbr).unwrap();
        assert_eq!(&gpt[512..520], b"EFI PART");
        assert_eq!(&gpt[0..4], b"BOOT");
        assert_eq!(gpt[446 + 4], 0xEE);
        let parsed = parse_gpt(&gpt).unwrap();
        assert_eq!(parsed.partitions.len(), 2);
        assert_eq!(parsed.partitions[0].first_lba, 2048);
        assert_eq!(parsed.partitions[0].last_lba, 2048 + 8191);
        assert_eq!(parsed.partitions[1].first_lba, 10240);
        assert_eq!(parsed.partitions[1].last_lba, 10240 + 4095);
        assert_eq!(parsed.partitions[0].type_guid, BASIC_DATA);
        assert_eq!(parsed.partitions[1].type_guid, LINUX_FS);
        // The backup header sits at the last LBA and validates.
        let last = gpt.len() / 512 - 1;
        assert_eq!(&gpt[last * 512..last * 512 + 8], b"EFI PART");
        let mut backup = gpt[last * 512..last * 512 + 92].to_vec();
        backup[16..20].fill(0);
        assert_eq!(crc32(&backup), le32(&gpt, last * 512 + 16));
    }

    #[test]
    fn mbr_disk_image_to_gpt_preserves_data_and_gpt_to_mbr_round_trips() {
        let disk = sample_disk_with_mbr();
        let gpt = mbr_to_gpt(&disk).unwrap();
        assert_eq!(&gpt[2048 * 512..2048 * 512 + 9], b"FAT32DATA");
        assert_eq!(&gpt[10240 * 512..10240 * 512 + 9], b"LINUXDATA");
        let mbr = gpt_to_mbr(&gpt).unwrap();
        assert_eq!(mbr.len(), gpt.len());
        assert_eq!(&mbr[2048 * 512..2048 * 512 + 9], b"FAT32DATA");
        assert_eq!(&mbr[10240 * 512..10240 * 512 + 9], b"LINUXDATA");
        assert_eq!(mbr[446], 0x80);
        assert_eq!(mbr[450], 0x07);
        assert_eq!(le32(&mbr, 454), 2048);
        assert_eq!(le32(&mbr, 458), 8192);
        assert_eq!(mbr[462 + 4], 0x83);
        assert_eq!(le32(&mbr, 462 + 8), 10240);
        assert_eq!(le32(&mbr, 462 + 12), 4096);
        // The old GPT structures are cleared.
        assert!(mbr[512..34 * 512].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn gpt_rejects_more_than_four_partitions_for_mbr() {
        let mut mbr = vec![0u8; 512];
        mbr[510..512].copy_from_slice(&MBR_SIGNATURE);
        // Build a disk image with five partitions by editing GPT entries.
        let disk = sample_disk_with_mbr();
        let mut gpt = mbr_to_gpt(&disk).unwrap();
        let mut entries = vec![0u8; GPT_ENTRY_BYTES];
        for index in 0..5 {
            let entry = &mut entries[index * GPT_ENTRY_SIZE..(index + 1) * GPT_ENTRY_SIZE];
            entry[..16].copy_from_slice(&BASIC_DATA);
            put_u64(entry, 32, 2048 + index as u64 * 1024);
            put_u64(entry, 40, 2048 + index as u64 * 1024 + 1023);
        }
        let entries_crc = crc32(&entries);
        gpt[1024..1024 + GPT_ENTRY_BYTES].copy_from_slice(&entries);
        put_u32(&mut gpt, 512 + 88, entries_crc);
        let mut header = gpt[512..512 + 92].to_vec();
        header[16..20].fill(0);
        let header_crc = crc32(&header);
        put_u32(&mut header, 16, header_crc);
        gpt[512..512 + 92].copy_from_slice(&header);
        let error = gpt_to_mbr(&gpt).unwrap_err().to_string();
        assert!(error.contains("at most 4 primary"), "{error}");
    }

    #[test]
    fn mbr_to_gpt_rejects_partition_in_header_area() {
        let mut mbr = vec![0u8; 512];
        mbr[446 + 4] = 0x83;
        put_u32(&mut mbr, 446 + 8, 10);
        put_u32(&mut mbr, 446 + 12, 100);
        mbr[510..512].copy_from_slice(&MBR_SIGNATURE);
        let mut disk = vec![0u8; 4096 * 512];
        disk[..512].copy_from_slice(&mbr);
        let error = mbr_to_gpt(&disk).unwrap_err().to_string();
        assert!(error.contains("GPT header area"), "{error}");
    }
}

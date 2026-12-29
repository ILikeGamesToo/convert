// SPDX-License-Identifier: GPL-2.0-or-later

//! Filesystem images read in pure Rust.
//!
//! The site's 7-Zip handler lists APFS, CramFS, ext, FAT, HFS, NTFS, SquashFS and
//! UDF as input-only archive formats: converting one extracts its files and
//! re-packs them into the chosen archive target, exactly like an ISO image.
//! None of the readers here needs a kernel driver, a FUSE mount, an external
//! binary or a C library. Every entry goes through [`MemberSink`], so the same
//! path-safety, duplicate-name, entry-count and byte limits apply as for ZIP,
//! TAR, RAR and 7z.

use crate::archive::MAX_ARCHIVE_ENTRY_BYTES;
use crate::archive_readers::MemberSink;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use ntfs::NtfsReadSeek;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

const MAX_DEPTH: usize = 64;

fn decoder_error(format: &'static str, error: impl std::fmt::Display) -> ConvertError {
    ConvertError::ArchiveDecoder {
        format,
        message: error.to_string(),
    }
}

fn check_declared_size(size: u64) -> Result<(), ConvertError> {
    if size > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_ENTRY_BYTES,
        });
    }
    Ok(())
}

fn push_limited(sink: &mut MemberSink, name: &str, data: Vec<u8>) -> Result<(), ConvertError> {
    if data.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
        return Err(ConvertError::ArchiveTooLarge {
            max: MAX_ARCHIVE_ENTRY_BYTES,
        });
    }
    sink.push(name, data)
}

fn join_name(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}/{name}")
    }
}

/// Whether `bytes` carry the magic of one of the filesystem images this module
/// reads. The check is magic-only and conservative: ext, FAT and HFS+ signatures
/// sit inside a larger header, so each requires the surrounding fields a real
/// superblock has.
pub(crate) fn is_filesystem_image(bytes: &[u8]) -> bool {
    is_squashfs(bytes)
        || is_cramfs(bytes)
        || is_apfs(bytes)
        || is_ntfs(bytes)
        || is_hfs(bytes)
        || is_ext(bytes)
        || is_fat(bytes)
        || is_udf(bytes)
}

fn is_squashfs(bytes: &[u8]) -> bool {
    bytes.starts_with(b"hsqs") || bytes.starts_with(b"sqsh")
}

fn is_cramfs(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && (u32::from_le_bytes(bytes[0..4].try_into().expect("four bytes")) == 0x28cd_3d45
            || u32::from_be_bytes(bytes[0..4].try_into().expect("four bytes")) == 0x28cd_3d45)
}

fn is_apfs(bytes: &[u8]) -> bool {
    bytes.len() >= 36 && &bytes[32..36] == b"NXSB"
}

fn is_ntfs(bytes: &[u8]) -> bool {
    bytes.len() >= 11 && &bytes[3..11] == b"NTFS    "
}

fn is_hfs(bytes: &[u8]) -> bool {
    if bytes.len() >= 1028
        && (&bytes[1024..1028] == b"H+\0\x04" || &bytes[1024..1028] == b"HX\0\x05")
    {
        return true;
    }
    // A classic HFS wrapper (signature `BD`) is accepted when it carries an
    // embedded HFS+ volume, matching 7-Zip's HFS handler.
    bytes.len() >= 1024 + 130
        && &bytes[1024..1026] == b"BD"
        && &bytes[1024 + 124..1024 + 126] == b"H+"
}

fn is_ext(bytes: &[u8]) -> bool {
    if bytes.len() < 1082 {
        return false;
    }
    let magic = &bytes[1080..1082];
    if magic != [0x53, 0xEF] {
        return false;
    }
    // s_inodes_count and s_log_block_size keep a stray 0xEF53 in another
    // container from being taken for an ext superblock.
    let inodes = u32::from_le_bytes(bytes[1024..1028].try_into().expect("four bytes"));
    let log_block_size =
        u32::from_le_bytes(bytes[1024 + 24..1024 + 28].try_into().expect("four bytes"));
    inodes != 0 && log_block_size <= 6
}

fn is_fat(bytes: &[u8]) -> bool {
    if bytes.len() < 512 || bytes[510] != 0x55 || bytes[511] != 0xAA {
        return false;
    }
    if !matches!(bytes[0], 0xEB | 0xE9) {
        return false;
    }
    let fat_type = |offset: usize| bytes.get(offset..offset + 3) == Some(b"FAT");
    let oem = &bytes[3..11];
    fat_type(54) || fat_type(82) || oem == b"MSDOS5.0" || oem == b"mkfs.fat" || oem == b"MSWIN4.1"
}

fn is_udf(bytes: &[u8]) -> bool {
    for sector in 16_usize..32 {
        let start = sector * 2048 + 1;
        let Some(identifier) = bytes.get(start..start + 5) else {
            break;
        };
        if identifier == b"NSR02" || identifier == b"NSR03" {
            return true;
        }
        if identifier == b"TEA01" {
            break;
        }
    }
    false
}

/// Dispatches the eight filesystem image formats this module owns. Returns
/// `None` when neither the magic nor the extension names one of them.
pub(crate) fn extract_known(
    input_name: &str,
    input: &[u8],
) -> Option<Result<Vec<ConvertedFile>, ConvertError>> {
    let lower = input_name.to_ascii_lowercase();
    let extension = lower.rsplit('.').next().unwrap_or_default();
    if is_ext(input) {
        return Some(extract_ext(input));
    }
    if is_fat(input) {
        return Some(extract_fat(input));
    }
    if is_ntfs(input) {
        return Some(extract_ntfs(input));
    }
    if is_hfs(input) {
        return Some(extract_hfs(input));
    }
    if is_apfs(input) {
        return Some(extract_apfs(input));
    }
    if is_cramfs(input) {
        return Some(extract_cramfs(input));
    }
    if is_squashfs(input) {
        return Some(extract_squashfs(input));
    }
    // A hybrid ISO/UDF image keeps the ISO 9660 tree when it is named `.iso`
    // and uses the UDF tree when it is named `.udf`.
    if is_udf(input) && extension != "iso" {
        return Some(extract_udf(input));
    }
    match extension {
        "ext" => Some(extract_ext(input)),
        "fat" => Some(extract_fat(input)),
        "ntfs" => Some(extract_ntfs(input)),
        "hfs" => Some(extract_hfs(input)),
        "apfs" => Some(extract_apfs(input)),
        "cramfs" => Some(extract_cramfs(input)),
        "squashfs" => Some(extract_squashfs(input)),
        "udf" => Some(extract_udf(input)),
        _ => None,
    }
}

struct ExtSlice(Vec<u8>);

impl ext4_view::Ext4Read for ExtSlice {
    fn read(
        &mut self,
        start_byte: u64,
        dst: &mut [u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let start = usize::try_from(start_byte).map_err(|_| "read offset out of range")?;
        let end = start
            .checked_add(dst.len())
            .ok_or("read offset out of range")?;
        let slice = self
            .0
            .get(start..end)
            .ok_or("read past the end of the ext image")?;
        dst.copy_from_slice(slice);
        Ok(())
    }
}

fn extract_ext(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let fs = ext4_view::Ext4::load(Box::new(ExtSlice(input.to_vec())))
        .map_err(|error| decoder_error("ext", error))?;
    let mut sink = MemberSink::default();
    walk_ext(&fs, ext4_view::Path::ROOT, "", 0, &mut sink)?;
    sink.finish()
}

fn walk_ext(
    fs: &ext4_view::Ext4,
    dir: ext4_view::Path<'_>,
    prefix: &str,
    depth: usize,
    sink: &mut MemberSink,
) -> Result<(), ConvertError> {
    if depth > MAX_DEPTH {
        return Err(decoder_error("ext", "directory nesting is too deep"));
    }
    let entries = fs
        .read_dir(dir)
        .map_err(|error| decoder_error("ext", error))?;
    for entry in entries {
        let entry = entry.map_err(|error| decoder_error("ext", error))?;
        let name = entry.file_name().display().to_string();
        if name == "." || name == ".." || name.is_empty() {
            continue;
        }
        let rel = join_name(prefix, &name);
        let file_type = entry
            .file_type()
            .map_err(|error| decoder_error("ext", error))?;
        if file_type.is_dir() {
            let child = entry.path();
            walk_ext(fs, child.as_path(), &rel, depth + 1, sink)?;
        } else if file_type.is_regular_file() {
            let metadata = entry
                .metadata()
                .map_err(|error| decoder_error("ext", error))?;
            check_declared_size(metadata.len())?;
            let data = fs
                .read(entry.path().as_path())
                .map_err(|error| decoder_error("ext", error))?;
            push_limited(sink, &rel, data)?;
        }
    }
    Ok(())
}

/// A read-only in-memory disk for `fatfs`, whose API takes `Read + Write + Seek`
/// even for a read-only walk. Writes are accepted and discarded so dropping the
/// filesystem never tries to mark the input dirty.
struct ReadOnlyCursor<'a>(Cursor<&'a [u8]>);

impl Read for ReadOnlyCursor<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for ReadOnlyCursor<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.0.seek(position)
    }
}

impl Write for ReadOnlyCursor<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn extract_fat(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let fs = fatfs::FileSystem::new(ReadOnlyCursor(Cursor::new(input)), fatfs::FsOptions::new())
        .map_err(|error| decoder_error("FAT", error))?;
    let mut sink = MemberSink::default();
    walk_fat(&fs.root_dir(), "", 0, &mut sink)?;
    sink.finish()
}

fn walk_fat<T: fatfs::ReadWriteSeek>(
    dir: &fatfs::Dir<'_, T>,
    prefix: &str,
    depth: usize,
    sink: &mut MemberSink,
) -> Result<(), ConvertError> {
    if depth > MAX_DEPTH {
        return Err(decoder_error("FAT", "directory nesting is too deep"));
    }
    for entry in dir.iter() {
        let entry = entry.map_err(|error| decoder_error("FAT", error))?;
        if entry
            .attributes()
            .contains(fatfs::FileAttributes::VOLUME_ID)
        {
            continue;
        }
        let name = entry.file_name();
        if name == "." || name == ".." || name.is_empty() {
            continue;
        }
        let rel = join_name(prefix, &name);
        if entry.is_dir() {
            walk_fat(&entry.to_dir(), &rel, depth + 1, sink)?;
        } else if entry.is_file() {
            check_declared_size(entry.len())?;
            let file = entry.to_file();
            let mut data = Vec::new();
            file.take(MAX_ARCHIVE_ENTRY_BYTES + 1)
                .read_to_end(&mut data)
                .map_err(|error| decoder_error("FAT", error))?;
            push_limited(sink, &rel, data)?;
        }
    }
    Ok(())
}

fn is_ntfs_metadata_name(at_root: bool, name: &str) -> bool {
    at_root
        && matches!(
            name,
            "$MFT"
                | "$MFTMirr"
                | "$LogFile"
                | "$Volume"
                | "$AttrDef"
                | "$Bitmap"
                | "$Boot"
                | "$BadClus"
                | "$Secure"
                | "$UpCase"
                | "$Extend"
        )
}

fn extract_ntfs(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    if input.len() < 512 || !is_ntfs(input) || input[510..512] != [0x55, 0xAA] {
        return Err(decoder_error("NTFS", "missing NTFS boot sector"));
    }
    // `ntfs` 0.4 turns a truncated binrw parse into `unreachable!()`, so a
    // damaged image must not be allowed to unwind out of the reader.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| extract_ntfs_inner(input))) {
        Ok(result) => result,
        Err(_) => Err(decoder_error("NTFS", "the NTFS image could not be parsed")),
    }
}

fn extract_ntfs_inner(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut cursor = Cursor::new(input);
    let mut ntfs = ntfs::Ntfs::new(&mut cursor).map_err(|error| decoder_error("NTFS", error))?;
    ntfs.read_upcase_table(&mut cursor)
        .map_err(|error| decoder_error("NTFS", error))?;
    let root = ntfs
        .root_directory(&mut cursor)
        .map_err(|error| decoder_error("NTFS", error))?;
    let mut sink = MemberSink::default();
    walk_ntfs(&ntfs, &root, "", 0, &mut cursor, &mut sink)?;
    sink.finish()
}

fn walk_ntfs(
    ntfs: &ntfs::Ntfs,
    file: &ntfs::NtfsFile<'_>,
    prefix: &str,
    depth: usize,
    fs: &mut Cursor<&[u8]>,
    sink: &mut MemberSink,
) -> Result<(), ConvertError> {
    if depth > MAX_DEPTH {
        return Err(decoder_error("NTFS", "directory nesting is too deep"));
    }
    let index = file
        .directory_index(fs)
        .map_err(|error| decoder_error("NTFS", error))?;
    let mut entries = index.entries();
    while let Some(entry) = entries.next(fs) {
        let entry = entry.map_err(|error| decoder_error("NTFS", error))?;
        let Some(file_name) = entry.key() else {
            continue;
        };
        let file_name = file_name.map_err(|error| decoder_error("NTFS", error))?;
        if file_name.namespace() == ntfs::structured_values::NtfsFileNamespace::Dos {
            continue;
        }
        let name = file_name.name().to_string_lossy();
        if name == "." || name == ".." || name.is_empty() {
            continue;
        }
        if is_ntfs_metadata_name(prefix.is_empty(), &name) {
            continue;
        }
        let rel = join_name(prefix, &name);
        let child = entry
            .to_file(ntfs, fs)
            .map_err(|error| decoder_error("NTFS", error))?;
        if file_name.is_directory() {
            walk_ntfs(ntfs, &child, &rel, depth + 1, fs, sink)?;
            continue;
        }
        let data = match child.data(fs, "") {
            Some(item) => {
                let item = item.map_err(|error| decoder_error("NTFS", error))?;
                let attribute = item
                    .to_attribute()
                    .map_err(|error| decoder_error("NTFS", error))?;
                let mut value = attribute
                    .value(fs)
                    .map_err(|error| decoder_error("NTFS", error))?;
                check_declared_size(value.len())?;
                let mut data =
                    Vec::with_capacity(usize::try_from(value.len().min(64 * 1024)).unwrap_or(0));
                let mut buf = [0_u8; 64 * 1024];
                loop {
                    let read = value
                        .read(fs, &mut buf)
                        .map_err(|error| decoder_error("NTFS", error))?;
                    if read == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..read]);
                    if data.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
                        return Err(ConvertError::ArchiveTooLarge {
                            max: MAX_ARCHIVE_ENTRY_BYTES,
                        });
                    }
                }
                data
            }
            None => Vec::new(),
        };
        push_limited(sink, &rel, data)?;
    }
    Ok(())
}

/// Returns the HFS+ volume bytes, unwrapping a classic HFS wrapper when the
/// image is one. A bare classic HFS volume is refused with a typed error.
fn hfs_volume_slice(input: &[u8]) -> Result<&[u8], ConvertError> {
    if input.len() >= 1028
        && (&input[1024..1028] == b"H+\0\x04" || &input[1024..1028] == b"HX\0\x05")
    {
        return Ok(input);
    }
    if input.len() >= 1024 + 130 && &input[1024..1026] == b"BD" {
        if &input[1024 + 124..1024 + 126] != b"H+" {
            return Err(decoder_error(
                "HFS+",
                "classic HFS volumes are not supported; only HFS+ and HFSX volumes (including HFS wrappers around HFS+) are read",
            ));
        }
        let mdb = &input[1024..];
        let block_size = u32::from_be_bytes(mdb[20..24].try_into().expect("four bytes")) as usize;
        let first_block_sector =
            u16::from_be_bytes(mdb[28..30].try_into().expect("two bytes")) as usize;
        let start_block = u16::from_be_bytes(mdb[126..128].try_into().expect("two bytes")) as usize;
        let offset = first_block_sector
            .checked_mul(512)
            .and_then(|base| {
                start_block
                    .checked_mul(block_size)
                    .and_then(|start| base.checked_add(start))
            })
            .ok_or_else(|| {
                decoder_error("HFS+", "the HFS wrapper's embedded volume offset overflows")
            })?;
        let embedded = input.get(offset..).ok_or_else(|| {
            decoder_error(
                "HFS+",
                "the HFS wrapper's embedded volume is past the end of the image",
            )
        })?;
        if embedded.len() >= 1028
            && (&embedded[1024..1028] == b"H+\0\x04" || &embedded[1024..1028] == b"HX\0\x05")
        {
            return Ok(embedded);
        }
        return Err(decoder_error(
            "HFS+",
            "the HFS wrapper does not contain an HFS+ or HFSX volume",
        ));
    }
    Err(decoder_error("HFS+", "missing HFS+ or HFSX volume header"))
}

fn extract_hfs(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let volume = hfs_volume_slice(input)?;
    let mut volume = hfsplus::HfsVolume::open(Cursor::new(volume))
        .map_err(|error| decoder_error("HFS+", error))?;
    volume.set_max_in_memory(Some(MAX_ARCHIVE_ENTRY_BYTES));
    let entries = volume
        .walk()
        .map_err(|error| decoder_error("HFS+", error))?;
    let mut sink = MemberSink::default();
    for item in entries {
        if item.entry.kind != hfsplus::EntryKind::File {
            continue;
        }
        let path = item
            .path_str()
            .map_err(|error| decoder_error("HFS+", error))?;
        let rel = path.trim_start_matches('/');
        if rel.is_empty() {
            continue;
        }
        check_declared_size(item.entry.size)?;
        let data = volume
            .read_file(&path)
            .map_err(|error| decoder_error("HFS+", error))?;
        push_limited(&mut sink, rel, data)?;
    }
    sink.finish()
}

fn extract_apfs(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut cursor = Cursor::new(input);
    let volumes =
        apfs::ApfsVolume::volumes(&mut cursor).map_err(|error| decoder_error("APFS", error))?;
    if volumes.is_empty() {
        return Err(decoder_error("APFS", "the container has no volumes"));
    }
    let multiple = volumes.len() > 1;
    let mut sink = MemberSink::default();
    for (position, volume_entry) in volumes.iter().enumerate() {
        let details = volume_entry
            .details
            .as_ref()
            .map_err(|error| decoder_error("APFS", error))?;
        if details.encrypted {
            return Err(decoder_error(
                "APFS",
                format!("volume {:?} is encrypted and cannot be read", details.name),
            ));
        }
        let prefix = if multiple {
            format!("Volume{}", position + 1)
        } else {
            String::new()
        };
        let mut volume = apfs::ApfsVolume::open_volume(Cursor::new(input), volume_entry.index)
            .map_err(|error| decoder_error("APFS", error))?;
        volume.set_max_in_memory(Some(MAX_ARCHIVE_ENTRY_BYTES));
        let entries = volume
            .walk()
            .map_err(|error| decoder_error("APFS", error))?;
        for item in entries {
            if item.entry.kind != apfs::EntryKind::File {
                continue;
            }
            let path = item
                .path_str()
                .map_err(|error| decoder_error("APFS", error))?;
            let rel = path.trim_start_matches('/');
            if rel.is_empty() {
                continue;
            }
            let name = join_name(&prefix, rel);
            check_declared_size(item.entry.size)?;
            let data = volume
                .read_file(&path)
                .map_err(|error| decoder_error("APFS", error))?;
            push_limited(&mut sink, &name, data)?;
        }
    }
    sink.finish()
}

fn extract_squashfs(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let fs = fs_squashfs::squashfs::SquashfsFilesystem::open(Cursor::new(input), 0)
        .map_err(|error| decoder_error("SquashFS", error))?;
    extract_disk_filesystem(fs, "SquashFS")
}

fn extract_cramfs(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let fs = fs_squashfs::cramfs::CramfsFilesystem::open(Cursor::new(input), 0)
        .map_err(|error| decoder_error("CramFS", error))?;
    extract_disk_filesystem(fs, "CramFS")
}

fn extract_disk_filesystem<F: disk_core::filesystem::Filesystem>(
    mut fs: F,
    format: &'static str,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let root = fs.root().map_err(|error| decoder_error(format, error))?;
    let mut sink = MemberSink::default();
    walk_disk(&mut fs, &root, "", 0, format, &mut sink)?;
    sink.finish()
}

fn walk_disk<F: disk_core::filesystem::Filesystem>(
    fs: &mut F,
    entry: &disk_core::entry::FileEntry,
    prefix: &str,
    depth: usize,
    format: &'static str,
    sink: &mut MemberSink,
) -> Result<(), ConvertError> {
    use disk_core::entry::EntryType;
    if depth > MAX_DEPTH {
        return Err(decoder_error(format, "directory nesting is too deep"));
    }
    let children = fs
        .list_directory(entry)
        .map_err(|error| decoder_error(format, error))?;
    for child in children {
        if child.name.is_empty() || child.name == "." || child.name == ".." {
            continue;
        }
        let rel = join_name(prefix, &child.name);
        match child.entry_type {
            EntryType::Directory => walk_disk(fs, &child, &rel, depth + 1, format, sink)?,
            EntryType::File => {
                check_declared_size(child.size)?;
                let limit = MAX_ARCHIVE_ENTRY_BYTES as usize + 1;
                let data = fs
                    .read_file(&child, limit)
                    .map_err(|error| decoder_error(format, error))?;
                push_limited(sink, &rel, data)?;
            }
            EntryType::Symlink | EntryType::Special => {}
        }
    }
    Ok(())
}

fn extract_udf(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut cursor = Cursor::new(input);
    let state = match udf_core::parse_udf_state_checked(&mut cursor) {
        Ok(Some(state)) => state,
        Ok(None) => return Err(decoder_error("UDF", "not a valid UDF volume")),
        Err(error) => return Err(decoder_error("UDF", error)),
    };
    let kind = match state.partition_kind {
        udf_core::UdfPartitionKind::Physical => None,
        udf_core::UdfPartitionKind::Virtual => Some("virtual (VAT)"),
        udf_core::UdfPartitionKind::Sparable => Some("sparable"),
        udf_core::UdfPartitionKind::Metadata => Some("metadata"),
        udf_core::UdfPartitionKind::Unknown => Some("unknown"),
    };
    if let Some(kind) = kind {
        return Err(decoder_error(
            "UDF",
            format!("{kind} partitions are not supported; only physical UDF partitions are read"),
        ));
    }
    let mut sink = MemberSink::default();
    walk_udf(&mut cursor, &state, state.root_fe_lba, "", 0, &mut sink)?;
    sink.finish()
}

fn walk_udf(
    cursor: &mut Cursor<&[u8]>,
    state: &udf_core::UdfState,
    fe_lba: u32,
    prefix: &str,
    depth: usize,
    sink: &mut MemberSink,
) -> Result<(), ConvertError> {
    if depth > MAX_DEPTH {
        return Err(decoder_error("UDF", "directory nesting is too deep"));
    }
    let entries =
        udf_core::read_dir_at_lba(cursor, state.block_size, state.partition_start, fe_lba)
            .ok_or_else(|| decoder_error("UDF", "could not read a directory File Entry"))?;
    for entry in entries {
        if entry.name.is_empty() || entry.name == "." || entry.name == ".." {
            continue;
        }
        let rel = join_name(prefix, &entry.name);
        if entry.is_dir {
            walk_udf(cursor, state, entry.fe_lba, &rel, depth + 1, sink)?;
        } else {
            check_declared_size(entry.size)?;
            let data = udf_core::read_fe_data(
                cursor,
                state.block_size,
                state.partition_start,
                entry.fe_lba,
            )
            .ok_or_else(|| decoder_error("UDF", format!("could not read {}", entry.name)))?;
            push_limited(sink, &rel, data)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{archive_entry_name, extract_archive};
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;

    const HELLO: &[u8] = b"hello from convert2it\n";
    const NOTE: &[u8] = b"nested note\n";

    fn fixture(name: &str) -> Vec<u8> {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        let raw = directory.join(name);
        if raw.exists() {
            return std::fs::read(raw).unwrap();
        }
        let compressed = std::fs::read(directory.join(format!("{name}.gz"))).unwrap();
        let mut decoder = flate2::read::GzDecoder::new(Cursor::new(compressed));
        let mut bytes = Vec::new();
        decoder.read_to_end(&mut bytes).unwrap();
        bytes
    }

    fn names_and_bytes(files: &[ConvertedFile]) -> Vec<(String, Vec<u8>)> {
        let mut entries: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|file| (archive_entry_name(&file.name), file.bytes.clone()))
            .collect();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        entries
    }

    fn expected(nested: bool) -> Vec<(String, Vec<u8>)> {
        let mut entries = if nested {
            vec![
                ("hello.txt".to_owned(), HELLO.to_vec()),
                ("nested/note.txt".to_owned(), NOTE.to_vec()),
            ]
        } else {
            vec![
                ("hello.txt".to_owned(), HELLO.to_vec()),
                ("note.txt".to_owned(), NOTE.to_vec()),
            ]
        };
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        entries
    }

    fn fixtures() -> Vec<(&'static str, &'static str, bool)> {
        vec![
            ("sample.ext", "sample.ext", true),
            ("sample.fat", "sample.fat", true),
            ("sample.ntfs", "sample.ntfs", false),
            ("sample.hfs", "sample.hfsplus", false),
            ("sample.apfs", "sample.apfs", true),
            ("sample.cramfs", "sample.cramfs", true),
            ("sample.udf", "sample.udf", true),
            ("sample.squashfs", "sample.squashfs", true),
            ("sample-xz.squashfs", "sample-xz.squashfs", true),
            ("sample-zstd.squashfs", "sample-zstd.squashfs", true),
            ("sample-lz4.squashfs", "sample-lz4.squashfs", true),
            ("sample-lzo.squashfs", "sample-lzo.squashfs", true),
        ]
    }

    #[test]
    fn extracts_every_filesystem_fixture() {
        for (input_name, fixture_name, nested) in fixtures() {
            let bytes = fixture(fixture_name);
            let files = extract_archive(input_name, &bytes).unwrap_or_else(|error| {
                panic!("{input_name} failed: {error:?}");
            });
            assert_eq!(names_and_bytes(&files), expected(nested), "{input_name}");
        }
    }

    #[test]
    fn converts_filesystem_images_to_archive_targets() {
        for (input_name, fixture_name, nested) in fixtures() {
            let bytes = fixture(fixture_name);
            for target in [OutputFormat::Zip, OutputFormat::Tar, OutputFormat::SevenZip] {
                let converted = convert_bytes(input_name, &bytes, target)
                    .unwrap_or_else(|error| panic!("{input_name} to {target:?}: {error:?}"));
                assert_eq!(converted.len(), 1, "{input_name} to {target:?}");
                let output = &converted[0];
                let output_name = output.name.to_string_lossy().into_owned();
                let unpacked = extract_archive(&output_name, &output.bytes)
                    .unwrap_or_else(|error| panic!("unpacking {output_name}: {error:?}"));
                assert_eq!(
                    names_and_bytes(&unpacked),
                    expected(nested),
                    "{input_name} to {target:?}"
                );
            }
        }
    }

    #[test]
    fn sniffs_every_filesystem_fixture() {
        for (input_name, fixture_name, _) in fixtures() {
            let bytes = fixture(fixture_name);
            assert!(is_filesystem_image(&bytes), "{input_name}");
            assert!(crate::archive::is_archive_bytes(&bytes), "{input_name}");
        }
        assert!(!is_filesystem_image(b"plain text"));
    }

    #[test]
    fn supports_hfsx_and_hfs_wrappers() {
        let mut hfsx = fixture("sample.hfsplus");
        hfsx[1024..1028].copy_from_slice(b"HX\0\x05");
        let files = extract_archive("sample.hfs", &hfsx).unwrap();
        assert_eq!(names_and_bytes(&files), expected(false));

        let embedded = fixture("sample.hfsplus");
        let offset = 2560_usize;
        let mut wrapper = vec![0_u8; offset];
        wrapper[1024..1026].copy_from_slice(b"BD");
        wrapper[1024 + 20..1024 + 24].copy_from_slice(&512_u32.to_be_bytes());
        wrapper[1024 + 28..1024 + 30].copy_from_slice(&4_u16.to_be_bytes());
        wrapper[1024 + 124..1024 + 126].copy_from_slice(b"H+");
        wrapper[1024 + 126..1024 + 128].copy_from_slice(&1_u16.to_be_bytes());
        wrapper[1024 + 128..1024 + 130].copy_from_slice(&64_u16.to_be_bytes());
        wrapper.extend_from_slice(&embedded);
        let files = extract_archive("sample.hfs", &wrapper).unwrap();
        assert_eq!(names_and_bytes(&files), expected(false));
    }

    #[test]
    fn rejects_classic_hfs_and_malformed_filesystem_images() {
        let mut classic = vec![0_u8; 1536];
        classic[1024..1026].copy_from_slice(b"BD");
        let error = extract_archive("classic.hfs", &classic).unwrap_err();
        assert!(matches!(
            error,
            ConvertError::ArchiveDecoder { format: "HFS+", .. }
        ));

        for extension in [
            "ext", "fat", "ntfs", "hfs", "apfs", "cramfs", "squashfs", "udf",
        ] {
            let name = format!("bad.{extension}");
            let result = extract_archive(&name, b"not a valid filesystem image");
            assert!(
                matches!(result, Err(ConvertError::ArchiveDecoder { .. })),
                "{name}: {result:?}"
            );
        }
    }

    #[test]
    fn keeps_hybrid_iso_udf_images_on_the_iso_path() {
        let udf = fixture("sample.udf");
        assert!(is_udf(&udf));
        assert!(extract_known("sample.udf", &udf).is_some());
        assert!(extract_known("sample.iso", &udf).is_none());
    }
}

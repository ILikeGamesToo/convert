// SPDX-License-Identifier: GPL-2.0-or-later

//! Partition tables (MBR/GPT) and virtual disk containers (VHD, VHDX, VMDK,
//! VDI, QCOW2, DMG).
//!
//! Every conversion is a container-to-container or partition-table-to-table
//! rewrite of one file: the logical disk bytes are streamed from the source
//! container into the target container, and no filesystem is interpreted.

mod dmg;
mod partition;
mod qcow;
mod vdi;
mod vhd;
mod vhdx;
mod vmdk;

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;
use std::io::{self, Read, Seek, SeekFrom};

/// In-memory output cap for containers that must materialize their logical
/// disk (currently DMG, whose writer takes a byte slice). The other writers
/// stream the source disk.
pub(crate) const MAX_DISK_BYTES: u64 = 1024 * 1024 * 1024;

/// The largest logical disk we will iterate over. This bounds the work for a
/// small sparse image that claims an enormous virtual size.
pub(crate) const MAX_VIRTUAL_DISK_BYTES: u64 = 64 * 1024 * 1024 * 1024;

pub(crate) const DISK_INPUT_EXTENSIONS: &[&str] =
    &["vhd", "vhdx", "vmdk", "vdi", "qcow", "qcow2", "dmg"];

pub(crate) fn disk_error(format: &str, message: impl Into<String>) -> ConvertError {
    ConvertError::Disk(format!("{format}: {}", message.into()))
}

/// Object-safe `Read + Seek` for the boxed source reader.
pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// A logical disk opened from one of the container readers.
pub(crate) struct OpenDisk<'a> {
    pub(crate) size: u64,
    pub(crate) reader: Box<dyn ReadSeek + 'a>,
}

/// Wraps a reader whose format size is not a multiple of 512 bytes, exposing a
/// sector-rounded disk that reads zeros past the source end. Every target
/// container expects 512-byte sectors.
struct PaddedDisk<'a> {
    inner: Box<dyn ReadSeek + 'a>,
    size: u64,
    pos: u64,
}

impl<'a> PaddedDisk<'a> {
    fn new(inner: Box<dyn ReadSeek + 'a>, size: u64) -> Self {
        Self {
            inner,
            size,
            pos: 0,
        }
    }
}

impl Read for PaddedDisk<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let limit = (self.size - self.pos).min(buf.len() as u64) as usize;
        let mut filled = 0;
        while filled < limit {
            match self.inner.read(&mut buf[filled..limit]) {
                Ok(0) => {
                    buf[filled..limit].fill(0);
                    filled = limit;
                }
                Ok(read) => filled += read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        self.pos += filled as u64;
        Ok(filled)
    }
}

impl Seek for PaddedDisk<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => self.size as i128 + offset as i128,
            SeekFrom::Current(offset) => self.pos as i128 + offset as i128,
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the disk",
            ));
        }
        self.pos = target.min(u64::MAX as i128) as u64;
        Ok(self.pos)
    }
}

pub(crate) fn open_disk<'a>(
    extension: &str,
    input: &'a [u8],
) -> Result<OpenDisk<'a>, ConvertError> {
    let opened = match extension {
        "vhd" => vhd::open(input)?,
        "vhdx" => vhdx::open(input)?,
        "vmdk" => vmdk::open(input)?,
        "vdi" => vdi::open(input)?,
        "qcow" | "qcow2" => qcow::open(input)?,
        "dmg" => dmg::open(input)?,
        other => return Err(disk_error(other, "not a disk image input")),
    };
    if opened.size > MAX_VIRTUAL_DISK_BYTES {
        return Err(disk_error(
            extension,
            format!(
                "the virtual disk is {} bytes, above the {} byte conversion limit",
                opened.size, MAX_VIRTUAL_DISK_BYTES
            ),
        ));
    }
    let size = opened.size.div_ceil(512) * 512;
    Ok(OpenDisk {
        size,
        reader: Box::new(PaddedDisk::new(opened.reader, size)),
    })
}

pub(crate) fn write_disk(
    target: OutputFormat,
    reader: &mut dyn ReadSeek,
    size: u64,
) -> Result<Vec<u8>, ConvertError> {
    if size == 0 {
        return Err(disk_error(
            target.extension(),
            "the source disk has zero capacity",
        ));
    }
    match target {
        OutputFormat::Vhd => vhd::write(reader, size),
        OutputFormat::Vhdx => vhdx::write(reader, size),
        OutputFormat::Vmdk => vmdk::write(reader, size),
        OutputFormat::Vdi => vdi::write(reader, size),
        OutputFormat::Qcow => qcow::write(reader, size),
        OutputFormat::Dmg => dmg::write(reader, size),
        _ => Err(disk_error(target.extension(), "not a disk image target")),
    }
}

pub(crate) fn is_disk_container_extension(extension: &str) -> bool {
    DISK_INPUT_EXTENSIONS.contains(&extension)
}

pub(crate) fn is_disk_container_target(target: OutputFormat) -> bool {
    matches!(
        target,
        OutputFormat::Vhd
            | OutputFormat::Vhdx
            | OutputFormat::Vmdk
            | OutputFormat::Vdi
            | OutputFormat::Qcow
            | OutputFormat::Dmg
    )
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if partition::is_partition_extension(extension) || partition::is_partition_target(target) {
        return partition::try_convert(input_name, input, extension, target);
    }
    if !is_disk_container_extension(extension) || !is_disk_container_target(target) {
        return Ok(None);
    }
    let mut disk = open_disk(extension, input)?;
    let size = disk.size;
    let bytes = write_disk(target, disk.reader.as_mut(), size)?;
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

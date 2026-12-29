// SPDX-License-Identifier: GPL-2.0-or-later

//! Apple disk images (UDIF `.dmg`).

use super::{disk_error, OpenDisk, ReadSeek, MAX_DISK_BYTES};
use crate::error::ConvertError;
use std::cell::RefCell;
use std::io::{self, Cursor, Seek, SeekFrom, Write};
use std::rc::Rc;
use udif::{CompressionMethod, DmgReader, DmgWriter};

pub(crate) fn open(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    if input.len() < 512 || &input[input.len() - 512..input.len() - 508] != b"koly" {
        return Err(disk_error(
            "dmg",
            "the UDIF trailer (\"koly\") is missing from the end of the file",
        ));
    }
    let mut reader = DmgReader::new(Cursor::new(input))
        .map_err(|error| disk_error("dmg", format!("{error}")))?;
    let raw = reader
        .decompress_all()
        .map_err(|error| disk_error("dmg", format!("{error}")))?;
    let size = raw.len() as u64;
    Ok(OpenDisk {
        size,
        reader: Box::new(Cursor::new(raw)),
    })
}

struct SharedBuffer {
    bytes: Rc<RefCell<Vec<u8>>>,
    pos: u64,
}

impl Write for SharedBuffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut bytes = self.bytes.borrow_mut();
        let start = self.pos as usize;
        let end = start
            .checked_add(data.len())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "DMG output overflow"))?;
        if end > bytes.len() {
            bytes.resize(end, 0);
        }
        bytes[start..end].copy_from_slice(data);
        self.pos = end as u64;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for SharedBuffer {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let target = match position {
            SeekFrom::Start(offset) => offset as i128,
            SeekFrom::End(offset) => self.bytes.borrow().len() as i128 + offset as i128,
            SeekFrom::Current(offset) => self.pos as i128 + offset as i128,
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before the start of the DMG",
            ));
        }
        self.pos = target.min(u64::MAX as i128) as u64;
        Ok(self.pos)
    }
}

pub(crate) fn write(reader: &mut dyn ReadSeek, size: u64) -> Result<Vec<u8>, ConvertError> {
    if size > MAX_DISK_BYTES {
        return Err(disk_error(
            "dmg",
            format!(
                "the DMG writer materializes the disk in memory and is limited to {MAX_DISK_BYTES} bytes"
            ),
        ));
    }
    let size_usize =
        usize::try_from(size).map_err(|_| disk_error("dmg", "the DMG disk is too large"))?;
    let mut raw = vec![0u8; size_usize];
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| disk_error("dmg", format!("could not seek the source disk: {error}")))?;
    reader
        .read_exact(&mut raw)
        .map_err(|error| disk_error("dmg", format!("could not read the source disk: {error}")))?;
    let shared = Rc::new(RefCell::new(Vec::new()));
    let mut writer = DmgWriter::new(SharedBuffer {
        bytes: Rc::clone(&shared),
        pos: 0,
    })
    .compression(CompressionMethod::Zlib)
    .chunk_size(1024 * 1024);
    writer
        .add_partition("disk image", &raw)
        .map_err(|error| disk_error("dmg", format!("{error}")))?;
    writer
        .finish()
        .map_err(|error| disk_error("dmg", format!("{error}")))?;
    let bytes = Rc::try_unwrap(shared)
        .map_err(|_| disk_error("dmg", "the DMG writer kept its output buffer"))?
        .into_inner();
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn dmg_round_trips() {
        let mut disk = vec![0u8; 1024 * 1024];
        disk[0..12].copy_from_slice(b"DMG-HEADER!!");
        disk[512 * 1024..512 * 1024 + 10].copy_from_slice(b"secondblk!");
        let mut source = Cursor::new(disk.clone());
        let dmg = write(&mut source, disk.len() as u64).unwrap();
        assert_eq!(&dmg[dmg.len() - 512..dmg.len() - 508], b"koly");
        let mut opened = open(&dmg).unwrap();
        assert_eq!(opened.size, disk.len() as u64);
        let mut read_back = vec![0u8; disk.len()];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(read_back, disk);
    }
}

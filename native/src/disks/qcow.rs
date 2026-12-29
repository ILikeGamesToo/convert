// SPDX-License-Identifier: GPL-2.0-or-later

//! QEMU QCOW2 disk images (`.qcow`/`.qcow2`).

use super::{disk_error, OpenDisk, ReadSeek};
use crate::error::ConvertError;
use dsk_vm::qcow2::Qcow2Reader;
use std::io::{Cursor, SeekFrom};

const QCOW2_MAGIC: &[u8; 4] = b"QFI\xfb";

pub(crate) fn open(input: &[u8]) -> Result<OpenDisk<'_>, ConvertError> {
    if input.len() < 72 {
        return Err(disk_error("qcow", "the file is shorter than a QCOW header"));
    }
    if &input[..4] != QCOW2_MAGIC {
        return Err(disk_error(
            "qcow",
            "the QCOW magic (\"QFI\\xfb\") is missing",
        ));
    }
    let version = u32::from_be_bytes(input[4..8].try_into().expect("four bytes"));
    if version == 1 {
        return Err(disk_error(
            "qcow",
            "QCOW version 1 images are not supported; convert the image to QCOW2 first",
        ));
    }
    let reader = Qcow2Reader::open(Cursor::new(input))
        .map_err(|error| disk_error("qcow", format!("{error:#}")))?;
    let size = reader.len();
    Ok(OpenDisk {
        size,
        reader: Box::new(reader),
    })
}

pub(crate) fn write(reader: &mut dyn ReadSeek, size: u64) -> Result<Vec<u8>, ConvertError> {
    if size == 0 {
        return Err(disk_error("qcow", "the QCOW2 disk size is zero"));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|error| disk_error("qcow", format!("could not seek the source disk: {error}")))?;
    let mut cursor = Cursor::new(Vec::new());
    let mut source: &mut dyn ReadSeek = reader;
    dsk_vm::qcow2::export_qcow2(&mut source, &mut cursor, size, 0, &mut |_| {}, &|| false)
        .map_err(|error| disk_error("qcow", format!("{error:#}")))?;
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn qcow2_round_trips() {
        let mut disk = vec![0u8; 3 * 1024 * 1024];
        disk[0..12].copy_from_slice(b"QCOW-HEADER!");
        disk[2 * 1024 * 1024..2 * 1024 * 1024 + 10].copy_from_slice(b"secondblk!");
        let mut source = Cursor::new(disk.clone());
        let qcow = write(&mut source, disk.len() as u64).unwrap();
        assert_eq!(&qcow[..4], QCOW2_MAGIC);
        let mut opened = open(&qcow).unwrap();
        assert_eq!(opened.size, disk.len() as u64);
        let mut read_back = vec![0u8; disk.len()];
        opened.reader.read_exact(&mut read_back).unwrap();
        assert_eq!(read_back, disk);
    }
}

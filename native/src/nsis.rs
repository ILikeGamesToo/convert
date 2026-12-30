// SPDX-License-Identifier: GPL-2.0-or-later

//! NSIS installer archives (`.nsis`).
//!
//! The site's `sevenZip` handler extracts the files an NSIS installer packs
//! after its executable stub. This module reads the same archives in pure Rust
//! through `nsis`: it locates the header in a PE overlay or at the start of a
//! raw archive, decompresses the header and payload blocks (deflate, bzip2 or
//! LZMA, solid or non-solid) and resolves each embedded file's destination
//! path from the script's `SetOutPath`/`File` instructions.

use crate::archive::{MAX_ARCHIVE_BYTES, MAX_ARCHIVE_ENTRY_BYTES};
use crate::archive_readers::MemberSink;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use ::nsis::NsisInstaller;

/// The 12 bytes that follow the signature word in an NSIS first header.
const INSTALLER_SIGNATURE: &[u8] = b"NullsoftInst";

/// How far into a file to look for a 512-byte-aligned NSIS header.
const MAX_SIGNATURE_SCAN: usize = 1 << 20;

fn nsis_error(error: impl std::fmt::Display) -> ConvertError {
    ConvertError::ArchiveDecoder {
        format: "NSIS",
        message: error.to_string(),
    }
}

fn has_signature_at(bytes: &[u8], offset: usize) -> bool {
    let Some(header) = bytes.get(offset..offset.saturating_add(28)) else {
        return false;
    };
    let siginfo = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    (siginfo == 0xDEAD_BEEF || siginfo == 0xDEAD_BEED)
        && header.get(8..20) == Some(INSTALLER_SIGNATURE)
}

/// Whether the bytes carry an NSIS first header at a 512-byte-aligned offset
/// within the first megabyte, matching 7-Zip's scan window.
pub(crate) fn is_nsis(bytes: &[u8]) -> bool {
    let limit = bytes.len().min(MAX_SIGNATURE_SCAN);
    let mut offset = 0;
    while offset + 28 <= limit {
        if has_signature_at(bytes, offset) {
            return true;
        }
        offset += 512;
    }
    false
}

/// Extracts the files an NSIS installer packs, enforcing the shared archive
/// entry and byte budgets.
pub(crate) fn extract_nsis(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut builder =
        NsisInstaller::builder(input).max_decompressed_size(MAX_ARCHIVE_BYTES as usize);
    if !input.starts_with(b"MZ") {
        builder = builder.with_overlay_offset(0);
    }
    let installer = builder.parse().map_err(nsis_error)?;
    let mut sink = MemberSink::default();
    for file in installer.files() {
        let file = file.map_err(nsis_error)?;
        let name = file.dest_path().map_err(nsis_error)?.to_path();
        if name.is_empty() {
            continue;
        }
        let data = file.decompress().map_err(nsis_error)?;
        if data.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
            return Err(ConvertError::ArchiveTooLarge {
                max: MAX_ARCHIVE_ENTRY_BYTES,
            });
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

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(name),
        )
        .unwrap()
    }

    fn assert_payload(files: &[ConvertedFile]) {
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, std::path::PathBuf::from("payload.txt"));
        let text = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(text.contains("test payload"), "unexpected payload: {text}");
    }

    #[test]
    fn extracts_raw_nsis_archives() {
        let bytes = fixture("sample.nsis");
        assert!(is_nsis(&bytes));
        assert_payload(&extract_archive("sample.nsis", &bytes).unwrap());
    }

    #[test]
    fn extracts_nsis_installers_with_a_pe_stub() {
        let bytes = fixture("sample-nsis.exe");
        assert!(is_nsis(&bytes));
        assert_payload(&extract_archive("installer.nsis", &bytes).unwrap());
    }

    #[test]
    fn converts_nsis_archives_to_zip() {
        let bytes = fixture("sample.nsis");
        let converted = convert_bytes("installer.nsis", &bytes, OutputFormat::Zip).unwrap();
        assert_eq!(converted[0].name, std::path::PathBuf::from("installer.zip"));
        assert_payload(&extract_archive("installer.zip", &converted[0].bytes).unwrap());
    }

    #[test]
    fn rejects_non_nsis_bytes() {
        assert!(!is_nsis(b"not an installer"));
        assert!(extract_nsis(b"not an installer").is_err());
    }
}

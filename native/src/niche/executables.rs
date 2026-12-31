// SPDX-License-Identifier: GPL-2.0-or-later

//! Windows batch/HTML to EXE and shell script to ELF wrappers.
//!
//! The website appends the input to a small prebuilt launcher stub
//! (`recipe/battoexe/stub.c`, `recipe/htmltoexe/stub.c` and
//! `recipe/shtoelf/stub.c`) followed by the script length and the
//! `CONVERT\0` marker. The same stubs are vendored under `native/assets/` so
//! the native app writes the same self-extracting files without a cross
//! compiler at build time.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;

const MAGIC: &[u8; 8] = b"CONVERT\0";
const BAT_STUB: &[u8] = include_bytes!("../../assets/battoexe-stub.exe");
const HTML_STUB: &[u8] = include_bytes!("../../assets/htmltoexe-stub.exe");
const ELF_STUB: &[u8] = include_bytes!("../../assets/shtoelf-stub.elf");

fn wrap(stub: &[u8], script: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(stub.len() + script.len() + 4 + MAGIC.len());
    output.extend_from_slice(stub);
    output.extend_from_slice(script);
    output.extend_from_slice(&(script.len() as u32).to_le_bytes());
    output.extend_from_slice(MAGIC);
    output
}

pub(crate) fn bat_to_exe(script: &[u8]) -> Vec<u8> {
    wrap(BAT_STUB, script)
}

pub(crate) fn html_to_exe(page: &[u8]) -> Vec<u8> {
    wrap(HTML_STUB, page)
}

pub(crate) fn sh_to_elf(script: &[u8]) -> Vec<u8> {
    wrap(ELF_STUB, script)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "bat" && target == OutputFormat::Exe {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: bat_to_exe(input),
        }]));
    }
    if matches!(extension, "html" | "htm" | "xhtml") && target == OutputFormat::Exe {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: html_to_exe(input),
        }]));
    }
    if extension == "sh" && target == OutputFormat::Elf {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: sh_to_elf(input),
        }]));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_a_batch_script_in_a_pe_stub() {
        let script = b"@echo off\r\necho hello\r\n";
        let exe = bat_to_exe(script);
        assert!(exe.starts_with(b"MZ"));
        assert!(exe.ends_with(b"CONVERT\0"));
        let size_offset = exe.len() - 12;
        let size = u32::from_le_bytes(exe[size_offset..size_offset + 4].try_into().unwrap());
        assert_eq!(size as usize, script.len());
        assert_eq!(&exe[size_offset - script.len()..size_offset], script);
    }

    #[test]
    fn wraps_an_html_page_in_a_webview_stub() {
        let page = b"<!DOCTYPE html><p>hello</p>";
        let exe = html_to_exe(page);
        assert!(exe.starts_with(b"MZ"));
        assert!(exe.ends_with(b"CONVERT\0"));
        let size_offset = exe.len() - 12;
        let size = u32::from_le_bytes(exe[size_offset..size_offset + 4].try_into().unwrap());
        assert_eq!(size as usize, page.len());
        assert_eq!(&exe[size_offset - page.len()..size_offset], page);
    }

    #[test]
    fn wraps_a_shell_script_in_an_elf_stub() {
        let script = b"echo hello\n";
        let elf = sh_to_elf(script);
        assert!(elf.starts_with(b"\x7fELF"));
        assert!(elf.ends_with(b"CONVERT\0"));
        let size_offset = elf.len() - 12;
        let size = u32::from_le_bytes(elf[size_offset..size_offset + 4].try_into().unwrap());
        assert_eq!(size as usize, script.len());
        assert_eq!(&elf[size_offset - script.len()..size_offset], script);
    }
}

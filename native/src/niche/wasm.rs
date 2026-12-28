// SPDX-License-Identifier: GPL-2.0-or-later

//! WebAssembly binary (`.wasm`) and text (`.wat`) conversion.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::output_name;

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if !matches!(extension, "wasm" | "wat") {
        return Ok(None);
    }
    let bytes = match (extension, target) {
        ("wasm", OutputFormat::Wasm) | ("wat", OutputFormat::Wat) => input.to_vec(),
        ("wat", OutputFormat::Wasm) => wat::parse_bytes(input)
            .map_err(|error| ConvertError::Wasm(error.to_string()))?
            .into_owned(),
        ("wasm", OutputFormat::Wat) => wasmprinter::print_bytes(input)
            .map_err(|error| ConvertError::Wasm(error.to_string()))?
            .into_bytes(),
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

    #[test]
    fn converts_wat_to_wasm_and_back() {
        let wat = b"(module (func (export \"add\") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add))";
        let wasm = try_convert("add.wat", wat, "wat", OutputFormat::Wasm)
            .unwrap()
            .unwrap();
        assert!(wasm[0].bytes.starts_with(b"\0asm"));
        let text = try_convert("add.wasm", &wasm[0].bytes, "wasm", OutputFormat::Wat)
            .unwrap()
            .unwrap();
        let text = String::from_utf8(text[0].bytes.clone()).unwrap();
        assert!(text.contains("i32.add"), "{text}");
    }
}

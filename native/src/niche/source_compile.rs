// SPDX-License-Identifier: GPL-2.0-or-later

//! C, C++ and assembly source conversion.
//!
//! The website compiles these files with its bundled clang WASM build. The
//! native app shells out to a compiler already installed on the machine
//! (`clang`, `gcc`/`cc`, `clang++` or `g++`/`c++`, or the `CONVERT2IT_CC` /
//! `CONVERT2IT_CXX` overrides) to emit assembly source. `.s` input passes
//! through to `.s` unchanged, matching the website's same-target assembly
//! conversion. Cross-compiling to executables and WebAssembly is not done: it
//! needs a per-target sysroot and linker, which the site bundles in its clang
//! WASM package.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::ffmpeg::find_on_path;
use crate::format::OutputFormat;
use crate::shared::output_name;
use std::{
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if !matches!(extension, "c" | "cpp" | "s") || target != OutputFormat::Asm {
        return Ok(None);
    }
    let bytes = if extension == "s" {
        input.to_vec()
    } else {
        compile_to_assembly(extension, input)?
    };
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

fn resolve_compiler(extension: &str) -> Result<PathBuf, ConvertError> {
    let (language, variable, names): (&'static str, &'static str, &[&str]) = match extension {
        "cpp" => ("C++", "CONVERT2IT_CXX", &["clang++", "g++", "c++"]),
        _ => ("C", "CONVERT2IT_CC", &["clang", "gcc", "cc"]),
    };
    if let Some(path) = std::env::var_os(variable) {
        if !path.is_empty() {
            return Ok(PathBuf::from(path));
        }
    }
    for name in names {
        if let Some(path) = find_on_path(name) {
            return Ok(path);
        }
    }
    Err(ConvertError::CompilerNotFound {
        language,
        tried: names.join(", "),
        variable,
    })
}

fn status_text(status: ExitStatus) -> String {
    status
        .code()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "terminated by signal".to_owned())
}

fn stderr_text(bytes: &[u8]) -> String {
    let text: String = String::from_utf8_lossy(bytes)
        .trim()
        .chars()
        .take(8_192)
        .collect();
    if text.is_empty() {
        "<no stderr>".to_owned()
    } else {
        text
    }
}

struct TempFile(PathBuf);

impl TempFile {
    fn new(extension: &str) -> Self {
        let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!(
            "convert2it-compile-{}-{sequence}.{extension}",
            std::process::id()
        )))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn compile_to_assembly(extension: &str, input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let compiler = resolve_compiler(extension)?;
    let source = TempFile::new(extension);
    let output = TempFile::new("s");
    std::fs::write(&source.0, input).map_err(|error| {
        ConvertError::Source(format!("could not write temporary source: {error}"))
    })?;
    let language = if extension == "cpp" { "c++" } else { "c" };
    let result = Command::new(&compiler)
        .arg("-S")
        .arg("-O2")
        .arg("-x")
        .arg(language)
        .arg(&source.0)
        .arg("-o")
        .arg(&output.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| ConvertError::CompilerSpawn {
            tool: compiler.display().to_string(),
            message: error.to_string(),
        })?;
    if !result.status.success() {
        return Err(ConvertError::CompilerFailed {
            tool: compiler.display().to_string(),
            status: status_text(result.status),
            stderr: stderr_text(&result.stderr),
        });
    }
    std::fs::read(&output.0)
        .map_err(|error| ConvertError::Source(format!("could not read compiled assembly: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn compiler_present(extension: &str) -> bool {
        resolve_compiler(extension).is_ok()
    }

    #[test]
    fn assembly_input_passes_through_without_a_compiler() {
        let files =
            convert_bytes("hello.s", b".globl main\nmain:\n  ret\n", OutputFormat::Asm).unwrap();
        assert_eq!(files[0].name.to_string_lossy(), "hello.s");
        assert_eq!(files[0].bytes, b".globl main\nmain:\n  ret\n");
    }

    #[test]
    fn compiles_c_and_cpp_to_assembly_when_a_compiler_is_installed() {
        let _guard = ENV_LOCK.lock().unwrap();
        for (extension, source) in [
            ("c", "int add(int a, int b) { return a + b; }"),
            (
                "cpp",
                "int add(int a, int b) { return a + b; } namespace demo { int twice(int x) { return x * 2; } }",
            ),
        ] {
            if !compiler_present(extension) {
                eprintln!("skipping .{extension} -> .s: no {} compiler on PATH", extension);
                continue;
            }
            let files = convert_bytes(&format!("sample.{extension}"), source.as_bytes(), OutputFormat::Asm)
                .unwrap();
            assert_eq!(files[0].name.to_string_lossy(), "sample.s");
            let assembly = String::from_utf8_lossy(&files[0].bytes);
            assert!(
                assembly.contains("add") || assembly.contains(".globl"),
                "{extension} assembly: {assembly}"
            );
            assert!(!assembly.is_empty());
        }
    }

    #[test]
    fn missing_compiler_is_reported_clearly() {
        let _guard = ENV_LOCK.lock().unwrap();
        let previous = std::env::var_os("CONVERT2IT_CC");
        std::env::set_var("CONVERT2IT_CC", "/nonexistent/convert2it-cc");
        let result = compile_to_assembly("c", b"int main(void) { return 0; }");
        match previous {
            Some(value) => std::env::set_var("CONVERT2IT_CC", value),
            None => std::env::remove_var("CONVERT2IT_CC"),
        }
        let error = result.expect_err("a nonexistent compiler must fail");
        assert!(
            matches!(error, ConvertError::CompilerSpawn { .. }),
            "unexpected error: {error}"
        );
    }
}

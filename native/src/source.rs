// SPDX-License-Identifier: GPL-2.0-or-later

//! Plain text to source-code files, matching the website's `textToSource`
//! handler. The website only accepts `.txt` input for these targets.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::{file_extension, output_name, unsupported};
use crate::text::decode_text;

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    if extension != "txt" || !target.is_text_source() {
        return Err(unsupported(&extension, target));
    }
    let text = decode_text(input)?.replace("\r\n", "\n");
    let source = match target {
        OutputFormat::Py => python(&text),
        OutputFormat::Js => javascript(&text),
        OutputFormat::C => c(&text),
        OutputFormat::Cpp => cpp(&text),
        OutputFormat::Go => go(&text),
        OutputFormat::Bat => batch(&text),
        OutputFormat::Sh => shell(&text),
        OutputFormat::Cs => csharp(&text),
        OutputFormat::Rs => rust(&text),
        _ => return Err(unsupported(&extension, target)),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes: source.into_bytes(),
    }])
}

/// A JavaScript `JSON.stringify` string literal: control characters use the
/// short escapes or lowercase `\u00xx`, and everything else stays as UTF-8.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn python(text: &str) -> String {
    format!("print({})", json_string(text))
}

fn javascript(text: &str) -> String {
    format!("console.log({});", json_string(text))
}

/// A C string literal with octal escapes for control characters.
fn c_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        let code = ch as u32;
        match ch {
            '\\' | '"' | '?' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ if code < 0x20 || code == 0x7f => out.push_str(&format!("\\{code:03o}")),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn c(text: &str) -> String {
    format!(
        "#include <stdio.h>\n\nint main() {{ printf(\"%s\\n\", {}); }}",
        c_string(text)
    )
}

fn cpp(text: &str) -> String {
    format!(
        "#include <iostream>\n\nint main() {{ std::cout << {} << std::endl; }}",
        json_string(text)
    )
}

fn go(text: &str) -> String {
    format!(
        "package main\n\nimport \"fmt\"\n\nfunc main() {{\n\tfmt.Println({})\n}}\n",
        json_string(text)
    )
}

/// Splits on `\r?\n`, the way the website's `batch` converter does.
fn split_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch == '\n' {
            if current.ends_with('\r') {
                current.pop();
            }
            lines.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    lines.push(current);
    lines
}

fn batch(text: &str) -> String {
    let text = text.replace('%', "%%");
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '^' | '&' | '|' | '<' | '>' | '"') {
            escaped.push('^');
        }
        escaped.push(ch);
    }
    let mut out = String::from("@echo off\r\nchcp 65001 >nul\r\n");
    for line in split_lines(&escaped) {
        out.push_str("echo(");
        out.push_str(&line);
        out.push_str("\r\n");
    }
    out.push_str("pause\r\n");
    out
}

fn shell(text: &str) -> String {
    let escaped = text.replace('\'', "'\"'\"'");
    format!("#!/bin/sh\nprintf '%s\n' '{escaped}'")
}

fn csharp(text: &str) -> String {
    let escaped = text.replace('"', "\"\"");
    format!("using System;\n\nConsole.WriteLine(@\"{escaped}\");\n\nConsole.Read();\n")
}

fn rust(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        let code = ch as u32;
        match ch {
            '\\' | '"' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ if code < 0x20 || code == 0x7f => escaped.push_str(&format!("\\u{{{code:x}}}")),
            ch => escaped.push(ch),
        }
    }
    format!("fn main() {{ println!(\"{{}}\", \"{escaped}\"); }}")
}

#[cfg(test)]
mod tests {
    use crate::convert::convert_bytes;
    use crate::error::ConvertError;
    use crate::format::OutputFormat;

    fn convert(name: &str, text: &str, target: OutputFormat) -> String {
        let output = convert_bytes(name, text.as_bytes(), target).unwrap();
        String::from_utf8(output[0].bytes.clone()).unwrap()
    }

    #[test]
    fn converts_text_to_each_source_language() {
        let text = "hello \"world\"\nline 2\t\\";
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Py),
            "print(\"hello \\\"world\\\"\\nline 2\\t\\\\\")"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Js),
            "console.log(\"hello \\\"world\\\"\\nline 2\\t\\\\\");"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::C),
            "#include <stdio.h>\n\nint main() { printf(\"%s\\n\", \"hello \\\"world\\\"\\nline 2\\t\\\\\"); }"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Cpp),
            "#include <iostream>\n\nint main() { std::cout << \"hello \\\"world\\\"\\nline 2\\t\\\\\" << std::endl; }"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Go),
            "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tfmt.Println(\"hello \\\"world\\\"\\nline 2\\t\\\\\")\n}\n"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Rs),
            "fn main() { println!(\"{}\", \"hello \\\"world\\\"\\nline 2\\t\\\\\"); }"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Cs),
            "using System;\n\nConsole.WriteLine(@\"hello \"\"world\"\"\nline 2\t\\\");\n\nConsole.Read();\n"
        );
        assert_eq!(
            convert("notes.txt", text, OutputFormat::Sh),
            "#!/bin/sh\nprintf '%s\n' 'hello \"world\"\nline 2\t\\'"
        );
    }

    #[test]
    fn escapes_control_characters_and_batch_metacharacters() {
        assert_eq!(
            convert("notes.txt", "a\u{1}b\u{7f}c", OutputFormat::Py),
            "print(\"a\\u0001b\u{7f}c\")"
        );
        assert_eq!(
            convert("notes.txt", "a\u{1}b\u{7f}c", OutputFormat::C),
            "#include <stdio.h>\n\nint main() { printf(\"%s\\n\", \"a\\001b\\177c\"); }"
        );
        assert_eq!(
            convert("notes.txt", "a\u{1}b\u{7f}c", OutputFormat::Rs),
            "fn main() { println!(\"{}\", \"a\\u{1}b\\u{7f}c\"); }"
        );
        assert_eq!(
            convert("notes.txt", "a?b", OutputFormat::C),
            "#include <stdio.h>\n\nint main() { printf(\"%s\\n\", \"a\\?b\"); }"
        );
        assert_eq!(
            convert("notes.txt", "100% & <tag> | \"q\" ^", OutputFormat::Bat),
            "@echo off\r\nchcp 65001 >nul\r\necho(100%% ^& ^<tag^> ^| ^\"q^\" ^^\r\npause\r\n"
        );
        assert_eq!(
            convert("notes.txt", "it's", OutputFormat::Sh),
            "#!/bin/sh\nprintf '%s\n' 'it'\"'\"'s'"
        );
    }

    #[test]
    fn normalizes_crlf_and_rejects_non_text_inputs() {
        assert_eq!(
            convert("notes.txt", "a\r\nb", OutputFormat::Py),
            "print(\"a\\nb\")"
        );
        assert_eq!(
            convert("notes.txt", "a\r\nb", OutputFormat::Bat),
            "@echo off\r\nchcp 65001 >nul\r\necho(a\r\necho(b\r\npause\r\n"
        );
        assert!(matches!(
            convert_bytes("data.json", b"{}", OutputFormat::Py),
            Err(ConvertError::Unsupported { .. })
        ));
        assert!(matches!(
            convert_bytes("data.json", b"{}", OutputFormat::C),
            Err(ConvertError::Unsupported { .. })
        ));
    }
}

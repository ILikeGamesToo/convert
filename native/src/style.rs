// SPDX-License-Identifier: GPL-2.0-or-later

//! CSS, LESS and SCSS stylesheets.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::{file_extension, output_name, unsupported};
use std::path::Path;

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    if target != OutputFormat::Css || !matches!(extension.as_str(), "css" | "less" | "scss") {
        return Err(unsupported(&extension, target));
    }
    let source = crate::text::decode_data_text(input)?;
    let css = match extension.as_str() {
        "css" => source,
        "less" => compile(&extension, &source, true)?,
        "scss" => compile(&extension, &source, false)?,
        _ => unreachable!("checked above"),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes: css.into_bytes(),
    }])
}

fn compile(extension: &str, source: &str, less: bool) -> Result<String, ConvertError> {
    let mut options = undercoat::Options::default();
    if less {
        options.less.disable_plugin_rule = true;
    }
    let path = Path::new("input").with_extension(extension);
    let output = undercoat::compile_file(&path, source, &options)
        .map_err(|error| ConvertError::Style(error.to_string()))?;
    Ok(output.css)
}

#[cfg(test)]
mod tests {
    use crate::convert::convert_bytes;
    use crate::error::ConvertError;
    use crate::format::OutputFormat;

    #[test]
    fn passes_css_through_and_compiles_scss_and_less() {
        let css = b"body { color: red; }\n";
        let output = convert_bytes("style.css", css, OutputFormat::Css).unwrap();
        assert_eq!(output[0].name, std::path::PathBuf::from("style.css"));
        assert_eq!(output[0].bytes, css);

        let scss = b"$color: red;\n.card { color: $color; &:hover { color: blue; } }\n";
        let output = convert_bytes("style.scss", scss, OutputFormat::Css).unwrap();
        let text = String::from_utf8(output[0].bytes.clone()).unwrap();
        assert!(text.contains(".card"), "{text}");
        assert!(text.contains("color: red"), "{text}");
        assert!(text.contains(".card:hover"), "{text}");

        let less = b"@color: blue;\n.card { color: @color; .inner { color: red; } }\n";
        let output = convert_bytes("style.less", less, OutputFormat::Css).unwrap();
        let text = String::from_utf8(output[0].bytes.clone()).unwrap();
        assert!(text.contains(".card"), "{text}");
        assert!(text.contains("color: blue"), "{text}");
        assert!(text.contains(".card .inner"), "{text}");

        assert!(matches!(
            convert_bytes("style.css", css, OutputFormat::Json),
            Err(ConvertError::Unsupported { .. })
        ));
        assert!(matches!(
            convert_bytes("data.json", b"{}", OutputFormat::Css),
            Err(ConvertError::Unsupported { .. })
        ));
    }
}

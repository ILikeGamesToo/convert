// SPDX-License-Identifier: GPL-2.0-or-later

//! Regenerates `src/icons/site.rs` from the Material Icon Theme archive the
//! website pins, so the native app draws the same icon per format as the site.
//!
//! The website does not ship its own icons: `recipe/requirements.config.ts`
//! downloads `material-extensions/vscode-material-icon-theme` at a fixed commit
//! and `recipe/material-icons/assemble.ts` turns its `fileIcons.ts` table into
//! `built/material-icons/icons.json`, a map of file extension to icon name plus
//! the SVG for each name. `src/ui/components/FileIcon/index.tsx` resolves a file
//! through that map. This example replays the same resolution and emits the
//! subset the app's formats need.
//!
//! ```text
//! curl -LO https://github.com/material-extensions/vscode-material-icon-theme/archive/<commit>.tar.gz
//! tar xzf <commit>.tar.gz
//! cargo run --example generate_format_icons -- \
//!     ../tmp/vscode-material-icon-theme-<commit> out.rs
//! ```
//!
//! The output path defaults to `src/icons/site.rs`.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

/// The archive `recipe/requirements.config.ts` pins, and the hash it checks.
const THEME_COMMIT: &str = "f368264282ef14ee7feb012fd54e825181eff9c3";
const THEME_SHA256: &str = "e5a830c2cd1315f43361a773a16c1728262651f87746da3a9faa76d160dbc832";

/// The icon names this app draws, with the Rust variant each becomes. The list
/// is closed on purpose: importing the theme's 383 icons would put a few hundred
/// kilobytes of unused vector data in the binary, and the app has no format that
/// resolves to any of the others.
const KEPT: &[(&str, &str)] = &[
    ("audio", "Audio"),
    ("document", "Document"),
    ("epub", "Epub"),
    ("font", "Font"),
    ("html", "Html"),
    ("image", "Image"),
    ("json", "Json"),
    ("markdown", "Markdown"),
    ("pdf", "Pdf"),
    ("powerpoint", "Powerpoint"),
    ("svg", "Svg"),
    ("table", "Table"),
    ("toml", "Toml"),
    ("video", "Video"),
    ("word", "Word"),
    ("yaml", "Yaml"),
    ("zip", "Zip"),
];

/// `assemble.ts` synthesizes the generic file icon instead of reading one, from
/// this path and colour.
const FILE_SVG_PATH: &str = "m8.668 6h3.6641l-3.6641-3.668v3.668m-4.668-4.668h5.332l4 4v8c0 0.73828-0.59375 1.3359-1.332 1.3359h-8c-0.73828 0-1.332-0.59766-1.332-1.3359v-10.664c0-0.74219 0.59375-1.3359 1.332-1.3359m3.332 1.3359h-3.332v10.664h8v-6h-4.668z";
const FILE_COLOR: &str = "#90a4ae";

#[derive(Debug)]
struct Entry {
    name: String,
    file_extensions: Vec<String>,
    clone_base: Option<String>,
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let theme_dir = arguments
        .next()
        .map(PathBuf::from)
        .expect("usage: generate_format_icons <theme-dir> [out-file]");
    let output = arguments
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("src/icons/site.rs"));

    let icons_dir = theme_dir.join("icons");
    let source = fs::read_to_string(theme_dir.join("src/core/icons/fileIcons.ts"))
        .expect("the theme archive should contain src/core/icons/fileIcons.ts");
    let entries = parse_entries(&source);

    let mut extensions: BTreeMap<String, String> = BTreeMap::new();
    for entry in &entries {
        for extension in &entry.file_extensions {
            extensions
                .entry(extension.to_ascii_lowercase())
                .or_insert_with(|| entry.name.clone());
        }
    }
    // assemble.ts layers the website's own language extensions on top, only
    // where the theme's table says nothing.
    let extras = fs::read_to_string("../recipe/material-icons/extra-language-extensions.ts")
        .expect("run this from native/ so the website's extras are in reach");
    for (extension, name) in parse_extra_extensions(&extras) {
        extensions.entry(extension).or_insert(name);
    }

    let kept: BTreeMap<&str, &str> = KEPT.iter().copied().collect();
    let mut selected: BTreeMap<String, String> = BTreeMap::new();
    for (extension, name) in &extensions {
        if kept.contains_key(name.as_str()) {
            selected.insert(extension.clone(), name.clone());
        }
    }

    let mut svgs: BTreeMap<&str, String> = BTreeMap::new();
    for (name, _) in KEPT {
        let clone_base = entries
            .iter()
            .find(|entry| entry.name == *name)
            .and_then(|entry| entry.clone_base.as_deref());
        let path = resolve_source(&icons_dir, name, clone_base);
        svgs.insert(name, read_svg(&path));
    }

    fs::create_dir_all(output.parent().expect("the output needs a directory"))
        .expect("could not create the output directory");
    fs::write(&output, render(&selected, &svgs, &kept)).expect("could not write the module");
    println!(
        "wrote {} extension entries and {} icons to {}",
        selected.len(),
        svgs.len() + 1,
        output.display()
    );
}

/// The site looks for `<name>.svg`, then `<name>.clone.svg`, then the clone's
/// base under the same two names, then `document.svg`.
fn resolve_source(icons_dir: &Path, name: &str, clone_base: Option<&str>) -> PathBuf {
    let mut candidates = vec![format!("{name}.svg"), format!("{name}.clone.svg")];
    if let Some(base) = clone_base {
        candidates.push(format!("{base}.svg"));
        candidates.push(format!("{base}.clone.svg"));
    }
    candidates.push("document.svg".to_owned());
    for candidate in candidates {
        let path = icons_dir.join(&candidate);
        if path.exists() {
            return path;
        }
    }
    panic!("no SVG for the icon {name}");
}

/// `assemble.ts` drops the bundle's SVGs straight into the page, so the prolog
/// is stripped here and the rest kept byte for byte.
fn read_svg(path: &Path) -> String {
    let text = fs::read_to_string(path).expect("could not read an icon SVG");
    let text = text.trim();
    let text = match text.strip_prefix("<?xml") {
        Some(rest) => rest
            .split_once("?>")
            .map(|(_, rest)| rest.trim())
            .unwrap_or(text),
        None => text,
    };
    assert!(
        !text.contains("\"##"),
        "{} would not fit in a raw string",
        path.display()
    );
    text.to_owned()
}

fn render(
    selected: &BTreeMap<String, String>,
    svgs: &BTreeMap<&str, String>,
    kept: &BTreeMap<&str, &str>,
) -> String {
    let mut out = String::new();
    out.push_str(
        "// SPDX-License-Identifier: GPL-2.0-or-later\n\n\
         // Generated by `cargo run --example generate_format_icons`; do not edit.\n\
         //\n",
    );
    out.push_str(&format!(
        "// material-extensions/vscode-material-icon-theme at {THEME_COMMIT}\n\
         // (archive sha256 {THEME_SHA256}), resolved the way\n\
         // `recipe/material-icons/assemble.ts` resolves it for the website.\n\
         //\n\
         // The website maps a file extension to one of these names and draws the\n\
         // SVG; this is every extension that resolves to an icon the app shows.\n\n"
    ));
    out.push_str("use super::FormatIcon;\n\n");
    out.push_str("pub(super) const EXTENSIONS: &[(&str, FormatIcon)] = &[\n");
    for (extension, name) in selected {
        let variant = kept[name.as_str()];
        out.push_str(&format!("    (\"{extension}\", FormatIcon::{variant}),\n"));
    }
    out.push_str("];\n\n");
    out.push_str(
        "/// The SVG the website draws for this icon. `File` is the generic page\n\
         /// `assemble.ts` builds itself for a file it cannot name.\n\
         pub(super) fn site_svg(icon: FormatIcon) -> &'static str {\n    match icon {\n",
    );
    out.push_str("        FormatIcon::File => FILE,\n");
    for (name, variant) in kept {
        out.push_str(&format!(
            "        FormatIcon::{variant} => {},\n",
            constant_name(name)
        ));
    }
    out.push_str("    }\n}\n\n");
    out.push_str(&format!(
        "const FILE: &str = r##\"<svg viewBox=\"0 0 16 16\" xmlns=\"http://www.w3.org/2000/svg\"><path d=\"{FILE_SVG_PATH}\" fill=\"{FILE_COLOR}\" /></svg>\"##;\n\n"
    ));
    for (name, svg) in svgs {
        out.push_str(&format!(
            "const {}: &str = r##\"{svg}\"##;\n\n",
            constant_name(name)
        ));
    }
    out
}

fn constant_name(icon_name: &str) -> String {
    icon_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Every object inside `parseByPattern([...])` that names a file extension.
fn parse_entries(source: &str) -> Vec<Entry> {
    let start = source
        .find("parseByPattern([")
        .expect("fileIcons.ts should call parseByPattern");
    let body = &source[start + "parseByPattern([".len()..];
    let mut entries = Vec::new();
    let mut depth = 1_i32;
    let mut record_start = None;
    let mut index = 0;
    while index < body.len() {
        let character = body.as_bytes()[index] as char;
        if character == '\'' || character == '"' {
            index = skip_string(body, index);
            continue;
        }
        match character {
            '[' | '(' => depth += 1,
            ']' | ')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            '{' => {
                if depth == 1 {
                    record_start = Some(index);
                }
                depth += 1;
            }
            '}' => {
                depth -= 1;
                if depth == 1 {
                    if let Some(start) = record_start.take() {
                        if let Some(entry) = parse_entry(&body[start..=index]) {
                            entries.push(entry);
                        }
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    entries
}

fn parse_entry(record: &str) -> Option<Entry> {
    let name = string_field(record, "name")?;
    let file_extensions = string_list_field(record, "fileExtensions");
    if file_extensions.is_empty() {
        return None;
    }
    let clone_base = record
        .find("clone:")
        .map(|at| &record[at..])
        .and_then(|rest| string_field(rest, "base"));
    Some(Entry {
        name,
        file_extensions,
        clone_base,
    })
}

fn parse_extra_extensions(source: &str) -> Vec<(String, String)> {
    let body = match (source.find('{'), source.rfind('}')) {
        (Some(start), Some(end)) => &source[start + 1..end],
        _ => return Vec::new(),
    };
    let mut pairs = Vec::new();
    let mut index = 0;
    while index < body.len() {
        let Some(key) = identifier_at(body, index) else {
            index += 1;
            continue;
        };
        let after_key = index + key.len();
        let Some(colon) = body[after_key..].find(':').map(|at| after_key + at) else {
            break;
        };
        let Some((value, end)) = quoted_at(body, colon + 1) else {
            index = after_key;
            continue;
        };
        pairs.push((key.to_ascii_lowercase(), value));
        index = end;
    }
    pairs
}

fn identifier_at(text: &str, from: usize) -> Option<&str> {
    let rest = &text[from..];
    let length = rest
        .chars()
        .take_while(|character| {
            character.is_ascii_alphanumeric() || *character == '_' || *character == '-'
        })
        .count();
    if length == 0 {
        None
    } else {
        Some(&rest[..length])
    }
}

fn key_at(text: &str, key: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = text[from..].find(key) {
        let at = from + found;
        let before = text[..at].chars().next_back();
        let after = text[at + key.len()..].trim_start();
        let boundary = before.is_none_or(|character| {
            !character.is_ascii_alphanumeric() && character != '_' && character != '-'
        });
        if boundary && after.starts_with(':') {
            return Some(at + key.len());
        }
        from = at + key.len();
    }
    None
}

fn string_field(text: &str, key: &str) -> Option<String> {
    let at = key_at(text, key)?;
    quoted_at(text, at).map(|(value, _)| value)
}

fn string_list_field(text: &str, key: &str) -> Vec<String> {
    let Some(mut index) = key_at(text, key) else {
        return Vec::new();
    };
    let Some(open) = text[index..].find('[').map(|at| index + at) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    index = open + 1;
    while index < text.len() {
        match text[index..].chars().next() {
            Some(']') => break,
            Some('\'') | Some('"') => match quoted_at(text, index) {
                Some((value, end)) => {
                    values.push(value);
                    index = end;
                }
                None => break,
            },
            _ => index += 1,
        }
    }
    values
}

fn quoted_at(text: &str, from: usize) -> Option<(String, usize)> {
    let mut index = from;
    while index < text.len() {
        match text[index..].chars().next() {
            Some(quote @ ('\'' | '"')) => {
                let start = index + quote.len_utf8();
                let end = text[start..].find(quote).map(|at| start + at)?;
                return Some((text[start..end].to_owned(), end + quote.len_utf8()));
            }
            _ => index += 1,
        }
    }
    None
}

fn skip_string(text: &str, start: usize) -> usize {
    quoted_at(text, start)
        .map(|(_, end)| end)
        .unwrap_or(start + 1)
}

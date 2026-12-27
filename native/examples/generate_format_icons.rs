// SPDX-License-Identifier: GPL-2.0-or-later

//! Regenerates `src/icons/site.rs` from the Material Icon Theme archive the
//! website pins, so the native app draws the same icon per format as the site.
//!
//! The website does not ship its own icons: `recipe/requirements.config.ts`
//! downloads `material-extensions/vscode-material-icon-theme` at a fixed commit
//! and `recipe/material-icons/assemble.ts` turns its `fileIcons.ts` table, plus
//! the website's own `extra-language-extensions.ts`, into
//! `built/material-icons/icons.json`, a map of file extension to icon name plus
//! the SVG for each name. `src/ui/components/FileIcon/index.tsx` resolves a file
//! through that map. This example replays the same resolution and emits the
//! whole map, every icon it can draw, and the SVGs themselves.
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
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

/// The archive `recipe/requirements.config.ts` pins, and the hash it checks.
const THEME_COMMIT: &str = "f368264282ef14ee7feb012fd54e825181eff9c3";
const THEME_SHA256: &str = "e5a830c2cd1315f43361a773a16c1728262651f87746da3a9faa76d160dbc832";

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

    let mut logical_names: BTreeSet<String> = extensions.values().cloned().collect();
    logical_names.insert("file".to_owned());

    let mut variants: BTreeMap<String, String> = BTreeMap::new();
    let mut variant_to_logical: BTreeMap<String, String> = BTreeMap::new();
    for logical in &logical_names {
        let variant = variant_name(logical);
        assert!(
            variant_to_logical
                .insert(variant.clone(), logical.clone())
                .is_none(),
            "two site icons would share the Rust variant {variant}"
        );
        variants.insert(logical.clone(), variant);
    }

    let mut svg_to_constant: BTreeMap<String, String> = BTreeMap::new();
    let mut constants: BTreeMap<String, String> = BTreeMap::new();
    let mut logical_to_constant: BTreeMap<String, String> = BTreeMap::new();
    for logical in &logical_names {
        let (svg, stem) = if logical == "file" {
            (file_svg(), "file".to_owned())
        } else {
            let clone_base = entries
                .iter()
                .find(|entry| entry.name == *logical)
                .and_then(|entry| entry.clone_base.as_deref());
            let path = resolve_source(&icons_dir, logical, clone_base);
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .expect("an icon SVG should have a UTF-8 file name")
                .to_owned();
            (read_svg(&path), stem)
        };
        let constant = match svg_to_constant.get(&svg) {
            Some(constant) => constant.clone(),
            None => {
                let constant = constant_name(&stem);
                assert!(
                    constants.insert(constant.clone(), svg.clone()).is_none(),
                    "two SVGs would share the Rust constant {constant}"
                );
                svg_to_constant.insert(svg, constant.clone());
                constant
            }
        };
        logical_to_constant.insert(logical.clone(), constant);
    }

    fs::create_dir_all(output.parent().expect("the output needs a directory"))
        .expect("could not create the output directory");
    fs::write(
        &output,
        render(
            &extensions,
            &variants,
            &variant_to_logical,
            &logical_to_constant,
            &constants,
        ),
    )
    .expect("could not write the module");
    println!(
        "wrote {} extension entries, {} icons and {} unique SVGs to {}",
        extensions.len(),
        variant_to_logical.len(),
        constants.len(),
        output.display()
    );
}

fn file_svg() -> String {
    format!(
        "<svg viewBox=\"0 0 16 16\" xmlns=\"http://www.w3.org/2000/svg\"><path d=\"{FILE_SVG_PATH}\" fill=\"{FILE_COLOR}\" /></svg>"
    )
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
    assert!(
        !text.contains('\r'),
        "{} has a carriage return",
        path.display()
    );
    text.to_owned()
}

fn render(
    extensions: &BTreeMap<String, String>,
    variants: &BTreeMap<String, String>,
    variant_to_logical: &BTreeMap<String, String>,
    logical_to_constant: &BTreeMap<String, String>,
    constants: &BTreeMap<String, String>,
) -> String {
    let icon_count = variant_to_logical.len();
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
         // SVG; this is every extension the site maps, every icon it can draw,\n\
         // and the SVGs themselves ({} extensions, {icon_count} icons, {} unique SVGs).\n\n",
        extensions.len(),
        constants.len()
    ));
    out.push_str(
        "/// One icon the website can draw for a format.\n\
         #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]\n\
         pub enum FormatIcon {\n",
    );
    for variant in variant_to_logical.keys() {
        out.push_str(&format!("    {variant},\n"));
    }
    out.push_str("}\n\n");
    out.push_str(&format!(
        "pub(super) const ICON_COUNT: usize = {icon_count};\n\n"
    ));
    out.push_str("pub(super) const ALL: [FormatIcon; ICON_COUNT] = [\n");
    for variant in variant_to_logical.keys() {
        out.push_str(&format!("    FormatIcon::{variant},\n"));
    }
    out.push_str("];\n\n");
    out.push_str("pub(super) const EXTENSIONS: &[(&str, FormatIcon)] = &[\n");
    for (extension, logical) in extensions {
        let variant = &variants[logical];
        out.push_str(&format!("    (\"{extension}\", FormatIcon::{variant}),\n"));
    }
    out.push_str("];\n\n");
    out.push_str("pub(super) fn site_name(icon: FormatIcon) -> &'static str {\n    match icon {\n");
    for (variant, logical) in variant_to_logical {
        out.push_str(&format!(
            "        FormatIcon::{variant} => \"{logical}\",\n"
        ));
    }
    out.push_str("    }\n}\n\n");
    out.push_str("pub(super) fn site_svg(icon: FormatIcon) -> &'static str {\n    match icon {\n");
    for (variant, logical) in variant_to_logical {
        let constant = &logical_to_constant[logical];
        out.push_str(&format!("        FormatIcon::{variant} => {constant},\n"));
    }
    out.push_str("    }\n}\n\n");
    for (index, (constant, svg)) in constants.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&format!("const {constant}: &str = r##\"{svg}\"##;\n"));
    }
    out
}

fn variant_name(icon_name: &str) -> String {
    let mut name = String::new();
    for part in icon_name.split(|character: char| !character.is_ascii_alphanumeric()) {
        let mut characters = part.chars();
        if let Some(first) = characters.next() {
            name.push(first.to_ascii_uppercase());
            name.push_str(characters.as_str());
        }
    }
    if name.is_empty() || name.as_bytes()[0].is_ascii_digit() {
        name.insert_str(0, "Icon");
    }
    assert_ne!(name, "Self", "a site icon cannot be named Self");
    name
}

fn constant_name(icon_name: &str) -> String {
    let mut name: String = icon_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() || name.as_bytes()[0].is_ascii_digit() {
        name.insert_str(0, "ICON_");
    }
    name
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

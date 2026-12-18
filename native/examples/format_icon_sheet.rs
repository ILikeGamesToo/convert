// SPDX-License-Identifier: GPL-2.0-or-later

//! Draws a contact sheet of the native app's format icons beside the website's,
//! so the two can be compared in one look.
//!
//! ```text
//! cargo run --example format_icon_sheet -- sheet.png site-icons.json
//! ```
//!
//! The left pair in each row is `icons::render`, the same rasteriser and data
//! the GUI uploads as a texture, at the size a format cell uses and at a size
//! for inspection. The right pair is the website's own bundle entry for the same
//! format, rendered straight from the `icons.json` that
//! `recipe/material-icons/assemble.ts` writes, at the sizes the site's format
//! card uses. Without the bundle argument the website column falls back to the
//! vendored copy, which should be byte-identical.
//!
//! Text is drawn with the system fonts, so the sheet needs one installed.

use std::{collections::HashMap, fs, path::PathBuf};

use convert_to_it_native::{
    icons::{self, FormatIcon},
    input_format::InputFormat,
    OutputFormat,
};
use resvg::{tiny_skia, usvg};

const SCALE: u32 = 2;
const MARGIN: f32 = 24.0;
const PANEL_WIDTH: f32 = 668.0;
const PANEL_GAP: f32 = 24.0;
const ROW_HEIGHT: f32 = 40.0;
const ROWS_TOP: f32 = 132.0;
const SPLIT: f32 = 500.0;
const APP_SMALL: f32 = 18.0;
const APP_LARGE: f32 = 34.0;
const SITE_SMALL: f32 = 22.0;
const SITE_LARGE: f32 = 40.0;
const BACKGROUND: &str = "#191919";
const CARD: &str = "#202020";
const BORDER: &str = "#373737";
const TEXT: &str = "#d1d1d1";
const MUTED: &str = "#9a9a9a";

#[derive(serde::Deserialize)]
struct Bundle {
    icons: HashMap<String, String>,
}

struct Row {
    extension: String,
    label: String,
    icon: FormatIcon,
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let output = arguments
        .next()
        .unwrap_or_else(|| "format-icons.png".into());
    let bundle: Option<Bundle> = arguments.next().map(|path| {
        let text = fs::read_to_string(&path).expect("could not read the site icon bundle");
        serde_json::from_str(&text).expect("the site icon bundle should be {icons, extensions}")
    });

    let outputs: Vec<Row> = OutputFormat::ALL
        .iter()
        .map(|format| Row {
            extension: format!(".{}", format.extension().to_uppercase()),
            label: format.label().to_owned(),
            icon: icons::for_output(*format),
        })
        .collect();
    let inputs: Vec<Row> = InputFormat::SELECTABLE
        .iter()
        .map(|format| Row {
            extension: format!(".{}", format.extension_label()),
            label: format.label().to_owned(),
            icon: icons::for_input(*format),
        })
        .collect();

    let rows = outputs.len().max(inputs.len());
    let width = 2.0 * PANEL_WIDTH + 2.0 * MARGIN + PANEL_GAP;
    let height = ROWS_TOP + rows as f32 * ROW_HEIGHT + 92.0;

    let chrome = chrome_svg(width, height, &outputs, &inputs);
    let mut sheet = rasterise(&chrome);
    let mut site_renders: HashMap<(String, u32), tiny_skia::Pixmap> = HashMap::new();

    let panels = [
        (MARGIN, &outputs),
        (MARGIN + PANEL_WIDTH + PANEL_GAP, &inputs),
    ];
    for (panel, rows) in panels {
        for (index, row) in rows.iter().enumerate() {
            let top = ROWS_TOP + index as f32 * ROW_HEIGHT;
            blit_icon(&mut sheet, row.icon, panel + 6.0, top + 10.0, APP_SMALL);
            blit_icon(&mut sheet, row.icon, panel + 30.0, top + 2.0, APP_LARGE);
            let site_svg = bundle
                .as_ref()
                .and_then(|bundle| bundle.icons.get(row.icon.site_name()).cloned())
                .unwrap_or_else(|| row.icon.svg().to_owned());
            blit_site(
                &mut sheet,
                &mut site_renders,
                &site_svg,
                panel + SPLIT + 18.0,
                top + 8.0,
                SITE_SMALL,
            );
            blit_site(
                &mut sheet,
                &mut site_renders,
                &site_svg,
                panel + SPLIT + 52.0,
                top - 1.0,
                SITE_LARGE,
            );
        }
    }

    let (width, height) = (sheet.width(), sheet.height());
    let image = image::RgbaImage::from_raw(width, height, sheet.take())
        .expect("the sheet should be a full RGBA buffer");
    let path = PathBuf::from(&output);
    image.save(&path).expect("could not write the sheet");
    println!(
        "wrote {}x{} pixels to {} (website column: {})",
        width,
        height,
        path.display(),
        if bundle.is_some() {
            "site bundle"
        } else {
            "vendored copy"
        }
    );
}

fn chrome_svg(width: f32, height: f32, outputs: &[Row], inputs: &[Row]) -> String {
    let mut svg = String::new();
    // The layout below is in CSS-like pixels; the sheet itself is drawn at
    // `SCALE` so the icons and the labels stay crisp.
    let (pixel_width, pixel_height) = (width * SCALE as f32, height * SCALE as f32);
    svg.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{pixel_width}\" height=\"{pixel_height}\" \
         viewBox=\"0 0 {width} {height}\">\
         <rect width=\"{width}\" height=\"{height}\" fill=\"{BACKGROUND}\"/>"
    ));
    svg.push_str(&text(
        22.0,
        46.0,
        22.0,
        TEXT,
        true,
        "Convert to it! format icons: native app beside the website",
    ));
    svg.push_str(&text(
        22.0,
        70.0,
        12.5,
        MUTED,
        false,
        "Left pair: what the native GUI draws, from the rasteriser it uploads as a texture (18 px in a format cell, 34 px detail).",
    ));
    svg.push_str(&text(
        22.0,
        88.0,
        12.5,
        MUTED,
        false,
        "Right pair: the website's own icon for the same format, from its bundle, at the sizes its format card uses (22 px, 40 px). Both on #202020.",
    ));

    for (panel, title, rows) in [
        (MARGIN, "1. Output formats", outputs),
        (MARGIN + PANEL_WIDTH + PANEL_GAP, "2. Input formats", inputs),
    ] {
        svg.push_str(&text(
            panel,
            118.0,
            13.0,
            TEXT,
            true,
            &format!("{title} ({} rows)", rows.len()),
        ));
        svg.push_str(&text(panel + 6.0, 118.0, 10.0, MUTED, false, "app"));
        svg.push_str(&text(
            panel + SPLIT + 18.0,
            118.0,
            10.0,
            MUTED,
            false,
            "website",
        ));
        for (index, row) in rows.iter().enumerate() {
            let top = ROWS_TOP + index as f32 * ROW_HEIGHT;
            svg.push_str(&format!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"8\" fill=\"{CARD}\"/>\
                 <line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{BORDER}\" stroke-width=\"1\"/>",
                panel,
                top + 2.0,
                PANEL_WIDTH - 8.0,
                ROW_HEIGHT - 6.0,
                panel + SPLIT,
                top + 4.0,
                panel + SPLIT,
                top + ROW_HEIGHT - 6.0,
            ));
            svg.push_str(&text(
                panel + 82.0,
                top + 17.0,
                12.5,
                TEXT,
                true,
                &row.extension,
            ));
            svg.push_str(&text(
                panel + 82.0,
                top + 31.0,
                10.5,
                MUTED,
                false,
                &row.label,
            ));
        }
    }

    let footer = ROWS_TOP + outputs.len().max(inputs.len()) as f32 * ROW_HEIGHT + 30.0;
    svg.push_str(&text(
        MARGIN,
        footer,
        11.0,
        MUTED,
        false,
        "Icons: material-extensions/vscode-material-icon-theme at the commit recipe/requirements.config.ts pins, resolved the way recipe/material-icons/assemble.ts resolves it.",
    ));
    svg.push_str(&text(
        MARGIN,
        footer + 16.0,
        11.0,
        MUTED,
        false,
        "Website column: the icons.json that assemble.ts writes. Native column: resvg over the vendored SVG, exactly what src/icons.rs hands egui.",
    ));
    svg.push_str(&text(
        MARGIN,
        footer + 32.0,
        11.0,
        MUTED,
        false,
        "Rows share an icon wherever the site shares one: every raster image target is the site's image icon, every audio target its audio icon, and so on.",
    ));
    svg.push_str("</svg>");
    svg
}

fn text(x: f32, y: f32, size: f32, color: &str, bold: bool, value: &str) -> String {
    if value.is_empty() {
        return String::new();
    }
    format!(
        "<text x=\"{x}\" y=\"{y}\" font-family=\"DejaVu Sans, sans-serif\" font-size=\"{size}\" \
         fill=\"{color}\"{}>{}</text>",
        if bold { " font-weight=\"bold\"" } else { "" },
        escape(value)
    )
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn rasterise(svg: &str) -> tiny_skia::Pixmap {
    let mut fontdb = usvg::fontdb::Database::new();
    fontdb.load_system_fonts();
    let options = usvg::Options {
        fontdb: std::sync::Arc::new(fontdb),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &options).expect("the sheet chrome should parse");
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height())
        .expect("the sheet should have a usable size");
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap
}

fn render_svg(svg: &str, pixels: u32) -> Option<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let side = size.width().max(size.height());
    if side <= 0.0 {
        return None;
    }
    let scale = pixels as f32 / side;
    let mut pixmap = tiny_skia::Pixmap::new(pixels, pixels)?;
    let transform = tiny_skia::Transform::from_translate(
        (pixels as f32 - size.width() * scale) * 0.5,
        (pixels as f32 - size.height() * scale) * 0.5,
    )
    .post_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
}

fn blit_icon(sheet: &mut tiny_skia::Pixmap, icon: FormatIcon, x: f32, y: f32, size: f32) {
    let pixels = (size * SCALE as f32).round() as u32;
    let Some(render) = icon.render(pixels) else {
        return;
    };
    let Some(source) = tiny_skia::Pixmap::from_vec(
        render,
        tiny_skia::IntSize::from_wh(pixels, pixels).expect("a square icon"),
    ) else {
        return;
    };
    blit(sheet, &source, x, y);
}

fn blit_site(
    sheet: &mut tiny_skia::Pixmap,
    cache: &mut HashMap<(String, u32), tiny_skia::Pixmap>,
    svg: &str,
    x: f32,
    y: f32,
    size: f32,
) {
    let pixels = (size * SCALE as f32).round() as u32;
    let key = (svg.to_owned(), pixels);
    if !cache.contains_key(&key) {
        let Some(render) = render_svg(svg, pixels) else {
            return;
        };
        cache.insert(key.clone(), render);
    }
    let source = &cache[&key];
    blit(sheet, source, x, y);
}

/// Alpha-composites one premultiplied RGBA pixmap onto another at the website's
/// 94% icon opacity.
fn blit(sheet: &mut tiny_skia::Pixmap, source: &tiny_skia::Pixmap, x: f32, y: f32) {
    let opacity = 240.0 / 255.0;
    let sheet_width = sheet.width() as i32;
    let sheet_height = sheet.height() as i32;
    let sheet_stride = sheet.width();
    let target = sheet.data_mut();
    let left = (x * SCALE as f32).round() as i32;
    let top = (y * SCALE as f32).round() as i32;
    for (index, pixel) in source.pixels().iter().enumerate() {
        let column = left + (index % source.width() as usize) as i32;
        let row = top + (index / source.width() as usize) as i32;
        if column < 0 || row < 0 || column >= sheet_width || row >= sheet_height {
            continue;
        }
        let alpha = (u16::from(pixel.alpha()) * 240 / 255) as u8;
        if alpha == 0 {
            continue;
        }
        let coverage = f32::from(alpha) / 255.0;
        let offset = ((row as u32 * sheet_stride + column as u32) * 4) as usize;
        let source = [
            (f32::from(pixel.red()) * opacity) as u32,
            (f32::from(pixel.green()) * opacity) as u32,
            (f32::from(pixel.blue()) * opacity) as u32,
        ];
        for channel in 0..3 {
            let under = f32::from(target[offset + channel]);
            target[offset + channel] =
                (source[channel] as f32 + under * (1.0 - coverage)).round() as u8;
        }
        let under = f32::from(target[offset + 3]);
        target[offset + 3] = (f32::from(alpha) + under * (1.0 - coverage)).round() as u8;
    }
}

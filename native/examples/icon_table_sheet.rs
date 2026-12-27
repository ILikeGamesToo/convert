// SPDX-License-Identifier: GPL-2.0-or-later

//! Draws a contact sheet of the native icon table beside the website's own
//! icons, either for every icon in the table or for a list of extensions.
//!
//! ```text
//! cargo run --example icon_table_sheet -- all-icons.png site-icons.json
//! cargo run --example icon_table_sheet -- newly-mapped.png site-icons.json tex sty dtx bib cls ai psd
//! ```
//!
//! The left icon in each cell is `icons::render`, the same rasteriser and data
//! the GUI uploads as a texture. The right icon is the website's own bundle
//! entry for the same icon, rendered straight from the `icons.json` that
//! `recipe/material-icons/assemble.ts` writes.

use std::{collections::HashMap, fs, path::PathBuf};

use convert_to_it_native::icons::{self, FormatIcon};
use resvg::{tiny_skia, usvg};

const SCALE: u32 = 2;
const MARGIN: f32 = 24.0;
const CELL_WIDTH: f32 = 220.0;
const CELL_HEIGHT: f32 = 78.0;
const HEADER_HEIGHT: f32 = 112.0;
const ICON_SIZE: f32 = 30.0;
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
    label: String,
    detail: String,
    icon: FormatIcon,
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let output = arguments.next().unwrap_or_else(|| "icon-table.png".into());
    let bundle_path = arguments
        .next()
        .expect("usage: icon_table_sheet <out.png> <site-icons.json> [extension...]");
    let bundle: Bundle = {
        let text = fs::read_to_string(&bundle_path).expect("could not read the site icon bundle");
        serde_json::from_str(&text).expect("the site icon bundle should be {icons, extensions}")
    };
    let extensions: Vec<String> = arguments.collect();

    let mut rows: Vec<Row> = if extensions.is_empty() {
        let mut rows: Vec<Row> = FormatIcon::ALL
            .into_iter()
            .map(|icon| Row {
                label: icon.site_name().to_owned(),
                detail: String::new(),
                icon,
            })
            .collect();
        rows.sort_by(|left, right| left.label.cmp(&right.label));
        rows
    } else {
        extensions
            .into_iter()
            .map(|extension| {
                let icon = icons::for_extension(&extension).unwrap_or(FormatIcon::File);
                Row {
                    label: extension,
                    detail: icon.site_name().to_owned(),
                    icon,
                }
            })
            .collect()
    };
    if rows.is_empty() {
        rows.push(Row {
            label: "file".into(),
            detail: String::new(),
            icon: FormatIcon::File,
        });
    }

    let columns = if rows.len() <= 8 { rows.len() } else { 8 };
    let grid_rows = rows.len().div_ceil(columns);
    let width = 2.0 * MARGIN + columns as f32 * CELL_WIDTH;
    let height = HEADER_HEIGHT + grid_rows as f32 * CELL_HEIGHT + 64.0;

    let chrome = chrome_svg(width, height, &rows, columns, grid_rows);
    let mut sheet = rasterise(&chrome);
    let mut site_renders: HashMap<(String, u32), tiny_skia::Pixmap> = HashMap::new();

    for (index, row) in rows.iter().enumerate() {
        let column = index % columns;
        let grid_row = index / columns;
        let left = MARGIN + column as f32 * CELL_WIDTH;
        let top = HEADER_HEIGHT + grid_row as f32 * CELL_HEIGHT;
        let site_svg = bundle
            .icons
            .get(row.icon.site_name())
            .cloned()
            .unwrap_or_else(|| row.icon.svg().to_owned());
        blit_icon(&mut sheet, row.icon, left + 18.0, top + 34.0, ICON_SIZE);
        blit_site(
            &mut sheet,
            &mut site_renders,
            &site_svg,
            left + CELL_WIDTH * 0.5 + 18.0,
            top + 34.0,
            ICON_SIZE,
        );
    }

    let (width, height) = (sheet.width(), sheet.height());
    let image = image::RgbaImage::from_raw(width, height, sheet.take())
        .expect("the sheet should be a full RGBA buffer");
    let path = PathBuf::from(&output);
    image.save(&path).expect("could not write the sheet");
    println!(
        "wrote {}x{} pixels to {} ({} icons, website column: site bundle)",
        width,
        height,
        path.display(),
        rows.len()
    );
}

fn chrome_svg(width: f32, height: f32, rows: &[Row], columns: usize, grid_rows: usize) -> String {
    let mut svg = String::new();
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
        "Convert to it! icon table: native app beside the website",
    ));
    svg.push_str(&text(
        22.0,
        70.0,
        12.5,
        MUTED,
        false,
        &format!(
            "{} icons in {} rows of {columns}. Left: what the native GUI draws (resvg over the vendored SVG). Right: the website's own bundle entry.",
            rows.len(),
            grid_rows
        ),
    ));
    svg.push_str(&text(
        22.0,
        88.0,
        12.5,
        MUTED,
        false,
        "Both on #202020. The website's icons are the ones recipe/material-icons/assemble.ts writes to icons.json.",
    ));

    for (index, row) in rows.iter().enumerate() {
        let column = index % columns;
        let grid_row = index / columns;
        let left = MARGIN + column as f32 * CELL_WIDTH;
        let top = HEADER_HEIGHT + grid_row as f32 * CELL_HEIGHT;
        svg.push_str(&format!(
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"8\" fill=\"{CARD}\"/>\
             <line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{BORDER}\" stroke-width=\"1\"/>",
            left,
            top + 2.0,
            CELL_WIDTH - 8.0,
            CELL_HEIGHT - 6.0,
            left + CELL_WIDTH * 0.5,
            top + 4.0,
            left + CELL_WIDTH * 0.5,
            top + CELL_HEIGHT - 6.0,
        ));
        svg.push_str(&text(left + 10.0, top + 17.0, 11.5, TEXT, true, &row.label));
        if !row.detail.is_empty() {
            svg.push_str(&text(
                left + 10.0,
                top + 30.0,
                9.5,
                MUTED,
                false,
                &row.detail,
            ));
        }
        svg.push_str(&text(left + 18.0, top + 73.0, 9.0, MUTED, false, "app"));
        svg.push_str(&text(
            left + CELL_WIDTH * 0.5 + 18.0,
            top + 73.0,
            9.0,
            MUTED,
            false,
            "site",
        ));
    }

    let footer = HEADER_HEIGHT + grid_rows as f32 * CELL_HEIGHT + 26.0;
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
        "The native table carries every extension the site maps, every icon it can draw, and the SVGs themselves.",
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

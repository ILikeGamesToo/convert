// SPDX-License-Identifier: GPL-2.0-or-later

//! Format icons, imported from the website.
//!
//! The website draws no icons of its own. `recipe/requirements.config.ts`
//! vendors `material-extensions/vscode-material-icon-theme` at a pinned commit,
//! `recipe/material-icons/assemble.ts` reduces it to a map of file extension to
//! icon name and a bundle of SVGs, and `src/ui/components/FileIcon/index.tsx`
//! resolves a file to one of those SVGs by extension, falling back to the file's
//! MIME type and then to a per-category default before it falls back to the
//! generic file icon. Every icon is a filled shape in a fixed colour, so the
//! format rows on the site are teal for images, red for audio, orange for video
//! and so on.
//!
//! This module replays that resolution over the same archive and draws the same
//! SVGs, rasterised through the `resvg` the rest of the app already uses.
//! `src/icons/site.rs` is the generated data: every extension the site maps to
//! an icon this app shows, and the SVGs themselves.

mod site;

use crate::{format::OutputFormat, input_format::InputFormat};

/// One icon the website can draw for a format.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FormatIcon {
    Audio,
    Document,
    Epub,
    /// The website's generic page: what it draws for a file it cannot name.
    File,
    Font,
    Html,
    Image,
    Json,
    Markdown,
    Pdf,
    Photoshop,
    Powerpoint,
    Svg,
    Table,
    Toml,
    Video,
    Word,
    Xml,
    Yaml,
    Zip,
}

impl FormatIcon {
    pub const ALL: [Self; 20] = [
        Self::Audio,
        Self::Document,
        Self::Epub,
        Self::File,
        Self::Font,
        Self::Html,
        Self::Image,
        Self::Json,
        Self::Markdown,
        Self::Pdf,
        Self::Photoshop,
        Self::Powerpoint,
        Self::Svg,
        Self::Table,
        Self::Toml,
        Self::Video,
        Self::Word,
        Self::Xml,
        Self::Yaml,
        Self::Zip,
    ];

    /// The icon's name in the website's bundle, which is how the generated
    /// table is keyed.
    pub fn site_name(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Document => "document",
            Self::Epub => "epub",
            Self::File => "file",
            Self::Font => "font",
            Self::Html => "html",
            Self::Image => "image",
            Self::Json => "json",
            Self::Markdown => "markdown",
            Self::Pdf => "pdf",
            Self::Photoshop => "adobe-photoshop",
            Self::Powerpoint => "powerpoint",
            Self::Svg => "svg",
            Self::Table => "table",
            Self::Toml => "toml",
            Self::Video => "video",
            Self::Word => "word",
            Self::Xml => "xml",
            Self::Yaml => "yaml",
            Self::Zip => "zip",
        }
    }

    /// The SVG the website draws for this icon.
    pub fn svg(self) -> &'static str {
        site::site_svg(self)
    }

    /// Rasterises the icon into `pixels` square, as premultiplied RGBA ready for
    /// a texture upload. The icon keeps its own colours and is centred in the
    /// square, so a non-square icon is not stretched.
    pub fn render(self, pixels: u32) -> Option<Vec<u8>> {
        let pixels = pixels.clamp(1, 512);
        let tree =
            resvg::usvg::Tree::from_str(self.svg(), &resvg::usvg::Options::default()).ok()?;
        let size = tree.size();
        let side = size.width().max(size.height());
        if side <= 0.0 {
            return None;
        }
        let scale = pixels as f32 / side;
        let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels, pixels)?;
        let transform = resvg::tiny_skia::Transform::from_translate(
            (pixels as f32 - size.width() * scale) * 0.5,
            (pixels as f32 - size.height() * scale) * 0.5,
        )
        .post_scale(scale, scale);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        Some(pixmap.take())
    }
}

/// The icon the website would draw for a file with this extension.
///
/// `FileIcon` first looks the whole extension up, then drops leading segments
/// one at a time, which is how `tar.gz` reaches the icon for `gz`. A miss here
/// is a miss on the site too, where it would move on to the file's MIME type.
pub fn for_extension(extension: &str) -> Option<FormatIcon> {
    let extension = extension
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    if extension.is_empty() {
        return None;
    }
    let mut candidate = extension.as_str();
    loop {
        if let Ok(index) = site::EXTENSIONS.binary_search_by(|(name, _)| (*name).cmp(candidate)) {
            return Some(site::EXTENSIONS[index].1);
        }
        let dot = candidate.find('.')?;
        candidate = &candidate[dot + 1..];
    }
}

/// The icon for an output format.
///
/// Every registered format resolves: the handful of extensions the theme's
/// table has no entry for take the icon the website's MIME fallback would pick
/// for the same kind of file, which is what it does when a bundle lookup misses.
pub fn for_output(format: OutputFormat) -> FormatIcon {
    let extension = format.extension();
    for_extension(extension)
        .or_else(|| mime_fallback(extension))
        .unwrap_or(FormatIcon::File)
}

/// The icon for an input format. `Any` and `Mixed` have no extension of their
/// own and take the generic file icon, as they do on the site.
pub fn for_input(format: InputFormat) -> FormatIcon {
    if matches!(format, InputFormat::Any | InputFormat::Mixed) {
        return FormatIcon::File;
    }
    let extension = format.canonical_extension().unwrap_or_default();
    for_extension(extension)
        .or_else(|| mime_fallback(extension))
        .unwrap_or(FormatIcon::File)
}

/// The website's second step, `mimeFallbackLogical`, for the extensions its
/// table does not name. It reads the file's MIME type where this app can only
/// say what kind of file it is, so each extension below states the MIME family
/// the app already knows it belongs to.
fn mime_fallback(extension: &str) -> Option<FormatIcon> {
    Some(match extension {
        // audio/basic
        "au" => FormatIcon::Audio,
        // application/vnd.comicbook+zip
        "cbz" => FormatIcon::Zip,
        // PDF-compatible Adobe Illustrator document
        "ai" => FormatIcon::Pdf,
        // LaTeX source document
        "tex" | "rtf" | "bbcode" => FormatIcon::Document,
        // image/svg+xml (gzip-compressed SVG)
        "svgz" => FormatIcon::Svg,
        // image/vnd.radiance, image/qoi, image/x-portable-arbitrarymap,
        // image/x-farbfeld, image/png (APNG)
        "apng" | "ff" | "gif87" | "hdr" | "jng" | "pam" | "qoi" | "psd" => FormatIcon::Image,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Every colour the icon covers enough to see, un-premultiplied so an
    /// edge pixel still reads as the colour it was filled with. Rasterisers
    /// round coverage differently across platforms and compiler versions, so
    /// the comparison that uses this allows a few units of slack; a fill that
    /// was dropped, tinted or swapped for another is nowhere near.
    fn drawn_colours(icon: FormatIcon) -> Vec<(u8, u8, u8)> {
        let pixels = icon.render(64).expect("the icon should rasterise");
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| pixel[3] >= 160)
            .map(|pixel| {
                let coverage = f32::from(pixel[3]) / 255.0;
                let channel = |value: u8| (f32::from(value) / coverage).round().min(255.0) as u8;
                (channel(pixel[0]), channel(pixel[1]), channel(pixel[2]))
            })
            .collect()
    }

    fn nearest(drawn: &[(u8, u8, u8)], fill: (u8, u8, u8)) -> (u8, u8, u8) {
        *drawn
            .iter()
            .min_by_key(|colour| {
                (0..3)
                    .map(|index| {
                        let channel = [colour.0, colour.1, colour.2][index] as i32;
                        let target = [fill.0, fill.1, fill.2][index] as i32;
                        (channel - target).abs()
                    })
                    .sum::<i32>()
            })
            .expect("the icon should draw something")
    }

    fn svg_fills(icon: FormatIcon) -> HashSet<(u8, u8, u8)> {
        let mut fills = HashSet::new();
        let mut rest = icon.svg();
        while let Some(at) = rest.find("fill=\"#") {
            let value = &rest[at + 7..];
            let Some(end) = value.find('"') else { break };
            let hex = &value[..end];
            if hex.len() == 6 {
                if let Ok(rgb) = u32::from_str_radix(hex, 16) {
                    fills.insert(((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
                }
            }
            rest = &value[end..];
        }
        fills
    }

    #[test]
    fn every_icon_has_its_own_name_and_svg() {
        let names: HashSet<_> = FormatIcon::ALL
            .iter()
            .map(|icon| icon.site_name())
            .collect();
        assert_eq!(names.len(), FormatIcon::ALL.len());
        for icon in FormatIcon::ALL {
            assert!(!icon.site_name().is_empty());
            assert!(
                icon.svg().starts_with("<svg"),
                "{} should be an SVG document",
                icon.site_name()
            );
        }
    }

    #[test]
    fn every_icon_draws_the_websites_colours() {
        for icon in FormatIcon::ALL {
            let fills = svg_fills(icon);
            assert!(
                !fills.is_empty(),
                "{} has no literal fill to check",
                icon.site_name()
            );
            let drawn = drawn_colours(icon);
            for fill in fills {
                let closest = nearest(&drawn, fill);
                let distance: i32 = (0..3)
                    .map(|index| {
                        let channel = [closest.0, closest.1, closest.2][index] as i32;
                        let target = [fill.0, fill.1, fill.2][index] as i32;
                        (channel - target).abs()
                    })
                    .sum();
                assert!(
                    distance <= 8,
                    "{} should draw #{:02x}{:02x}{:02x}, closest was #{:02x}{:02x}{:02x}",
                    icon.site_name(),
                    fill.0,
                    fill.1,
                    fill.2,
                    closest.0,
                    closest.1,
                    closest.2
                );
            }
        }
    }

    #[test]
    fn extensions_resolve_the_way_the_site_resolves_them() {
        assert_eq!(for_extension("png"), Some(FormatIcon::Image));
        assert_eq!(for_extension(".JPG"), Some(FormatIcon::Image));
        assert_eq!(for_extension("jpeg"), Some(FormatIcon::Image));
        assert_eq!(for_extension("mp3"), Some(FormatIcon::Audio));
        assert_eq!(for_extension("mp4"), Some(FormatIcon::Video));
        assert_eq!(for_extension("zip"), Some(FormatIcon::Zip));
        assert_eq!(for_extension("docx"), Some(FormatIcon::Word));
        assert_eq!(for_extension("xlsx"), Some(FormatIcon::Table));
        assert_eq!(for_extension("pptx"), Some(FormatIcon::Powerpoint));
        assert_eq!(for_extension("md"), Some(FormatIcon::Markdown));
        assert_eq!(for_extension("yml"), Some(FormatIcon::Yaml));
        // The site strips leading segments until the table answers.
        assert_eq!(for_extension("tar.gz"), Some(FormatIcon::Zip));
        assert_eq!(for_extension("tgz"), Some(FormatIcon::Zip));
        // Extensions the theme has no entry for stay unmapped here, so the
        // caller decides the fallback exactly as the website's MIME step would.
        assert_eq!(for_extension("cbz"), None);
        assert_eq!(for_extension("hdr"), None);
        assert_eq!(for_extension(""), None);
        assert_eq!(for_extension("no-such-extension"), None);
    }

    #[test]
    fn every_output_format_has_an_icon_the_site_draws() {
        for format in OutputFormat::ALL {
            let icon = for_output(format);
            assert_ne!(
                icon,
                FormatIcon::File,
                "{} should not fall back to the generic page",
                format.extension()
            );
            assert!(icon.render(18).is_some());
        }
        assert_eq!(for_output(OutputFormat::Png), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Jpeg), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Mp3), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::Ogg), FormatIcon::Video);
        assert_eq!(for_output(OutputFormat::Mp4), FormatIcon::Video);
        assert_eq!(for_output(OutputFormat::Mov), FormatIcon::Video);
        assert_eq!(for_output(OutputFormat::Avi), FormatIcon::Video);
        assert_eq!(for_output(OutputFormat::Zip), FormatIcon::Zip);
        assert_eq!(for_output(OutputFormat::TarGz), FormatIcon::Zip);
        assert_eq!(for_output(OutputFormat::Cbz), FormatIcon::Zip);
        assert_eq!(for_output(OutputFormat::Pdf), FormatIcon::Pdf);
        assert_eq!(for_output(OutputFormat::Csv), FormatIcon::Table);
        assert_eq!(for_output(OutputFormat::Json), FormatIcon::Json);
        assert_eq!(for_output(OutputFormat::Svg), FormatIcon::Svg);
        assert_eq!(for_output(OutputFormat::Svgz), FormatIcon::Svg);
        assert_eq!(for_output(OutputFormat::Epub), FormatIcon::Epub);
        assert_eq!(for_output(OutputFormat::Html), FormatIcon::Html);
        assert_eq!(for_output(OutputFormat::Markdown), FormatIcon::Markdown);
        assert_eq!(for_output(OutputFormat::Ttf), FormatIcon::Font);
        assert_eq!(for_output(OutputFormat::Woff2), FormatIcon::Font);
        assert_eq!(for_output(OutputFormat::Yaml), FormatIcon::Yaml);
        assert_eq!(for_output(OutputFormat::Toml), FormatIcon::Toml);
        assert_eq!(for_output(OutputFormat::Au), FormatIcon::Audio);
    }

    #[test]
    fn every_input_format_has_an_icon_the_site_draws() {
        let formats = [
            InputFormat::Png,
            InputFormat::Jpeg,
            InputFormat::Webp,
            InputFormat::Gif,
            InputFormat::Bmp,
            InputFormat::Tiff,
            InputFormat::Ico,
            InputFormat::Pnm,
            InputFormat::Tga,
            InputFormat::Qoi,
            InputFormat::Hdr,
            InputFormat::Farbfeld,
            InputFormat::Dds,
            InputFormat::Svg,
            InputFormat::Avif,
            InputFormat::Heic,
            InputFormat::Apng,
            InputFormat::Jxl,
            InputFormat::Jng,
            InputFormat::Text,
            InputFormat::Csv,
            InputFormat::Json,
            InputFormat::Yaml,
            InputFormat::Toml,
            InputFormat::Pdf,
            InputFormat::Wav,
            InputFormat::Mp3,
            InputFormat::Flac,
            InputFormat::Ogg,
            InputFormat::Opus,
            InputFormat::M4a,
            InputFormat::Aac,
            InputFormat::Aiff,
            InputFormat::Ac3,
            InputFormat::Video,
            InputFormat::Archive,
            InputFormat::Rar,
            InputFormat::SevenZip,
            InputFormat::Ttf,
            InputFormat::Otf,
            InputFormat::Woff,
            InputFormat::Woff2,
            InputFormat::Docx,
            InputFormat::Xlsx,
            InputFormat::Xls,
            InputFormat::Pptx,
            InputFormat::Odt,
            InputFormat::Ods,
            InputFormat::Epub,
            InputFormat::Html,
            InputFormat::Markdown,
            InputFormat::Any,
            InputFormat::Mixed,
        ];
        for format in formats {
            if matches!(format, InputFormat::Any | InputFormat::Mixed) {
                assert_eq!(for_input(format), FormatIcon::File);
                continue;
            }
            let icon = for_input(format);
            assert_ne!(
                icon,
                FormatIcon::File,
                "{} should not fall back to the generic page",
                format.canonical_extension().unwrap_or_default()
            );
        }
        assert_eq!(for_input(InputFormat::Png), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Heic), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Qoi), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Mp3), FormatIcon::Audio);
        assert_eq!(for_input(InputFormat::M4a), FormatIcon::Audio);
        assert_eq!(for_input(InputFormat::Docx), FormatIcon::Word);
        assert_eq!(for_input(InputFormat::Ods), FormatIcon::Table);
        assert_eq!(for_input(InputFormat::Pptx), FormatIcon::Powerpoint);
        assert_eq!(for_input(InputFormat::Rar), FormatIcon::Zip);
        assert_eq!(for_input(InputFormat::SevenZip), FormatIcon::Zip);
    }
}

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
//! `src/icons/site.rs` is the generated data: every extension the site maps,
//! every icon it can draw, and the SVGs themselves.

mod site;

pub use site::FormatIcon;

use crate::{format::OutputFormat, input_format::InputFormat};

impl FormatIcon {
    pub const ALL: [Self; site::ICON_COUNT] = site::ALL;

    /// The icon's name in the website's bundle, which is how the generated
    /// table is keyed.
    pub fn site_name(self) -> &'static str {
        site::site_name(self)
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
/// table has no entry for take the icon the website's MIME or category fallback
/// would pick for the same kind of file, which is what it does when a bundle
/// lookup misses.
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

/// The website's second step, `mimeFallbackLogical`, and its per-category
/// default, for the extensions its table does not name. It reads the file's
/// MIME type where this app can only say what kind of file it is, so each
/// extension below states the MIME family or category the app already knows it
/// belongs to.
fn mime_fallback(extension: &str) -> Option<FormatIcon> {
    Some(match extension {
        // audio/basic
        "au" | "ac4" | "ace" | "alaw" | "alp" | "apm" | "aptx" | "aptx_hd" | "binka" | "bit"
        | "brstm" | "codec2" | "codec2raw" | "dfpwm" | "dts" | "dtshd" | "eac3" | "f32be"
        | "f32le" | "f64be" | "f64le" | "g722" | "latm" | "lbc" | "mulaw" | "oga" | "oma"
        | "qoa" | "rtttl" | "s16be" | "s16le" | "s24be" | "s24le" | "s32be" | "s32le" | "s8"
        | "sbc" | "spx" | "tco" | "tta" | "u16be" | "u16le" | "u24be" | "u24le" | "u32be"
        | "u32le" | "u8" | "vidc" | "flo" | "667" | "669" | "amf" | "ams" | "c67" | "cba"
        | "dbm" | "digi" | "dmf" | "dsm" | "dsym" | "dtm" | "etx" | "fc" | "fc13" | "fc14"
        | "fmt" | "fst" | "ftm" | "gdm" | "gmc" | "gt2" | "gtk" | "ice" | "imf" | "ims" | "j2b"
        | "m15" | "mdl" | "med" | "mmcmp" | "mms" | "mo3" | "mptm" | "mt2" | "nst" | "okt"
        | "oxm" | "plm" | "psm" | "pt36" | "puma" | "rtm" | "s3m" | "sfx" | "sfx2" | "smod"
        | "st26" | "stk" | "stm" | "stx" | "symmod" | "tcb" | "ult" | "umx" | "unic" | "wow"
        | "xm" | "xmf" | "xpk" | "m4b" => FormatIcon::Audio,
        // application/vnd.comicbook+zip
        "cbz" | "cbt" | "cb7" | "sb3" | "lzh" => FormatIcon::Zip,
        // image/x-brarchive: the site's MIME fallback maps image/* to the image icon
        "brarchive" => FormatIcon::Image,
        // text/bbcode and the pandoc markup extensions the theme's table does
        // not name: the site's MIME fallback maps text/* to the document icon,
        // and the XML-based ones fall through to the document category.
        // application/x-mobipocket-ebook and application/vnd.amazon.mobi8-ebook
        // are not MIME families the site maps, so FileIcon falls through to the
        // category default for Category.DOCUMENT; application/PCLm likewise.
        "bbcode" | "fb2" | "org" | "wiki" | "dj" | "textile" | "t2t" | "creole" | "dokuwiki"
        | "haddock" | "jira" | "muse" | "tikiwiki" | "twiki" | "vimwiki" | "1" | "ris" | "bits"
        | "endnotexml" | "fodt" | "mml" | "icml" | "ansi" | "markua" | "texi" | "xwiki"
        | "zimwiki" | "mobi" | "azw3" | "pclm" | "grub" | "musicxml" | "hwpx" | "bat" | "sh"
        | "lrc" => FormatIcon::Document,
        // image/x-jbig2: the site's MIME fallback maps image/* to the image icon
        "jb2" => FormatIcon::Image,
        // application/x-rpgmvp is not a MIME family the site maps, so its
        // FileIcon falls through to the category default for Category.IMAGE
        "rpgmvp" => FormatIcon::Image,
        // image/svg+xml: the site's MIME fallback maps image/* to the image icon
        "svgz" => FormatIcon::Image,
        // image/vnd.radiance, image/qoi, image/x-portable-arbitrarymap,
        // image/x-farbfeld, image/png (APNG)
        "apng" | "ff" | "gif87" | "hdr" | "pam" | "pkm" | "piskel" | "qoi" | "fits" => {
            FormatIcon::Image
        }
        // application/bson and application/protobuf are not in the theme's
        // extension table and fall through to the site's category default for
        // Category.DATA, which is the JSON icon.
        "bson" | "pbf" | "nbt" | "snbt" | "schematic" | "schem" | "litematic" | "cgp" | "level"
        | "gmd" | "gdlvl" | "ecmap" | "cmap" | "puzzle" | "molecule" | "wld" | "bsor" | "dem"
        | "xspf" | "jspf" => FormatIcon::Json,
        "ppk" => FormatIcon::Key,
        "bbmodel" | "obj" => FormatIcon::Icon3d,
        "exe" | "elf" => FormatIcon::Javascript,
        // application/vnd.sqlite3 is not in the theme's extension table; the
        // site's category default for Category.DATABASE is the database icon.
        "itdb" => FormatIcon::Database,
        // video/* and the FFmpeg video containers whose MIME is application/*
        // but whose category is video: the site's MIME fallback and category
        // default both draw the video icon.
        "3g2" | "3gp" | "amv" | "asf" | "avs2" | "avs3" | "cavsvideo" | "dirac" | "dnxhd"
        | "dv" | "evc" | "f4v" | "gxf" | "h261" | "h263" | "h264" | "hevc" | "mj2" | "mjpg"
        | "mpeg2video" | "mpegtsraw" | "mpegvideo" | "mxf" | "mxf_d10" | "nsv" | "nut" | "roq"
        | "rpl" | "vc1" | "vvc" | "wtv" | "yuv4mpegpipe" | "3dostr" | "4xm" | "a64" | "acm"
        | "adf" | "adx" | "afc" | "aix" | "alias_pix" | "anm" | "apac" | "apc" | "apv"
        | "argo_asf" | "argo_brp" | "argo_cvg" | "asf_o" | "avm2" | "avr" | "avs"
        | "bethsoftvid" | "bfi" | "bfstm" | "bitpacked" | "bmv" | "boa" | "bonk"
        | "brender_pix" | "c93" | "cdg" | "cdxl" | "cine" | "daud" | "dcstr" | "derf" | "dfa"
        | "dhav" | "dsf" | "dsicin" | "dvbsub" | "dvbtxt" | "dxa" | "ea" | "ea_cdata" | "epaf"
        | "film_cpk" | "filmstrip" | "flic" | "fsb" | "fwse" | "g726" | "g726le" | "g728"
        | "g729" | "gdv" | "genh" | "hca" | "hcom" | "hnm" | "hxvs" | "iamf" | "idcin" | "idf"
        | "iff" | "ifv" | "ingenient" | "ipmovie" | "ipu" | "ircam" | "ismv" | "iss" | "iv8"
        | "ivf" | "ivr" | "jpegxl_anim" | "jv" | "kux" | "kvag" | "laf" | "lc3" | "live_flv"
        | "lmlm4" | "loas" | "luodat" | "lvf" | "lxf" | "mcc" | "mgsts" | "mjpeg_2000" | "mlp"
        | "mlv" | "mods" | "moflex" | "mpc8" | "msf" | "msnwctcp" | "msp" | "mtaf" | "mtv"
        | "mv" | "mxg" | "nc" | "nistsphere" | "nsp" | "nuv" | "obu" | "osq" | "paf" | "pdv"
        | "pmp" | "pp_bnk" | "psp" | "psxstr" | "pva" | "pvf" | "qta" | "rawvideo" | "rcwt"
        | "redspark" | "rka" | "rl2" | "rsd" | "rso" | "s337m" | "sbg" | "scc" | "scd" | "sdns"
        | "sdr2" | "sds" | "sdx" | "ser" | "sga" | "shn" | "siff" | "simbiosis_imx" | "smjpeg"
        | "smush" | "sox" | "spdif" | "svag" | "svs" | "tak" | "tedcaptions" | "thp"
        | "tiertexseq" | "tmv" | "truehd" | "txd" | "ty" | "usm" | "v210" | "v210x" | "vag"
        | "vc1test" | "vividas" | "vivo" | "vmd" | "vpk" | "w64" | "wady" | "wavarc"
        | "wc3movie" | "wsaud" | "wsvqa" | "wve" | "xa" | "xbin" | "xmd" | "xmv" | "xvag"
        | "xwma" | "yop" => FormatIcon::Video,
        // The ImageMagick and niche image extensions the theme's table does
        // not name: every one is an image MIME family, so the site's MIME
        // fallback draws the image icon. KRZ is the exception: the site files
        // it under Category.ARCHIVE, so its category default is the zip icon.
        "jp2" | "j2k" | "j2c" | "jpc" | "jpm" | "jpt" | "jps" | "pcx" | "xpm" | "xbm" | "wbmp"
        | "vst" | "sgi" | "sf3" | "rgb" | "ras" | "ptif" | "pfm" | "pct" | "g3" | "group4"
        | "dpx" | "ani" | "dcm" | "sti" | "mpo" | "ps" | "epi" | "xps" | "pcl" | "pfa" | "pfb"
        | "vtf" | "rgba" | "apf" | "otb" | "jxr" | "pwg" | "bruh" => FormatIcon::Image,
        "krz" | "wad" | "ic" | "gmd2" => FormatIcon::Zip,
        "mbr" | "gpt" => FormatIcon::Disc,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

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
        let svg = icon.svg();
        for attribute in ["fill=\"#", "stroke=\"#", "stop-color=\"#"] {
            let mut rest = svg;
            while let Some(at) = rest.find(attribute) {
                let value = &rest[at + attribute.len()..];
                let Some(end) = value.find('"') else { break };
                let hex = &value[..end];
                if hex.len() == 6 {
                    if let Ok(rgb) = u32::from_str_radix(hex, 16) {
                        fills.insert(((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
                    }
                }
                rest = &value[end..];
            }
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
        let mut rendered: HashMap<&'static str, Vec<(u8, u8, u8)>> = HashMap::new();
        for icon in FormatIcon::ALL {
            let fills = svg_fills(icon);
            assert!(
                !fills.is_empty(),
                "{} has no literal fill to check",
                icon.site_name()
            );
            let drawn = rendered
                .entry(icon.svg())
                .or_insert_with(|| drawn_colours(icon));
            // Some of the theme's icons paint one path over another or use a
            // gradient, so not every declared colour survives rasterisation.
            // At least one of the icon's own colours must be visible, which is
            // enough to catch a blank, tinted or swapped SVG.
            let visible = fills.iter().any(|fill| {
                let closest = nearest(drawn, *fill);
                let distance: i32 = (0..3)
                    .map(|index| {
                        let channel = [closest.0, closest.1, closest.2][index] as i32;
                        let target = [fill.0, fill.1, fill.2][index] as i32;
                        (channel - target).abs()
                    })
                    .sum();
                distance <= 8
            });
            assert!(
                visible,
                "{} should draw at least one of its declared colours",
                icon.site_name()
            );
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
        // The website's own language extensions and the theme's LaTeX and
        // Illustrator entries are in the table too.
        assert_eq!(for_extension("tex"), Some(FormatIcon::Tex));
        assert_eq!(for_extension("sty"), Some(FormatIcon::Sty));
        assert_eq!(for_extension("dtx"), Some(FormatIcon::Dtx));
        assert_eq!(for_extension("bib"), Some(FormatIcon::Bibliography));
        assert_eq!(for_extension("cls"), Some(FormatIcon::Tex));
        assert_eq!(for_extension("ai"), Some(FormatIcon::AdobeIllustrator));
        assert_eq!(for_extension("psd"), Some(FormatIcon::AdobePhotoshop));
        assert_eq!(for_extension("rtf"), Some(FormatIcon::Word));
        assert_eq!(for_extension("xml"), Some(FormatIcon::Xml));
        assert_eq!(for_extension("rs"), Some(FormatIcon::Rust));
        assert_eq!(for_extension("py"), Some(FormatIcon::Python));
        assert_eq!(for_extension("ts"), Some(FormatIcon::Typescript));
        // Extensions the theme has no entry for stay unmapped here, so the
        // caller decides the fallback exactly as the website's MIME step would.
        assert_eq!(for_extension("cbz"), None);
        assert_eq!(for_extension("hdr"), None);
        assert_eq!(for_extension("bbcode"), None);
        assert_eq!(for_extension("rpgmvp"), None);
        assert_eq!(for_extension(""), None);
        assert_eq!(for_extension("no-such-extension"), None);
    }

    #[test]
    fn every_site_extension_resolves_to_its_icon() {
        assert_eq!(
            site::EXTENSIONS.len(),
            1420,
            "the pinned theme's map has 1420 extensions; regenerate with the example when the pin moves"
        );
        let mut previous: Option<&str> = None;
        for (extension, icon) in site::EXTENSIONS {
            // Both the site and this resolver strip a leading dot before the
            // lookup, so dot-prefixed keys are reachable only through the table.
            if !extension.starts_with('.') {
                assert_eq!(for_extension(extension), Some(*icon), "{extension}");
            }
            assert!(!icon.site_name().is_empty());
            if let Some(previous) = previous {
                assert!(
                    previous < *extension,
                    "the extension table should be sorted for binary search: {previous} before {extension}"
                );
            }
            previous = Some(extension);
        }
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
        assert_eq!(for_output(OutputFormat::Svgz), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Epub), FormatIcon::Epub);
        assert_eq!(for_output(OutputFormat::Html), FormatIcon::Html);
        assert_eq!(for_output(OutputFormat::Markdown), FormatIcon::Markdown);
        assert_eq!(for_output(OutputFormat::Ttf), FormatIcon::Font);
        assert_eq!(for_output(OutputFormat::Woff2), FormatIcon::Font);
        assert_eq!(for_output(OutputFormat::Yaml), FormatIcon::Yaml);
        assert_eq!(for_output(OutputFormat::Toml), FormatIcon::Toml);
        assert_eq!(for_output(OutputFormat::Au), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::Latex), FormatIcon::Tex);
        assert_eq!(for_output(OutputFormat::Ai), FormatIcon::AdobeIllustrator);
        assert_eq!(for_output(OutputFormat::Psd), FormatIcon::AdobePhotoshop);
        assert_eq!(for_output(OutputFormat::Rtf), FormatIcon::Word);
        assert_eq!(for_output(OutputFormat::Xml), FormatIcon::Xml);
        assert_eq!(for_output(OutputFormat::Sqlite), FormatIcon::Database);
        assert_eq!(for_output(OutputFormat::Py), FormatIcon::Python);
        assert_eq!(for_output(OutputFormat::Bat), FormatIcon::Console);
        assert_eq!(for_input(InputFormat::Har), FormatIcon::Json);
        assert_eq!(for_input(InputFormat::Sqlite), FormatIcon::Database);
        assert_eq!(for_input(InputFormat::Itdb), FormatIcon::Database);
        assert_eq!(for_output(OutputFormat::Aac), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::Ac3), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::Aiff), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::M4a), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::Mkv), FormatIcon::Video);
        assert_eq!(for_output(OutputFormat::Cur), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Dds), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Eps), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Ps), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Epi), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Pcl), FormatIcon::Image);
        // The theme's extension table files `.mpc` under Musepack audio, so
        // the site draws the audio icon for the extension before MIME or
        // category fallback can run.
        assert_eq!(for_output(OutputFormat::Mpc), FormatIcon::Audio);
        assert_eq!(for_output(OutputFormat::Icns), FormatIcon::Image);
        assert_eq!(for_output(OutputFormat::Xlsx), FormatIcon::Table);
        assert_eq!(for_output(OutputFormat::Bbcode), FormatIcon::Document);
    }

    #[test]
    fn ffmpeg_video_extensions_resolve_to_the_site_icon() {
        for format in [
            OutputFormat::Wmv,
            OutputFormat::Flv,
            OutputFormat::Mpg,
            OutputFormat::Ogv,
            OutputFormat::ThreeGp,
            OutputFormat::ThreeG2,
            OutputFormat::Hevc,
            OutputFormat::H264,
            OutputFormat::M4v,
            OutputFormat::Vob,
            OutputFormat::Mxf,
            OutputFormat::Asf,
            OutputFormat::Wtv,
            OutputFormat::F4v,
            OutputFormat::Dv,
            OutputFormat::Mjpg,
            OutputFormat::Mpeg2Video,
            OutputFormat::Vc1,
            OutputFormat::Vvc,
            OutputFormat::Avs2,
            OutputFormat::Avs3,
            OutputFormat::CavsVideo,
            OutputFormat::Dirac,
            OutputFormat::Dnxhd,
            OutputFormat::Evc,
            OutputFormat::H261,
            OutputFormat::H263,
            OutputFormat::Nut,
            OutputFormat::Rm,
            OutputFormat::Roq,
            OutputFormat::Yuv4MpegPipe,
            OutputFormat::Gxf,
            OutputFormat::MxfD10,
            OutputFormat::Amv,
        ] {
            assert_eq!(
                for_output(format),
                FormatIcon::Video,
                "{} should draw the video icon",
                format.extension()
            );
        }
        // The site's extension map names `ts` as TypeScript and `swf` as Flash,
        // and the extension lookup wins over the MIME fallback there too.
        assert_eq!(for_output(OutputFormat::Ts), FormatIcon::Typescript);
        assert_eq!(for_output(OutputFormat::Swf), FormatIcon::Flash);
        for extension in [
            "3gp",
            "3g2",
            "hevc",
            "h264",
            "mxf",
            "asf",
            "wtv",
            "f4v",
            "dv",
            "mjpg",
            "mpeg2video",
            "vc1",
            "vvc",
            "avs2",
            "avs3",
            "cavsvideo",
            "dirac",
            "dnxhd",
            "evc",
            "h261",
            "h263",
            "nut",
            "roq",
            "yuv4mpegpipe",
            "gxf",
            "mxf_d10",
            "amv",
            "mj2",
            "nsv",
            "rpl",
            "mpegvideo",
            "mpegtsraw",
        ] {
            assert_eq!(for_extension(extension), None, "{extension}");
        }
    }

    #[test]
    fn every_input_format_has_an_icon_the_site_draws() {
        for format in InputFormat::SELECTABLE
            .into_iter()
            .chain([InputFormat::Mixed])
        {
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
        assert_eq!(for_input(InputFormat::Psd), FormatIcon::AdobePhotoshop);
        assert_eq!(for_input(InputFormat::Rpgmvp), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Xml), FormatIcon::Xml);
        assert_eq!(for_input(InputFormat::Rtf), FormatIcon::Word);
        assert_eq!(for_input(InputFormat::Latex), FormatIcon::Tex);
        assert_eq!(for_input(InputFormat::Audio), FormatIcon::Audio);
        assert_eq!(for_input(InputFormat::Aiff), FormatIcon::Audio);
        assert_eq!(for_input(InputFormat::Ac3), FormatIcon::Audio);
        assert_eq!(for_input(InputFormat::Aac), FormatIcon::Audio);
        assert_eq!(for_input(InputFormat::Dds), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Jng), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Eps), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Ps), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Epi), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Xps), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Pcl), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Pfa), FormatIcon::Image);
        assert_eq!(for_input(InputFormat::Pfb), FormatIcon::Image);
    }
}

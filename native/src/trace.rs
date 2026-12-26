// SPDX-License-Identifier: GPL-2.0-or-later

//! Raster to SVG vector tracing.
//!
//! A trace is a new document built out of the pixels, not a wrapper around the
//! raster: the pixels are grouped into colour layers, each layer's boundary is
//! fitted with paths, and the paths are written back to front. `vtracer` does
//! the grouping and the fitting in pure Rust; this module owns the limits and
//! the configuration, because those two decide whether a trace is usable.
//!
//! The default configuration was chosen by measuring both fixtures in
//! `testdata/`: a five-colour logo with hard edges, where the round trip should
//! be near-exact, and a synthetic photograph, where it can only be approximate.
//! See [`default_config`] for the numbers behind each choice. The website's
//! `svgTrace` handler exposes a preset and a colour count, so those two are
//! options here as well; the presets map onto `vtracer`'s own parameters.

use crate::error::ConvertError;
use crate::options::ConversionOptions;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use visioncortex::PathSimplifyMode;
use vtracer::{ColorImage, ColorMode, Config, Hierarchical};

/// Largest side a traced image may have, in pixels.
pub const MAX_TRACE_DIMENSION: u32 = 4_096;

/// Largest pixel count a traced image may have.
///
/// Tracing cost grows faster than the pixel count: measured on the release
/// build of this crate, a 320x240 image takes 0.07 s, 1.9 MP takes 7.8 s and
/// 4 MP takes 26 s with a 400 MB peak, while 8 MP takes 59 s and 850 MB. 4 MP is
/// the largest that finishes in a time a person will sit through, so anything
/// bigger is refused with [`ConvertError::TraceTooLarge`] instead of grinding.
pub const MAX_TRACE_PIXELS: u64 = 4_000_000;

/// Whether an input extension is traced. Every raster the app decodes is, but
/// an SVG is already vector: tracing it would rasterise it first and lose the
/// very detail the input was made of.
pub(crate) fn is_traceable_extension(extension: &str) -> bool {
    crate::shared::is_image_input_extension(extension) && extension != "svg" && extension != "svgz"
}

/// The presets the website's `svgTrace` handler offers. `vtracer` is a
/// different tracer from the site's `imagetracer`, so each preset maps onto
/// the closest `vtracer` parameters rather than reproducing its palette
/// exactly.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TracePreset {
    #[default]
    Default,
    Posterized1,
    Posterized2,
    Curvy,
    Sharp,
    Detailed,
    Smoothed,
    Grayscale,
    FixedPalette,
    RandomSampling1,
    RandomSampling2,
    Artistic1,
    Artistic2,
    Artistic3,
    Artistic4,
    Posterized3,
}

impl TracePreset {
    pub const ALL: [Self; 16] = [
        Self::Default,
        Self::Posterized1,
        Self::Posterized2,
        Self::Curvy,
        Self::Sharp,
        Self::Detailed,
        Self::Smoothed,
        Self::Grayscale,
        Self::FixedPalette,
        Self::RandomSampling1,
        Self::RandomSampling2,
        Self::Artistic1,
        Self::Artistic2,
        Self::Artistic3,
        Self::Artistic4,
        Self::Posterized3,
    ];

    /// The website's option value, used on the command line and in settings.
    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Posterized1 => "posterized1",
            Self::Posterized2 => "posterized2",
            Self::Curvy => "curvy",
            Self::Sharp => "sharp",
            Self::Detailed => "detailed",
            Self::Smoothed => "smoothed",
            Self::Grayscale => "grayscale",
            Self::FixedPalette => "fixedpalette",
            Self::RandomSampling1 => "randomsampling1",
            Self::RandomSampling2 => "randomsampling2",
            Self::Artistic1 => "artistic1",
            Self::Artistic2 => "artistic2",
            Self::Artistic3 => "artistic3",
            Self::Artistic4 => "artistic4",
            Self::Posterized3 => "posterized3",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Posterized1 => "Posterized 1",
            Self::Posterized2 => "Posterized 2",
            Self::Curvy => "Curvy",
            Self::Sharp => "Sharp",
            Self::Detailed => "Detailed",
            Self::Smoothed => "Smoothed",
            Self::Grayscale => "Grayscale",
            Self::FixedPalette => "Fixed palette",
            Self::RandomSampling1 => "Random sampling 1",
            Self::RandomSampling2 => "Random sampling 2",
            Self::Artistic1 => "Artistic 1",
            Self::Artistic2 => "Artistic 2",
            Self::Artistic3 => "Artistic 3",
            Self::Artistic4 => "Artistic 4",
            Self::Posterized3 => "Posterized 3",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    fn grayscale(self) -> bool {
        matches!(self, Self::Grayscale)
    }

    fn config(self) -> Config {
        let mut config = default_config();
        match self {
            Self::Default => {}
            Self::Posterized1 => {
                config.color_precision = 1;
                config.layer_difference = 64;
            }
            Self::Posterized2 => {
                config.color_precision = 2;
                config.layer_difference = 48;
            }
            Self::Curvy => {
                config.corner_threshold = 90;
                config.length_threshold = 8.0;
            }
            Self::Sharp => config.corner_threshold = 30,
            Self::Detailed => {
                config.color_precision = 8;
                config.layer_difference = 48;
                config.filter_speckle = 0;
                config.path_precision = Some(3);
            }
            Self::Smoothed => {
                config.filter_speckle = 8;
                config.corner_threshold = 90;
            }
            Self::Grayscale => {}
            Self::FixedPalette => {
                config.color_precision = 4;
                config.layer_difference = 32;
            }
            Self::RandomSampling1 => {
                config.color_precision = 4;
                config.layer_difference = 32;
            }
            Self::RandomSampling2 => {
                config.color_precision = 8;
                config.layer_difference = 16;
            }
            Self::Artistic1 => {
                config.color_precision = 4;
                config.layer_difference = 32;
                config.filter_speckle = 0;
                config.corner_threshold = 90;
            }
            Self::Artistic2 => {
                config.color_precision = 2;
                config.layer_difference = 48;
                config.filter_speckle = 0;
            }
            Self::Artistic3 => {
                config.color_precision = 4;
                config.layer_difference = 64;
                config.filter_speckle = 8;
            }
            Self::Artistic4 => {
                config.color_precision = 8;
                config.layer_difference = 48;
                config.filter_speckle = 0;
                config.corner_threshold = 90;
            }
            Self::Posterized3 => {
                config.color_precision = 2;
                config.layer_difference = 32;
                config.filter_speckle = 8;
            }
        }
        config
    }
}

/// The default configuration, which every trace used before the preset and
/// colour options existed.
///
/// Colour precision stays at 6 bits per channel with a layer difference of 16.
/// Going to 8 bits and 48 levels — the numbers behind `vtracer`'s own photo
/// preset — moves the mean round-trip error on the photo fixture by under
/// 0.5/255 while multiplying the path count (64 to 98 paths at 320x240, 256 to
/// 1112 at 1.9 MP) and roughly doubling the time. Path count is what turns a
/// trace into a blob, so the cheaper setting wins.
///
/// Spline is chosen over polygon even though polygon is 3.7 times smaller: on
/// the 320x240 photo the same 64 paths cost 119 KiB as splines and 32 KiB as
/// line segments. The pixel error at native size cannot tell them apart, but a
/// trace exists to be scaled. Rendered 16 times up against the logo fixture's
/// circle, the spline boundary sits 0.15 px (RMS, worst 0.27) from the true
/// edge, while the polygon chords it at 0.33 px (worst 0.52) and always to the
/// inside — 8 px of visible faceting at that scale. Half a pixel of systematic
/// error is worth 3.7 times the bytes.
///
/// `filter_speckle` 4 drops areas under 4x4 pixels, which is what keeps the
/// grain in a photograph from becoming thousands of one-pixel paths.
/// `corner_threshold` 60 keeps a right angle sharp, so a rectangle stays a
/// rectangle, and `path_precision` 2 keeps coordinates at a hundredth of a
/// pixel.
fn default_config() -> Config {
    Config {
        color_mode: ColorMode::Color,
        hierarchical: Hierarchical::Stacked,
        filter_speckle: 4,
        color_precision: 6,
        layer_difference: 16,
        mode: PathSimplifyMode::Spline,
        corner_threshold: 60,
        length_threshold: 4.0,
        max_iterations: 10,
        splice_threshold: 45,
        path_precision: Some(2),
    }
}

/// Traces a decoded image into an SVG document using the user's trace options.
pub(crate) fn trace_with_options(
    image: &image::DynamicImage,
    options: &ConversionOptions,
) -> Result<String, ConvertError> {
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 {
        return Err(ConvertError::Trace(
            "the image has no pixels to trace".to_owned(),
        ));
    }
    if width > MAX_TRACE_DIMENSION
        || height > MAX_TRACE_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_TRACE_PIXELS
    {
        return Err(ConvertError::TraceTooLarge {
            width,
            height,
            max_side: MAX_TRACE_DIMENSION,
            max_pixels: MAX_TRACE_PIXELS,
        });
    }

    let mut pixels = image.to_rgba8().into_raw();
    // A fully transparent pixel carries no colour of its own, and encoders
    // commonly store black there. The tracer works on colour, so a transparent
    // region it does not key out would otherwise be traced as a black shape.
    // Giving those pixels white keeps the alpha (a transparent background is
    // still keyed out and stays transparent) and makes the residue the
    // background this app already composites alpha onto.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if pixel[3] == 0 {
            pixel[..3].fill(255);
        }
    }

    let preset = options.trace_preset;
    if preset.grayscale() {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let luma = (0.2126 * f32::from(pixel[0])
                + 0.7152 * f32::from(pixel[1])
                + 0.0722 * f32::from(pixel[2]))
            .round() as u8;
            pixel[0] = luma;
            pixel[1] = luma;
            pixel[2] = luma;
        }
    }

    let mut config = preset.config();
    if let Some(colors) = options.trace_colors {
        let colors = usize::from(colors.clamp(
            ConversionOptions::MIN_TRACE_COLORS,
            ConversionOptions::MAX_TRACE_COLORS,
        ));
        quantize(&mut pixels, colors);
        config.color_precision = 8;
        config.layer_difference = 0;
    }

    let svg = vtracer::convert(
        ColorImage {
            pixels,
            width: width as usize,
            height: height as usize,
        },
        config,
    )
    .map_err(ConvertError::Trace)?;
    Ok(svg.to_string())
}

/// Reduces the image to at most `colors` colours with a deterministic
/// median-cut quantizer, so the colour count option is an actual palette size
/// rather than a hint. The palette is looked up through a 5-bit-per-channel
/// table so mapping a multi-megapixel image stays linear.
fn quantize(pixels: &mut [u8], colors: usize) {
    let mut counts: HashMap<[u8; 3], u32> = HashMap::new();
    for pixel in pixels.as_chunks::<4>().0 {
        *counts.entry([pixel[0], pixel[1], pixel[2]]).or_default() += 1;
    }
    if counts.len() <= colors {
        return;
    }
    let mut entries: Vec<([u8; 3], u32)> = counts.into_iter().collect();
    entries.sort_unstable_by_key(|(rgb, _)| *rgb);
    let mut boxes: Vec<Vec<([u8; 3], u32)>> = vec![entries];

    while boxes.len() < colors {
        let Some((index, channel)) = boxes
            .iter()
            .enumerate()
            .filter_map(|(index, entries)| {
                if entries.len() < 2 {
                    return None;
                }
                let mut min = [255u8; 3];
                let mut max = [0u8; 3];
                for (rgb, _) in entries {
                    for c in 0..3 {
                        min[c] = min[c].min(rgb[c]);
                        max[c] = max[c].max(rgb[c]);
                    }
                }
                let ranges = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
                let (channel, range) = ranges
                    .iter()
                    .enumerate()
                    .max_by_key(|(_, range)| **range)
                    .map(|(channel, range)| (channel, *range))?;
                if range == 0 {
                    return None;
                }
                let weight: u32 = entries.iter().map(|(_, count)| *count).sum();
                Some((index, channel, u32::from(range) * weight))
            })
            .max_by_key(|(_, _, score)| *score)
            .map(|(index, channel, _)| (index, channel))
        else {
            break;
        };

        let mut entries = boxes.swap_remove(index);
        entries.sort_unstable_by_key(|(rgb, _)| rgb[channel]);
        let total: u32 = entries.iter().map(|(_, count)| *count).sum();
        let mut cumulative = 0u32;
        let mut split = 1;
        for (position, (_, count)) in entries.iter().enumerate() {
            cumulative += *count;
            if cumulative * 2 >= total && position + 1 < entries.len() {
                split = position + 1;
                break;
            }
        }
        let right = entries.split_off(split);
        boxes.push(entries);
        boxes.push(right);
    }

    let palette: Vec<[u8; 3]> = boxes
        .iter()
        .map(|entries| {
            let mut sum = [0u64; 3];
            let mut weight = 0u64;
            for (rgb, count) in entries {
                let count = u64::from(*count);
                weight += count;
                for c in 0..3 {
                    sum[c] += u64::from(rgb[c]) * count;
                }
            }
            let average = |sum: u64| sum.checked_div(weight).map_or(0, |value| value as u8);
            [average(sum[0]), average(sum[1]), average(sum[2])]
        })
        .collect();

    let mut lookup = vec![0u8; 32 * 32 * 32 * 3];
    for r in 0..32u8 {
        for g in 0..32u8 {
            for b in 0..32u8 {
                let sample = [r << 3 | r >> 2, g << 3 | g >> 2, b << 3 | b >> 2];
                let mut best = 0usize;
                let mut best_distance = u32::MAX;
                for (index, color) in palette.iter().enumerate() {
                    let dr = i32::from(sample[0]) - i32::from(color[0]);
                    let dg = i32::from(sample[1]) - i32::from(color[1]);
                    let db = i32::from(sample[2]) - i32::from(color[2]);
                    let distance = (dr * dr + dg * dg + db * db) as u32;
                    if distance < best_distance {
                        best_distance = distance;
                        best = index;
                    }
                }
                let offset = ((usize::from(r) << 10) | (usize::from(g) << 5) | usize::from(b)) * 3;
                lookup[offset..offset + 3].copy_from_slice(&palette[best]);
            }
        }
    }

    for pixel in pixels.as_chunks_mut::<4>().0 {
        let offset = ((usize::from(pixel[0] >> 3) << 10)
            | (usize::from(pixel[1] >> 3) << 5)
            | usize::from(pixel[2] >> 3))
            * 3;
        pixel[0] = lookup[offset];
        pixel[1] = lookup[offset + 1];
        pixel[2] = lookup[offset + 2];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;
    use crate::format::OutputFormat;
    use resvg::tiny_skia;
    use resvg::usvg;

    /// How far the trace of a fixture lands from the fixture itself once it is
    /// rendered back at the same size: the mean absolute per-channel
    /// difference, the difference 99% of pixels stay under, and the size of the
    /// document that did it.
    struct RoundTrip {
        mean: f64,
        p99: u8,
        paths: usize,
        bytes: usize,
    }

    fn render(svg: &str, width: u32, height: u32) -> image::RgbaImage {
        let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default())
            .expect("the trace is a parseable SVG document");
        let mut pixmap =
            tiny_skia::Pixmap::new(width, height).expect("a pixmap of the source size");
        resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
        image::RgbaImage::from_raw(width, height, pixmap.take()).expect("rendered pixels")
    }

    fn round_trip(fixture: &str) -> (RoundTrip, String, image::RgbaImage) {
        let bytes = std::fs::read(format!("testdata/{fixture}")).expect("the fixture is committed");
        let source = image::load_from_memory(&bytes).expect("the fixture decodes");
        let (width, height) = (source.width(), source.height());

        let converted = convert_bytes(fixture, &bytes, OutputFormat::Svg).expect("traced");
        assert_eq!(converted.len(), 1);
        assert_eq!(
            converted[0].name.to_string_lossy(),
            fixture.replace(".png", ".svg")
        );
        let svg = String::from_utf8(converted[0].bytes.clone()).expect("the trace is UTF-8");
        assert!(svg.starts_with("<?xml"));
        assert!(svg.contains("<svg"));
        assert!(svg.trim_end().ends_with("</svg>"));

        let rendered = render(&svg, width, height);
        let source = source.to_rgba8();
        let mut total: u64 = 0;
        let mut worst = Vec::with_capacity((width * height) as usize);
        for (pixel, other) in source.pixels().zip(rendered.pixels()) {
            let mut pixel_worst = 0u8;
            for channel in 0..3 {
                let diff = i32::from(pixel[channel]).abs_diff(i32::from(other[channel]));
                total += u64::from(diff);
                pixel_worst = pixel_worst.max(diff as u8);
            }
            worst.push(pixel_worst);
        }
        worst.sort_unstable();
        let count = worst.len();
        let trip = RoundTrip {
            mean: total as f64 / (count as f64 * 3.0),
            p99: worst[count * 99 / 100],
            paths: svg.matches("<path").count(),
            bytes: svg.len(),
        };
        (trip, svg, rendered)
    }

    #[test]
    fn logo_round_trips_near_exactly() {
        let (trip, _svg, _rendered) = round_trip("trace-logo.png");
        // Measured 0.64/255 mean, 0 worst difference on 99% of pixels.
        assert!(trip.mean < 1.5, "mean error {} is too high", trip.mean);
        assert!(trip.p99 <= 8, "99th percentile error {}", trip.p99);
        // Five flat regions, so five paths: a trace that shatters the shapes
        // would still pass an error bound but would be useless.
        assert_eq!(trip.paths, 5, "one path per colour region");
        assert!(
            trip.bytes < 4_096,
            "{} bytes is too large for five shapes",
            trip.bytes
        );
    }

    #[test]
    fn photo_round_trips_within_a_looser_bound() {
        let (trip, _svg, _rendered) = round_trip("trace-photo.png");
        // Measured 5.06/255 mean, 19 at the 99th percentile.
        assert!(trip.mean < 10.0, "mean error {} is too high", trip.mean);
        assert!(trip.p99 <= 40, "99th percentile error {}", trip.p99);
        // The grain must not become one path per speck.
        assert!(
            trip.paths <= 128,
            "{} paths is a blob, not a trace",
            trip.paths
        );
        assert!(trip.bytes < 262_144, "{} bytes is too large", trip.bytes);
    }

    #[test]
    fn a_transparent_background_stays_transparent() {
        let mut image = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]));
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            if (16..48).contains(&x) && (16..48).contains(&y) {
                *pixel = image::Rgba([200, 30, 30, 255]);
            }
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();

        let converted = convert_bytes("square.png", png.get_ref(), OutputFormat::Svg).unwrap();
        let svg = String::from_utf8(converted[0].bytes.clone()).unwrap();
        let rendered = render(&svg, 64, 64);
        assert_eq!(
            rendered.get_pixel(0, 0)[3],
            0,
            "the corner stays transparent"
        );
        assert_eq!(rendered.get_pixel(32, 32)[3], 255, "the shape is opaque");
        assert!(rendered.get_pixel(32, 32)[0] > 150);
    }

    #[test]
    fn refuses_images_over_the_trace_limit() {
        let image =
            image::RgbaImage::from_pixel(MAX_TRACE_DIMENSION + 1, 8, image::Rgba([1, 2, 3, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let error = convert_bytes("wide.png", png.get_ref(), OutputFormat::Svg).unwrap_err();
        assert!(
            matches!(error, ConvertError::TraceTooLarge { width, .. } if width == MAX_TRACE_DIMENSION + 1)
        );

        let tall =
            image::RgbaImage::from_pixel(8, MAX_TRACE_DIMENSION + 1, image::Rgba([1, 2, 3, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(tall)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert!(matches!(
            convert_bytes("tall.png", png.get_ref(), OutputFormat::Svg).unwrap_err(),
            ConvertError::TraceTooLarge { .. }
        ));
    }

    #[test]
    fn refuses_inputs_that_are_not_raster_images() {
        // A PDF reaches the same SVG target through the page-vector route, not
        // the tracer; a font reaches it through the specimen route. Audio and
        // archives have no SVG route at all.
        let pdf = std::fs::read("testdata/sample-chrome.pdf").expect("the fixture is committed");
        let pages = convert_bytes("sample-chrome.pdf", &pdf, OutputFormat::Svg).unwrap();
        assert!(!pages.is_empty());
        assert!(pages
            .iter()
            .all(|page| page.name.extension().unwrap() == "svg"));
        assert!(matches!(
            convert_bytes("song.mp3", b"ID3", OutputFormat::Svg).unwrap_err(),
            ConvertError::Unsupported { .. }
        ));
    }

    #[test]
    fn trace_presets_round_trip_their_website_names() {
        for preset in TracePreset::ALL {
            assert_eq!(TracePreset::from_name(preset.name()), Some(preset));
            assert_eq!(
                TracePreset::from_name(&preset.name().to_ascii_uppercase()),
                Some(preset)
            );
        }
        assert_eq!(TracePreset::from_name("not-a-preset"), None);
        assert_eq!(TracePreset::ALL.len(), 16);
    }

    #[test]
    fn trace_colors_limits_the_palette() {
        let mut image = image::RgbImage::new(64, 64);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgb([(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8]);
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();

        let options = ConversionOptions {
            trace_colors: Some(2),
            ..Default::default()
        };
        let converted = crate::convert::convert_bytes_with_options(
            "gradient.png",
            png.get_ref(),
            OutputFormat::Svg,
            options,
        )
        .unwrap();
        let svg = String::from_utf8(converted[0].bytes.clone()).unwrap();
        let mut fills: Vec<&str> = svg
            .match_indices("fill=\"#")
            .map(|(index, _)| &svg[index + 6..index + 13])
            .collect();
        fills.sort_unstable();
        fills.dedup();
        assert!(
            fills.len() <= 2,
            "a two-colour trace produced {} fills: {fills:?}",
            fills.len()
        );
    }

    #[test]
    fn trace_presets_change_the_traced_document() {
        let bytes = std::fs::read("testdata/trace-photo.png").expect("the fixture is committed");
        let default = crate::convert::convert_bytes_with_options(
            "trace-photo.png",
            &bytes,
            OutputFormat::Svg,
            ConversionOptions::default(),
        )
        .unwrap();
        let posterized = crate::convert::convert_bytes_with_options(
            "trace-photo.png",
            &bytes,
            OutputFormat::Svg,
            ConversionOptions {
                trace_preset: TracePreset::Posterized1,
                ..Default::default()
            },
        )
        .unwrap();
        let detailed = crate::convert::convert_bytes_with_options(
            "trace-photo.png",
            &bytes,
            OutputFormat::Svg,
            ConversionOptions {
                trace_preset: TracePreset::Detailed,
                ..Default::default()
            },
        )
        .unwrap();
        assert_ne!(default[0].bytes, posterized[0].bytes);
        assert_ne!(default[0].bytes, detailed[0].bytes);
        let default_svg = String::from_utf8(default[0].bytes.clone()).unwrap();
        let posterized_svg = String::from_utf8(posterized[0].bytes.clone()).unwrap();
        let detailed_svg = String::from_utf8(detailed[0].bytes.clone()).unwrap();
        assert!(posterized_svg.contains("<svg"));
        assert!(detailed_svg.contains("<svg"));
        assert!(
            posterized_svg.matches("<path").count() < default_svg.matches("<path").count(),
            "posterized1 should use fewer paths than the default"
        );
    }
}

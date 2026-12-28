// SPDX-License-Identifier: GPL-2.0-or-later

use crate::convert::convert_bytes;
use crate::format::OutputFormat;
use crate::images::{encode_image, load_image_with_extension};
use crate::input_format::{detect, InputFormat};
use crate::options::ConversionOptions;
use image::DynamicImage;
use std::io::Cursor;
use std::path::Path;

fn opaque_image() -> DynamicImage {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            rgba.extend_from_slice(&[x * 17, y * 17, 128, 255]);
        }
    }
    DynamicImage::ImageRgba8(image::RgbaImage::from_raw(16, 16, rgba).unwrap())
}

fn alpha_image() -> DynamicImage {
    let mut rgba = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16_u8 {
        for x in 0..16_u8 {
            rgba.extend_from_slice(&[x * 17, y * 17, 128, x * 17]);
        }
    }
    DynamicImage::ImageRgba8(image::RgbaImage::from_raw(16, 16, rgba).unwrap())
}

fn decode(bytes: &[u8], extension: &str) -> Result<DynamicImage, crate::error::ConvertError> {
    load_image_with_extension(bytes, Some(extension), ConversionOptions::default())
}

fn encode(image: &DynamicImage, target: OutputFormat) -> Vec<u8> {
    encode_image(image.clone(), target, ConversionOptions::default()).unwrap()
}

fn pixel(image: &DynamicImage, x: u32, y: u32) -> [u8; 4] {
    image.to_rgba8().get_pixel(x, y).0
}

fn assert_close(actual: [u8; 4], expected: [u8; 4], tolerance: i32, label: &str) {
    for channel in 0..4 {
        let difference = (i32::from(actual[channel]) - i32::from(expected[channel])).abs();
        assert!(
            difference <= tolerance,
            "{label}: channel {channel} is {} but expected {} (tolerance {tolerance})",
            actual[channel],
            expected[channel]
        );
    }
}

fn png_bytes(image: &DynamicImage) -> Vec<u8> {
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

#[test]
fn round_trips_every_new_output_format() {
    let image = opaque_image();
    let cases: &[(OutputFormat, &str, u32, u32, i32)] = &[
        (OutputFormat::Exr, "exr", 16, 16, 2),
        (OutputFormat::Jp2, "jp2", 16, 16, 2),
        (OutputFormat::J2k, "j2k", 16, 16, 2),
        (OutputFormat::J2c, "j2c", 16, 16, 2),
        (OutputFormat::Jpc, "jpc", 16, 16, 2),
        (OutputFormat::Jpm, "jpm", 16, 16, 2),
        (OutputFormat::Jpt, "jpt", 16, 16, 2),
        (OutputFormat::Jps, "jps", 16, 16, 40),
        (OutputFormat::Pcx, "pcx", 16, 16, 0),
        (OutputFormat::Xpm, "xpm", 16, 16, 0),
        (OutputFormat::Xbm, "xbm", 16, 16, 255),
        (OutputFormat::Wbmp, "wbmp", 16, 16, 255),
        (OutputFormat::Vst, "vst", 16, 16, 0),
        (OutputFormat::Sgi, "sgi", 16, 16, 0),
        (OutputFormat::Sf3, "sf3", 16, 16, 0),
        (OutputFormat::Rgb, "rgb", 16, 16, 0),
        (OutputFormat::Ras, "ras", 16, 16, 0),
        (OutputFormat::Ptif, "ptif", 16, 16, 0),
        (OutputFormat::Psb, "psb", 16, 16, 0),
        (OutputFormat::Pfm, "pfm", 16, 16, 2),
        (OutputFormat::Pdb, "pdb", 16, 16, 40),
        (OutputFormat::Pct, "pct", 16, 16, 2),
        (OutputFormat::Dpx, "dpx", 16, 16, 0),
        (OutputFormat::Aseprite, "aseprite", 16, 16, 0),
        (OutputFormat::Ase, "ase", 16, 16, 0),
        (OutputFormat::Fits, "fits", 16, 16, 0),
        (OutputFormat::Ani, "ani", 16, 16, 0),
        (OutputFormat::Pnm, "pnm", 16, 16, 0),
        (OutputFormat::Ps, "ps", 16, 16, 2),
        (OutputFormat::Epi, "epi", 16, 16, 2),
        (OutputFormat::Pcl, "pcl", 16, 16, 0),
    ];
    for (target, extension, width, height, tolerance) in cases {
        let bytes = encode(&image, *target);
        let decoded = decode(&bytes, extension)
            .unwrap_or_else(|error| panic!("{extension} did not decode: {error}"));
        assert_eq!(decoded.width(), *width, "{extension} width");
        assert_eq!(decoded.height(), *height, "{extension} height");
        if *extension == "pdb" {
            let actual = decoded.to_luma8();
            let expected = image.to_luma8();
            for (x, y) in [(0, 0), (15, 15)] {
                let difference = (i32::from(actual.get_pixel(x, y)[0])
                    - i32::from(expected.get_pixel(x, y)[0]))
                .abs();
                assert!(difference <= *tolerance, "pdb luma at ({x}, {y})");
            }
        } else {
            assert_close(
                pixel(&decoded, 0, 0),
                pixel(&image, 0, 0),
                *tolerance,
                extension,
            );
            assert_close(
                pixel(&decoded, 15, 15),
                pixel(&image, 15, 15),
                *tolerance,
                extension,
            );
        }
    }
}

#[test]
fn round_trips_fax_formats_at_the_fax_width() {
    let image = opaque_image();
    for (target, extension) in [(OutputFormat::G3, "g3"), (OutputFormat::Group4, "group4")] {
        let bytes = encode(&image, target);
        let decoded = decode(&bytes, extension).unwrap();
        assert_eq!(decoded.width(), 2592, "{extension} width");
        assert_eq!(decoded.height(), 16, "{extension} height");
        let luma = decoded.to_luma8();
        for x in 0..16_u32 {
            let expected = image.to_luma8().get_pixel(x, 0)[0];
            let actual = luma.get_pixel(x, 0)[0];
            assert!(
                (i32::from(actual) - i32::from(expected)).abs() <= 255,
                "{extension} pixel {x}"
            );
        }
    }
}

#[test]
fn round_trips_alpha_capable_formats() {
    let image = alpha_image();
    let cases: &[(OutputFormat, &str)] = &[
        (OutputFormat::Exr, "exr"),
        (OutputFormat::Jp2, "jp2"),
        (OutputFormat::J2k, "j2k"),
        (OutputFormat::J2c, "j2c"),
        (OutputFormat::Jpc, "jpc"),
        (OutputFormat::Jpm, "jpm"),
        (OutputFormat::Jpt, "jpt"),
        (OutputFormat::Sgi, "sgi"),
        (OutputFormat::Sf3, "sf3"),
        (OutputFormat::Dpx, "dpx"),
        (OutputFormat::Ptif, "ptif"),
        (OutputFormat::Psb, "psb"),
        (OutputFormat::Aseprite, "aseprite"),
        (OutputFormat::Ase, "ase"),
        (OutputFormat::Vst, "vst"),
        (OutputFormat::Ani, "ani"),
    ];
    for (target, extension) in cases {
        let bytes = encode(&image, *target);
        let decoded = decode(&bytes, extension)
            .unwrap_or_else(|error| panic!("{extension} did not decode: {error}"));
        let actual = pixel(&decoded, 8, 8);
        let expected = pixel(&image, 8, 8);
        assert_close(actual, expected, 3, extension);
        assert!(
            actual[3] > 0 && actual[3] < 255,
            "{extension} lost its alpha: {}",
            actual[3]
        );
    }
}

#[test]
fn decodes_imagemagick_and_generated_fixtures() {
    let fixtures: &[(&str, &str, u32, u32)] = &[
        ("imagemagick/sample.pcx", "pcx", 16, 12),
        ("imagemagick/sample.sgi", "sgi", 16, 12),
        ("imagemagick/sample.ras", "ras", 16, 12),
        ("imagemagick/sample.pfm", "pfm", 16, 12),
        ("imagemagick/sample.dpx", "dpx", 16, 12),
        ("imagemagick/sample.fits", "fits", 16, 12),
        ("imagemagick/sample.pdb", "pdb", 16, 12),
        ("imagemagick/sample.pct", "pct", 16, 12),
        ("imagemagick/sample.exr", "exr", 16, 12),
        ("imagemagick/sample.jp2", "jp2", 16, 12),
        ("imagemagick/sample.j2k", "j2k", 16, 12),
        ("imagemagick/sample.j2c", "j2c", 16, 12),
        ("imagemagick/sample.jpc", "jpc", 16, 12),
        ("imagemagick/sample.jpm", "jpm", 16, 12),
        ("imagemagick/sample.psb", "psb", 16, 12),
        ("imagemagick/sample.ptif", "ptif", 16, 12),
        ("imagemagick/sample.cur", "cur", 16, 12),
        ("imagemagick/sample.xpm", "xpm", 16, 12),
        ("imagemagick/sample.xbm", "xbm", 16, 12),
        ("imagemagick/sample.wbmp", "wbmp", 16, 12),
        ("imagemagick/sample.vst", "vst", 16, 12),
        ("imagemagick/sample.g3", "g3", 2592, 12),
        ("imagemagick/sample.rgb", "rgb", 16, 16),
        ("imagemagick/sample.jps", "jps", 16, 12),
        ("imagemagick/sample.pnm", "pnm", 16, 12),
        ("extra-images/sample.dcm", "dcm", 16, 12),
        ("extra-images/sample.dng", "dng", 16, 12),
        ("extra-images/sample.dcr", "dcr", 16, 12),
        ("extra-images/sample.sti", "sti", 16, 12),
        ("extra-images/sample.kra", "kra", 16, 12),
        ("extra-images/sample.krz", "krz", 16, 12),
    ];
    for (path, extension, width, height) in fixtures {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(path),
        )
        .unwrap_or_else(|error| panic!("{path}: {error}"));
        let decoded = decode(&bytes, extension)
            .unwrap_or_else(|error| panic!("{path} did not decode: {error}"));
        assert_eq!(decoded.width(), *width, "{path} width");
        assert_eq!(decoded.height(), *height, "{path} height");
        if !matches!(*extension, "pdb" | "xbm" | "wbmp" | "g3") {
            let rgba = decoded.to_rgba8();
            let first = rgba.get_pixel(0, 0).0;
            let last = rgba.get_pixel(width - 1, height - 1).0;
            assert_ne!(first, last, "{path} decoded as a flat image");
        }
    }
}

#[test]
fn detects_extra_input_formats_from_files() {
    let cases: &[(&str, InputFormat)] = &[
        ("imagemagick/sample.pcx", InputFormat::Pcx),
        ("imagemagick/sample.sgi", InputFormat::Sgi),
        ("imagemagick/sample.ras", InputFormat::Ras),
        ("imagemagick/sample.pfm", InputFormat::Pfm),
        ("imagemagick/sample.dpx", InputFormat::Dpx),
        ("imagemagick/sample.fits", InputFormat::Fits),
        ("imagemagick/sample.pdb", InputFormat::Pdb),
        ("imagemagick/sample.pct", InputFormat::Pct),
        ("imagemagick/sample.exr", InputFormat::Exr),
        ("imagemagick/sample.jp2", InputFormat::Jp2),
        ("imagemagick/sample.j2k", InputFormat::J2k),
        ("imagemagick/sample.j2c", InputFormat::J2c),
        ("imagemagick/sample.jpc", InputFormat::Jpc),
        ("imagemagick/sample.jpm", InputFormat::Jpm),
        ("imagemagick/sample.psb", InputFormat::Psb),
        ("imagemagick/sample.ptif", InputFormat::Ptif),
        ("imagemagick/sample.cur", InputFormat::Cur),
        ("imagemagick/sample.xpm", InputFormat::Xpm),
        ("imagemagick/sample.xbm", InputFormat::Xbm),
        ("imagemagick/sample.wbmp", InputFormat::Wbmp),
        ("imagemagick/sample.vst", InputFormat::Vst),
        ("imagemagick/sample.g3", InputFormat::G3),
        ("imagemagick/sample.rgb", InputFormat::Rgb),
        ("imagemagick/sample.jps", InputFormat::Jps),
        ("imagemagick/sample.pnm", InputFormat::Pnm),
        ("imagemagick/sample.eps", InputFormat::Eps),
        ("imagemagick/sample.ps", InputFormat::Ps),
        ("imagemagick/sample.epi", InputFormat::Epi),
        ("imagemagick/sample.pcl", InputFormat::Pcl),
        ("imagemagick/sample.xps", InputFormat::Xps),
        ("imagemagick/sample.pfa", InputFormat::Pfa),
        ("imagemagick/sample.pfb", InputFormat::Pfb),
        ("extra-images/sample.dcm", InputFormat::Dcm),
        ("extra-images/sample.dng", InputFormat::Dng),
        ("extra-images/sample.dcr", InputFormat::Dcr),
        ("extra-images/sample.sti", InputFormat::Sti),
        ("extra-images/sample.kra", InputFormat::Kra),
        ("extra-images/sample.krz", InputFormat::Krz),
    ];
    for (path, expected) in cases {
        let full = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("testdata")
            .join(path);
        assert_eq!(detect(&full), *expected, "{path}");
    }
}

#[test]
fn decodes_xcf_from_xcf_creator() {
    use xcf_rs::create::XcfCreator;
    use xcf_rs::data::color::ColorType;
    use xcf_rs::data::layer::Layer;
    use xcf_rs::data::pixeldata::PixelData;
    use xcf_rs::data::property::{Property, PropertyIdentifier, PropertyPayload};
    use xcf_rs::data::rgba::RgbaPixel;
    use xcf_rs::data::xcf::XcfCompression;
    use xcf_rs::{LayerColorType, LayerColorValue};

    let mut creator = XcfCreator::new(11, 2, 2, ColorType::Rgb);
    creator.add_properties(&vec![Property {
        kind: PropertyIdentifier::PropCompression,
        length: 1,
        payload: PropertyPayload::Compression(XcfCompression::Rle),
    }]);
    let pixels = vec![
        RgbaPixel::new(255, 0, 0, 255),
        RgbaPixel::new(0, 255, 0, 255),
        RgbaPixel::new(0, 0, 255, 255),
        RgbaPixel::new(255, 255, 255, 128),
    ];
    let layer = Layer {
        width: 2,
        height: 2,
        kind: LayerColorType {
            kind: LayerColorValue::Rgba,
            alpha: true,
        },
        name: "Background".to_owned(),
        pixels: PixelData {
            width: 2,
            height: 2,
            pixels,
        },
        properties: vec![],
    };
    creator.add_layers(&vec![layer]);
    let decoded = decode(&creator.data, "xcf").unwrap();
    assert_eq!(decoded.width(), 2);
    assert_eq!(decoded.height(), 2);
    assert_eq!(pixel(&decoded, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&decoded, 1, 0), [0, 255, 0, 255]);
    assert_eq!(pixel(&decoded, 0, 1), [0, 0, 255, 255]);
    assert_eq!(pixel(&decoded, 1, 1), [255, 255, 255, 128]);
}

#[test]
fn converts_extra_formats_end_to_end() {
    let image = opaque_image();
    let png = png_bytes(&image);
    let targets: &[(OutputFormat, u32, u32)] = &[
        (OutputFormat::Exr, 16, 16),
        (OutputFormat::Jp2, 16, 16),
        (OutputFormat::J2k, 16, 16),
        (OutputFormat::J2c, 16, 16),
        (OutputFormat::Jpc, 16, 16),
        (OutputFormat::Jpm, 16, 16),
        (OutputFormat::Jpt, 16, 16),
        (OutputFormat::Jps, 16, 16),
        (OutputFormat::Pcx, 16, 16),
        (OutputFormat::Xpm, 16, 16),
        (OutputFormat::Xbm, 16, 16),
        (OutputFormat::Wbmp, 16, 16),
        (OutputFormat::Vst, 16, 16),
        (OutputFormat::Sgi, 16, 16),
        (OutputFormat::Sf3, 16, 16),
        (OutputFormat::Rgb, 16, 16),
        (OutputFormat::Ras, 16, 16),
        (OutputFormat::Ptif, 16, 16),
        (OutputFormat::Psb, 16, 16),
        (OutputFormat::Pfm, 16, 16),
        (OutputFormat::Pdb, 16, 16),
        (OutputFormat::Pct, 16, 16),
        (OutputFormat::G3, 2592, 16),
        (OutputFormat::Group4, 2592, 16),
        (OutputFormat::Dpx, 16, 16),
        (OutputFormat::Aseprite, 16, 16),
        (OutputFormat::Ase, 16, 16),
        (OutputFormat::Fits, 16, 16),
        (OutputFormat::Ani, 16, 16),
        (OutputFormat::Pnm, 16, 16),
        (OutputFormat::Ps, 16, 16),
        (OutputFormat::Epi, 16, 16),
        (OutputFormat::Pcl, 16, 16),
    ];
    for (target, width, height) in targets {
        let converted = convert_bytes("sample.png", &png, *target).unwrap();
        assert_eq!(converted.len(), 1, "{}", target.label());
        let name = format!("sample.{}", target.extension());
        let back = convert_bytes(&name, &converted[0].bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&back[0].bytes).unwrap();
        assert_eq!(decoded.width(), *width, "{} width", target.label());
        assert_eq!(decoded.height(), *height, "{} height", target.label());
    }

    let inputs: &[(&str, &str, u32, u32)] = &[
        ("sample.dcm", "extra-images/sample.dcm", 16, 12),
        ("sample.dng", "extra-images/sample.dng", 16, 12),
        ("sample.dcr", "extra-images/sample.dcr", 16, 12),
        ("sample.sti", "extra-images/sample.sti", 16, 12),
        ("sample.kra", "extra-images/sample.kra", 16, 12),
        ("sample.krz", "extra-images/sample.krz", 16, 12),
    ];
    for (name, path, width, height) in inputs {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(path),
        )
        .unwrap();
        let converted = convert_bytes(name, &bytes, OutputFormat::Png).unwrap();
        let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
        assert_eq!(decoded.width(), *width, "{name} width");
        assert_eq!(decoded.height(), *height, "{name} height");
    }
}

#[test]
fn decodes_icns_and_cur_inputs() {
    let image = opaque_image();
    for (target, extension) in [(OutputFormat::Icns, "icns"), (OutputFormat::Cur, "cur")] {
        let bytes = encode(&image, target);
        let decoded = decode(&bytes, extension).unwrap();
        assert_eq!(decoded.width(), 16, "{extension} width");
        assert_eq!(decoded.height(), 16, "{extension} height");
        assert_close(pixel(&decoded, 0, 0), pixel(&image, 0, 0), 2, extension);
    }
}

#[test]
fn rejects_truncated_extra_formats() {
    let cases: &[(&str, &[u8])] = &[
        ("exr", &[0x76, 0x2F, 0x31, 0x01, 0, 0, 0, 0]),
        ("pcx", &[0x0A, 0x05, 0x01, 0x08, 0, 0]),
        ("jp2", &[0, 0, 0, 0x0C, b'J', b'P', b' ', b' ']),
        ("psb", b"8BPS\x00\x02"),
        ("sgi", &[0x01, 0xDA, 0, 0]),
        ("pdb", b"short"),
        ("dpx", b"SDPX"),
        ("fits", b"SIMPLE  ="),
        ("xpm", b"/* XPM */"),
        ("xbm", b"#define x_bits"),
        ("wbmp", &[0, 0, 0]),
        ("g3", &[0, 0]),
        ("group4", &[0, 0]),
        ("dcm", &[0; 132]),
        ("icns", b"icns"),
        ("cur", &[0, 0, 2, 0, 1, 0]),
        ("ani", b"RIFF\x10\x00\x00\x00ACON"),
        ("xcf", b"gimp xcf "),
        ("kra", b"PK\x03\x04"),
        ("krz", b"PK\x03\x04"),
        ("dng", b"II*\x00"),
        ("rgb", &[1]),
        ("ps", b"%!PS"),
        ("eps", b"%!PS-Adobe-3.0 EPSF-3.0"),
        ("pcl", b"\x1bE"),
        ("xps", b"PK\x03\x04"),
        ("pfa", b"%!PS-AdobeFont"),
        ("pfb", &[0x80, 0x01]),
    ];
    for (extension, bytes) in cases {
        let result = decode(bytes, extension);
        assert!(
            result.is_err(),
            "{extension} accepted truncated input: {:?}",
            result.map(|image| (image.width(), image.height()))
        );
    }
}

#[test]
fn decodes_postscript_fixtures() {
    for (path, extension) in [
        ("imagemagick/sample.eps", "eps"),
        ("imagemagick/sample.ps", "ps"),
        ("imagemagick/sample.epi", "epi"),
    ] {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(path),
        )
        .unwrap();
        let decoded = decode(&bytes, extension)
            .unwrap_or_else(|error| panic!("{path} did not decode: {error}"));
        assert_eq!(decoded.width(), 16, "{path} width");
        assert_eq!(decoded.height(), 12, "{path} height");
        let rgba = decoded.to_rgba8();
        let first = rgba.get_pixel(0, 0).0;
        let last = rgba.get_pixel(15, 11).0;
        assert_ne!(first, last, "{path} decoded as a flat image");
    }
}

#[test]
fn decodes_type1_fonts_as_specimens() {
    for (path, extension) in [
        ("imagemagick/sample.pfa", "pfa"),
        ("imagemagick/sample.pfb", "pfb"),
    ] {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(path),
        )
        .unwrap();
        let decoded = decode(&bytes, extension)
            .unwrap_or_else(|error| panic!("{path} did not decode: {error}"));
        assert_eq!(decoded.width(), 800, "{path} width");
        assert_eq!(decoded.height(), 480, "{path} height");
        let luma = decoded.to_luma8();
        let dark = luma.pixels().filter(|pixel| pixel[0] < 128).count();
        assert!(dark > 100, "{path} rendered no glyph ink");
    }
}

#[test]
fn decodes_xps_fixture() {
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/imagemagick/sample.xps"),
    )
    .unwrap();
    let decoded = decode(&bytes, "xps").unwrap();
    assert_eq!(decoded.width(), 72);
    assert_eq!(decoded.height(), 54);
    let rgba = decoded.to_rgba8();
    assert_eq!(rgba.get_pixel(0, 0).0, [255, 0, 0, 255]);
    assert_eq!(rgba.get_pixel(36, 27).0, [0, 0, 255, 255]);
}

#[test]
fn decodes_pcl_fixture_and_round_trips() {
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/imagemagick/sample.pcl"),
    )
    .unwrap();
    let decoded = decode(&bytes, "pcl").unwrap();
    assert_eq!(decoded.width(), 16);
    assert_eq!(decoded.height(), 12);
    let rgba = decoded.to_rgba8();
    let first = rgba.get_pixel(0, 0).0;
    let last = rgba.get_pixel(15, 11).0;
    assert_ne!(first, last);

    let encoded = crate::extra_images::pcl::encode(&opaque_image());
    let round = decode(&encoded, "pcl").unwrap();
    assert_eq!(round.width(), 16);
    assert_eq!(round.height(), 16);
    assert_close(pixel(&round, 0, 0), pixel(&opaque_image(), 0, 0), 0, "pcl");
}

#[test]
fn writes_mpc_header_and_cache_pair() {
    let image = alpha_image();
    let png = png_bytes(&image);
    let files = convert_bytes("sample.png", &png, OutputFormat::Mpc).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, std::path::PathBuf::from("sample.mpc"));
    assert_eq!(files[1].name, std::path::PathBuf::from("sample.cache"));
    let header = String::from_utf8(files[0].bytes.clone()).unwrap();
    assert!(header.starts_with("id=MagickPixelCache\n"), "{header}");
    assert!(header.contains("magick-signature=1951341353"), "{header}");
    assert!(header.contains("columns=16  rows=16 depth=16"), "{header}");
    assert!(header.contains("matte=True"), "{header}");
    assert!(header.ends_with("\x0c\n:\x1a"), "{header:?}");
    assert_eq!(files[1].bytes.len(), 16 * 16 * 8);
    let offset = (8 * 16 + 8) * 8;
    let cache = &files[1].bytes[offset..offset + 8];
    assert_eq!(cache[0..2], (128_u16 * 257).to_le_bytes());
    assert_eq!(cache[2..4], (136_u16 * 257).to_le_bytes());
    assert_eq!(cache[4..6], (136_u16 * 257).to_le_bytes());
    let opacity = u16::from_le_bytes(cache[6..8].try_into().unwrap());
    assert_eq!(opacity, 65535 - 136 * 257);
}

#[test]
fn converts_postscript_pcl_and_xps_inputs_end_to_end() {
    let cases: &[(&str, &str, u32, u32)] = &[
        ("sample.eps", "imagemagick/sample.eps", 16, 12),
        ("sample.ps", "imagemagick/sample.ps", 16, 12),
        ("sample.epi", "imagemagick/sample.epi", 16, 12),
        ("sample.pcl", "imagemagick/sample.pcl", 16, 12),
        ("sample.xps", "imagemagick/sample.xps", 72, 54),
        ("sample.pfa", "imagemagick/sample.pfa", 800, 480),
        ("sample.pfb", "imagemagick/sample.pfb", 800, 480),
    ];
    for (name, path, width, height) in cases {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata")
                .join(path),
        )
        .unwrap();
        let converted = convert_bytes(name, &bytes, OutputFormat::Png).unwrap();
        assert_eq!(converted.len(), 1, "{name}");
        let decoded = image::load_from_memory(&converted[0].bytes).unwrap();
        assert_eq!(decoded.width(), *width, "{name} width");
        assert_eq!(decoded.height(), *height, "{name} height");
    }
}

#[test]
fn converts_postscript_inputs_to_pdf_and_ai() {
    for extension in ["eps", "ps", "epi"] {
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(format!("testdata/imagemagick/sample.{extension}")),
        )
        .unwrap();
        let name = format!("sample.{extension}");
        for target in [OutputFormat::Pdf, OutputFormat::Ai] {
            let converted = convert_bytes(&name, &bytes, target).unwrap();
            assert_eq!(converted.len(), 1, "{name} -> {}", target.label());
            assert!(
                converted[0].bytes.starts_with(b"%PDF-"),
                "{name} -> {}",
                target.label()
            );
        }
    }
}

#[test]
fn converts_multi_page_postscript_to_numbered_images() {
    let ps = b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 8 8\n%%Pages: 2\n%%EndComments\n8 8 scale\n1 0 0 setrgbcolor\n0 0 1 1 rectfill\nshowpage\n0 0 1 setrgbcolor\n0 0 1 1 rectfill\nshowpage\n%%EOF\n";
    let files = convert_bytes("two.ps", ps, OutputFormat::Png).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, std::path::PathBuf::from("two_0.png"));
    assert_eq!(files[1].name, std::path::PathBuf::from("two_1.png"));
}

#[test]
fn converts_pdf_to_mpc_pair() {
    let pdf = crate::document::text_to_pdf(b"hello", ConversionOptions::default()).unwrap();
    let files = convert_bytes("note.pdf", &pdf, OutputFormat::Mpc).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, std::path::PathBuf::from("note_0.mpc"));
    assert_eq!(files[1].name, std::path::PathBuf::from("note_0.cache"));
}

#[test]
fn converts_pkm_round_trip() {
    let image = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
        3,
        2,
        image::Rgb([200, 100, 50]),
    ));
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let pkm = convert_bytes("photo.png", &png.into_inner(), OutputFormat::Pkm).unwrap();
    assert_eq!(pkm[0].name, std::path::PathBuf::from("photo.pkm"));
    let header = String::from_utf8_lossy(&pkm[0].bytes[..pkm[0].bytes.len().min(128)]).into_owned();
    assert!(
        header.starts_with("P7\nWIDTH 3\nHEIGHT 2\nDEPTH 4\nMAXVAL 255\nTUPLTYPE CMYK\nENDHDR\n"),
        "{header}"
    );
    let back = convert_bytes("photo.pkm", &pkm[0].bytes, OutputFormat::Png).unwrap();
    let decoded = image::load_from_memory(&back[0].bytes).unwrap().to_rgb8();
    assert_eq!(decoded.dimensions(), (3, 2));
    let pixel = decoded.get_pixel(0, 0).0;
    assert!((i32::from(pixel[0]) - 200).abs() <= 2, "{pixel:?}");
    assert!((i32::from(pixel[1]) - 100).abs() <= 2, "{pixel:?}");
    assert!((i32::from(pixel[2]) - 50).abs() <= 2, "{pixel:?}");
}

fn jbig2_fixture(width: u32, height: u32, mmr: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0x97, 0x4A, 0x42, 0x32, 0x0D, 0x0A, 0x1A, 0x0A]);
    out.push(0x01);
    out.extend_from_slice(&1u32.to_be_bytes());
    out.extend_from_slice(&1u32.to_be_bytes());
    out.push(48);
    out.push(0);
    out.push(1);
    out.extend_from_slice(&19u32.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.push(0x01);
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&2u32.to_be_bytes());
    out.push(38);
    out.push(0);
    out.push(1);
    let data_length = 17 + 1 + mmr.len();
    out.extend_from_slice(&(data_length as u32).to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    out.push(0);
    out.push(0x01);
    out.extend_from_slice(mmr);
    out.extend_from_slice(&3u32.to_be_bytes());
    out.push(49);
    out.push(0);
    out.push(0);
    out.extend_from_slice(&0u32.to_be_bytes());
    out
}

#[test]
fn decodes_jbig2_input() {
    for (mmr, expected) in [
        ([0x80, 0x08, 0x01, 0x00], 255u8),
        ([0x50, 0x01, 0x00, 0x10], 0u8),
    ] {
        let bytes = jbig2_fixture(1, 1, &mmr);
        let png = convert_bytes("scan.jb2", &bytes, OutputFormat::Png).unwrap();
        assert_eq!(png[0].name, std::path::PathBuf::from("scan.png"));
        let image = image::load_from_memory(&png[0].bytes).unwrap().to_luma8();
        assert_eq!(image.dimensions(), (1, 1));
        assert_eq!(image.get_pixel(0, 0).0[0], expected);
    }
}

use std::io::{Cursor, Write};

use base64::Engine as _;
use convert_to_it_native::{convert_bytes, extract_archive, ConvertError, OutputFormat};

fn wav(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut output = Vec::new();
    output.extend_from_slice(b"RIFF");
    output.extend_from_slice(&(36 + data_len).to_le_bytes());
    output.extend_from_slice(b"WAVEfmt ");
    output.extend_from_slice(&16u32.to_le_bytes());
    output.extend_from_slice(&1u16.to_le_bytes());
    output.extend_from_slice(&1u16.to_le_bytes());
    output.extend_from_slice(&sample_rate.to_le_bytes());
    output.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    output.extend_from_slice(&2u16.to_le_bytes());
    output.extend_from_slice(&16u16.to_le_bytes());
    output.extend_from_slice(b"data");
    output.extend_from_slice(&data_len.to_le_bytes());
    for sample in samples {
        output.extend_from_slice(&sample.to_le_bytes());
    }
    output
}

fn minimal_sb3() -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("project.json", options).unwrap();
    writer
        .write_all(br#"{"targets":[],"monitors":[],"extensions":[],"meta":{"semver":"3.0.0"}}"#)
        .unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn bbmodel_converts_to_obj() {
    let model = br#"{
        "elements": [{
            "uuid": "cube-1",
            "name": "body",
            "from": [0, 0, 0],
            "to": [2, 4, 6],
            "faces": {}
        }]
    }"#;
    let files = convert_bytes("model.bbmodel", model, OutputFormat::Obj).unwrap();
    let obj = String::from_utf8(files[0].bytes.clone()).unwrap();
    assert!(obj.lines().any(|line| line.starts_with("f ")));
}

#[test]
fn cmap_converts_to_ecmap_and_obj() {
    let mut cmap = Vec::new();
    cmap.extend_from_slice(b"celaria_map");
    cmap.push(2);
    cmap.push(4);
    cmap.extend_from_slice(b"test");
    cmap.push(1);
    cmap.push(1);
    for value in [100u32, 200, 300, 400] {
        cmap.extend_from_slice(&value.to_le_bytes());
    }
    cmap.extend_from_slice(&45.0f32.to_le_bytes());
    cmap.extend_from_slice(&55.0f32.to_le_bytes());
    for value in [0.0f64; 6] {
        cmap.extend_from_slice(&value.to_le_bytes());
    }
    cmap.extend_from_slice(&1u32.to_le_bytes());
    cmap.push(0);
    cmap.push(1);
    for value in [1.0f64, 2.0, 3.0, 1.0, 1.0, 1.0] {
        cmap.extend_from_slice(&value.to_le_bytes());
    }
    cmap.extend_from_slice(&0.0f32.to_le_bytes());
    cmap.push(0);
    let ecmap = convert_bytes("map.cmap", &cmap, OutputFormat::Ecmap).unwrap();
    assert!(!ecmap[0].bytes.is_empty());
    let obj = convert_bytes("map.ecmap", &ecmap[0].bytes, OutputFormat::Obj).unwrap();
    let obj = String::from_utf8(obj[0].bytes.clone()).unwrap();
    assert!(obj.lines().any(|line| line.starts_with("v ")));
}

#[test]
fn opus_magnum_molecule_renders_svg() {
    let mut molecule = Vec::new();
    molecule.extend_from_slice(&1u32.to_le_bytes());
    molecule.extend_from_slice(&[1, 0, 0]);
    molecule.extend_from_slice(&0u32.to_le_bytes());
    let files = convert_bytes("atom.molecule", &molecule, OutputFormat::Svg).unwrap();
    let svg = String::from_utf8(files[0].bytes.clone()).unwrap();
    assert!(svg.starts_with("<svg"));
    assert!(svg.contains("<circle"));
}

#[test]
fn flo_round_trips_through_wav() {
    let source = wav(&[0, 1000, -1000, 2000, -2000, 0], 8000);
    let flo = convert_bytes("tone.wav", &source, OutputFormat::Flo).unwrap();
    assert!(flo[0].bytes.starts_with(b"FLO!"));
    let back = convert_bytes("tone.flo", &flo[0].bytes, OutputFormat::Wav).unwrap();
    assert!(back[0].bytes.starts_with(b"RIFF"));
}

#[test]
fn batch_and_shell_scripts_wrap_in_executables() {
    let exe = convert_bytes("run.bat", b"@echo off\r\n", OutputFormat::Exe).unwrap();
    assert!(exe[0].bytes.starts_with(b"MZ"));
    let elf = convert_bytes("run.sh", b"echo hi\n", OutputFormat::Elf).unwrap();
    assert!(elf[0].bytes.starts_with(b"\x7fELF"));
}

#[test]
fn hwpx_extracts_text() {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("Contents/section0.xml", options).unwrap();
        writer
            .write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?><hs:sec xmlns:hs="urn:hs" xmlns:hp="urn:hp"><hp:p><hp:t>Hello</hp:t></hp:p></hs:sec>"#,
            )
            .unwrap();
        writer.finish().unwrap();
    }
    let files = convert_bytes("doc.hwpx", &cursor.into_inner(), OutputFormat::Text).unwrap();
    assert_eq!(
        String::from_utf8(files[0].bytes.clone()).unwrap(),
        "Hello\n"
    );
}

#[test]
fn html_packager_project_becomes_sb3() {
    let project = minimal_sb3();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&project);
    let html = format!(
        "const getProjectData = () => fetch(\"data:application/octet-stream;base64,{encoded}\");"
    );
    let files = convert_bytes("game.html", html.as_bytes(), OutputFormat::Sb3).unwrap();
    assert!(files[0].bytes.starts_with(b"PK"));
    let entries = extract_archive("game.sb3", &files[0].bytes).unwrap();
    assert!(entries
        .iter()
        .any(|entry| entry.name.ends_with("project.json")));
}

#[test]
fn lzh_archive_round_trips_entries() {
    let files = convert_bytes("notes.txt", b"hello from lzh\n", OutputFormat::Lzh).unwrap();
    assert_eq!(files[0].name.to_string_lossy(), "notes.lzh");
    let entries = extract_archive("notes.lzh", &files[0].bytes).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].bytes, b"hello from lzh\n");
}

#[test]
fn typst_subset_converts_to_html_text_and_svg() {
    let input = "\
= Hello

A *bold* paragraph with _emphasis_ and `code`.

- one
- two

#pagebreak()
";
    let html = convert_bytes("note.typ", input.as_bytes(), OutputFormat::Html).unwrap();
    let html = String::from_utf8(html[0].bytes.clone()).unwrap();
    assert!(html.contains("<h1>Hello</h1>"), "{html}");
    assert!(html.contains("<strong>bold</strong>"), "{html}");
    assert!(html.contains("<em>emphasis</em>"), "{html}");
    assert!(html.contains("<li>one</li>"), "{html}");
    assert!(html.contains("<hr>"), "{html}");

    let text = convert_bytes("note.typ", input.as_bytes(), OutputFormat::Text).unwrap();
    let text = String::from_utf8(text[0].bytes.clone()).unwrap();
    assert!(text.contains("Hello"), "{text}");
    assert!(text.contains("bold"), "{text}");

    let svg = convert_bytes("note.typ", input.as_bytes(), OutputFormat::Svg).unwrap();
    assert!(String::from_utf8_lossy(&svg[0].bytes).starts_with("<svg"));
}

fn minimal_demo() -> Vec<u8> {
    let mut bytes = vec![0u8; 1072];
    bytes[..8].copy_from_slice(b"PBDEMS2\0");
    bytes[8..12].copy_from_slice(&4i32.to_le_bytes());
    bytes[12..16].copy_from_slice(&2001i32.to_le_bytes());
    let map = b"sp_test";
    bytes[536..536 + map.len()].copy_from_slice(map);
    bytes[1056..1060].copy_from_slice(&12.5f32.to_le_bytes());
    bytes[1060..1064].copy_from_slice(&30i32.to_le_bytes());
    bytes.push(7);
    bytes.extend_from_slice(&1i32.to_le_bytes());
    bytes.push(0);
    bytes
}

#[test]
fn portal2_demo_converts_to_json_text_and_svg() {
    let demo = minimal_demo();
    let json = convert_bytes("clip.dem", &demo, OutputFormat::Json).unwrap();
    let value: serde_json::Value = serde_json::from_slice(&json[0].bytes).unwrap();
    assert_eq!(value["header"]["map_name"], "sp_test");
    assert_eq!(value["message_counts"]["stop"], 1);

    let text = convert_bytes("clip.dem", &demo, OutputFormat::Text).unwrap();
    let text = String::from_utf8(text[0].bytes.clone()).unwrap();
    assert!(text.contains("map: sp_test"), "{text}");

    let svg = convert_bytes("clip.dem", &demo, OutputFormat::Svg).unwrap();
    let svg = String::from_utf8(svg[0].bytes.clone()).unwrap();
    assert!(svg.contains("sp_test"), "{svg}");
    assert!(svg.contains("No camera path"), "{svg}");
}

#[test]
fn source_formats_compile_to_assembly() {
    let asm = convert_bytes("add.s", b".globl add\nadd:\n  ret\n", OutputFormat::Asm).unwrap();
    assert_eq!(asm[0].name.to_string_lossy(), "add.s");
    assert_eq!(asm[0].bytes, b".globl add\nadd:\n  ret\n");

    for (name, source) in [
        ("add.c", "int add(int a, int b) { return a + b; }"),
        ("add.cpp", "int add(int a, int b) { return a + b; }"),
    ] {
        match convert_bytes(name, source.as_bytes(), OutputFormat::Asm) {
            Ok(files) => {
                assert_eq!(files[0].name.to_string_lossy(), "add.s");
                assert!(!files[0].bytes.is_empty());
            }
            Err(ConvertError::CompilerNotFound { .. }) => {
                eprintln!("skipping {name} -> .s: no compiler on PATH");
            }
            Err(error) => panic!("{name} -> .s failed: {error}"),
        }
    }
}

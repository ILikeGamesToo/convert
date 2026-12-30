use std::process::Command;

#[test]
fn list_formats_reports_the_metadata_carried_by_each_target() {
    let output = Command::new(env!("CARGO_BIN_EXE_convert2it"))
        .arg("--list-formats")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "--list-formats failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("images keep EXIF and ICC profiles into jpg, png, webp and tiff"),
        "{stdout}"
    );
    assert!(
        stdout.contains("audio keeps title, artist, album, track"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Electronic Publication\tepub\t"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Hypertext Markup Language\thtml\t"),
        "{stdout}"
    );
    assert!(stdout.contains("Markdown Document\tmd\t"), "{stdout}");
    assert!(stdout.contains("HTTP Archive\thar\t"), "{stdout}");
    assert!(stdout.contains("SQLite3\tdb\t"), "{stdout}");
    assert!(stdout.contains("iTunes Database\titdb\t"), "{stdout}");
    for (row, targets) in [
        ("C Source File\tc\t", &["s"][..]),
        ("C++ Source File\tcpp\t", &["s"][..]),
        ("Assembly Source File\ts\t", &["s"][..]),
        ("Typst Document\ttyp\t", &["pdf", "html", "svg"][..]),
        (
            "Portal 2 Demo File\tdem\t",
            &["json", "txt", "svg", "png", "jpg"][..],
        ),
    ] {
        let line = stdout
            .lines()
            .find(|line| line.starts_with(row))
            .unwrap_or_else(|| panic!("{row} is missing from\n{stdout}"));
        let outputs: Vec<&str> = line.split('\t').nth(2).unwrap().split(',').collect();
        for target in targets {
            assert!(outputs.contains(target), "{target} missing from {line}");
        }
    }
    let text = stdout
        .lines()
        .find(|line| line.starts_with("Plain Text\ttxt\t"))
        .unwrap_or_else(|| panic!("the plain text row is missing from\n{stdout}"));
    let text_outputs: Vec<&str> = text.split('\t').nth(2).unwrap().split(',').collect();
    for target in ["py", "js", "c", "cpp", "cs", "go", "rs", "sh", "bat"] {
        assert!(text_outputs.contains(&target), "{text}");
    }
    for row in [
        "Encapsulated PostScript\teps\t",
        "PostScript\tps\t",
        "Encapsulated PostScript Interchange format\tepi\t",
        "Microsoft XML Paper Specification\txps\t",
        "Printer Control Language\tpcl\t",
        "Postscript Type 1 font (ASCII)\tpfa\t",
        "Postscript Type 1 font (binary)\tpfb\t",
    ] {
        let line = stdout
            .lines()
            .find(|line| line.starts_with(row))
            .unwrap_or_else(|| panic!("{row} is missing from\n{stdout}"));
        let outputs: Vec<&str> = line.split('\t').nth(2).unwrap().split(',').collect();
        for target in ["png", "pdf", "ps", "epi", "pcl", "mpc"] {
            assert!(outputs.contains(&target), "{line}");
        }
    }
    // Raw AV1 bitstreams are video inputs, so the Video row keeps the video
    // targets and the note names the extensions that always encode.
    let video = stdout
        .lines()
        .find(|line| line.starts_with("Video\tmp4\t"))
        .unwrap_or_else(|| panic!("Video row is missing from\n{stdout}"));
    let video_outputs: Vec<&str> = video.split('\t').nth(2).unwrap().split(',').collect();
    for target in [
        "mp4",
        "webm",
        "mov",
        "avi",
        "mkv",
        "gif",
        "png",
        "jpg",
        "webp",
        "wmv",
        "flv",
        "mpg",
        "ts",
        "ogv",
        "3gp",
        "3g2",
        "hevc",
        "h264",
        "m4v",
        "vob",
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
        "rm",
        "roq",
        "swf",
        "yuv4mpegpipe",
        "gxf",
        "mxf_d10",
        "amv",
    ] {
        assert!(video_outputs.contains(&target), "{video}");
    }
    assert!(stdout.contains("raw AV1 (av1/ivf/obu)"), "{stdout}");
    for target in [
        "a64",
        "filmstrip",
        "film_cpk",
        "fits",
        "ivf",
        "obu",
        "psp",
        "smjpeg",
        "vc1test",
        "alp",
        "daud",
        "gsm",
        "s16le",
        "spx",
        "latm",
        "lrc",
        "mcc",
        "scc",
        "rcwt",
    ] {
        assert!(
            video_outputs.contains(&target),
            "{target} missing from {video}"
        );
    }
    assert!(
        stdout.contains("The remaining FFmpeg formats the website lists are also targets"),
        "{stdout}"
    );
    // The GIF row reaches every video container; the audio rows reach MP4
    // (and MKV) but not the video-only containers.
    let gif_line = stdout
        .lines()
        .find(|line| line.starts_with("CompuServe Graphics Interchange Format (GIF)\tgif\t"))
        .unwrap_or_else(|| panic!("GIF row is missing from\n{stdout}"));
    let gif_outputs: Vec<&str> = gif_line.split('\t').nth(2).unwrap().split(',').collect();
    for target in ["mp4", "webm", "mov", "avi", "mkv"] {
        assert!(gif_outputs.contains(&target), "{gif_line}");
    }
    for row in ["MP3 Audio\tmp3\t", "MPEG-4 Audio\tm4a\t"] {
        let line = stdout
            .lines()
            .find(|line| line.starts_with(row))
            .unwrap_or_else(|| panic!("{row} is missing from\n{stdout}"));
        let outputs: Vec<&str> = line.split('\t').nth(2).unwrap().split(',').collect();
        assert!(outputs.contains(&"mp4"), "{line}");
        assert!(!outputs.contains(&"webm"), "{line}");
        assert!(!outputs.contains(&"mov"), "{line}");
        assert!(!outputs.contains(&"avi"), "{line}");
    }
    let audio = stdout
        .lines()
        .find(|line| line.starts_with("Audio file\tamr\t"))
        .unwrap_or_else(|| panic!("the audio row is missing from\n{stdout}"));
    let audio_outputs: Vec<&str> = audio.split('\t').nth(2).unwrap().split(',').collect();
    for target in [
        "alp", "daud", "gsm", "s16le", "spx", "latm", "qta", "oga", "tco", "adx", "aea", "bit",
        "caf", "w64", "sox", "ircam", "voc", "wv", "tta", "mp2", "eac3", "aptx", "sbc",
    ] {
        assert!(
            audio_outputs.contains(&target),
            "{target} missing from {audio}"
        );
    }
    let png = stdout
        .lines()
        .find(|line| line.starts_with("Portable Network Graphics\tpng\t"))
        .unwrap_or_else(|| panic!("the PNG row is missing from\n{stdout}"));
    let png_outputs: Vec<&str> = png.split('\t').nth(2).unwrap().split(',').collect();
    assert!(png_outputs.contains(&"fits"), "{png}");
    let mp3 = stdout
        .lines()
        .find(|line| line.starts_with("MP3 Audio\tmp3\t"))
        .unwrap_or_else(|| panic!("the MP3 row is missing from\n{stdout}"));
    let mp3_outputs: Vec<&str> = mp3.split('\t').nth(2).unwrap().split(',').collect();
    assert!(mp3_outputs.contains(&"ogg"), "{mp3}");
    let pdf = stdout
        .lines()
        .find(|line| line.starts_with("Portable Document Format\tpdf\t"))
        .unwrap_or_else(|| panic!("the PDF row is missing from\n{stdout}"));
    let pdf_outputs: Vec<&str> = pdf.split('\t').nth(2).unwrap().split(',').collect();
    assert!(pdf_outputs.contains(&"docx"), "{pdf}");
    assert!(pdf_outputs.contains(&"pptx"), "{pdf}");
    assert!(pdf_outputs.contains(&"epub"), "{pdf}");
    assert!(pdf_outputs.contains(&"pwg"), "{pdf}");
    let epub = stdout
        .lines()
        .find(|line| line.starts_with("Electronic Publication\tepub\t"))
        .unwrap_or_else(|| panic!("the EPUB row is missing from\n{stdout}"));
    let epub_outputs: Vec<&str> = epub.split('\t').nth(2).unwrap().split(',').collect();
    assert!(epub_outputs.contains(&"pdf"), "{epub}");
    // SVG is one real format with an SVGZ gzip variant; the invented
    // pseudo-formats are gone from the registry and the help text.
    assert!(stdout.contains("--audio-container"), "{stdout}");
    assert!(stdout.contains("--epub-toc"), "{stdout}");
    assert!(stdout.contains("--trace-preset"), "{stdout}");
    assert!(stdout.contains("svgz"), "{stdout}");
    assert!(!stdout.contains("svg-trace"), "{stdout}");
    assert!(!stdout.contains("svg-page"), "{stdout}");
    assert!(!stdout.contains("Extract archive into files"), "{stdout}");
    assert!(
        !stdout.lines().any(|line| line.starts_with("Any file\t")),
        "the internal ANY state must not be listed as an input format: {stdout}"
    );
    assert!(
        !stdout
            .lines()
            .any(|line| line.split('\t').nth(1) == Some("*")),
        "every input format row must have a real extension: {stdout}"
    );
    for line in stdout.lines() {
        if let Some(outputs) = line.split('\t').nth(2) {
            assert!(
                !outputs.split(',').any(|token| token == "files"),
                "the files pseudo-format is still in a registry row: {line}"
            );
        }
    }
    let raster = stdout
        .lines()
        .find(|line| line.starts_with("Portable Network Graphics\tpng\t"))
        .unwrap_or_else(|| panic!("the PNG row is missing from\n{stdout}"));
    let raster_outputs: Vec<&str> = raster.split('\t').nth(2).unwrap().split(',').collect();
    assert!(raster_outputs.contains(&"svg"), "{raster}");
    assert!(raster_outputs.contains(&"svgz"), "{raster}");
    assert!(raster_outputs.contains(&"pwg"), "{raster}");
    assert!(pdf_outputs.contains(&"svg"), "{pdf}");
    assert!(pdf_outputs.contains(&"svgz"), "{pdf}");
    let font = stdout
        .lines()
        .find(|line| line.starts_with("TrueType Font\tttf\t"))
        .unwrap_or_else(|| panic!("the TTF row is missing from\n{stdout}"));
    let font_outputs: Vec<&str> = font.split('\t').nth(2).unwrap().split(',').collect();
    assert!(font_outputs.contains(&"svg"), "{font}");
    assert!(font_outputs.contains(&"svgz"), "{font}");
    let archive = stdout
        .lines()
        .find(|line| line.starts_with("Archive file\tzip\t"))
        .unwrap_or_else(|| panic!("the archive row is missing from\n{stdout}"));
    let archive_outputs: Vec<&str> = archive.split('\t').nth(2).unwrap().split(',').collect();
    assert!(!archive_outputs.contains(&"files"), "{archive}");
    for target in ["7z", "bz2", "xz", "wim"] {
        assert!(archive_outputs.contains(&target), "{archive}");
    }
    for (row, targets) in [
        (
            "Valve Texture Format image	vtf	",
            &["png", "rgba", "apf", "otb"][..],
        ),
        ("Raw RGBA image	rgba	", &["png", "rgba"][..]),
        ("Aperture Picture Format image	apf	", &["png", "apf"][..]),
        ("Over The Air bitmap image	otb	", &["png", "otb"][..]),
        (
            "Minecraft NBT data	nbt	",
            &["nbt", "snbt", "json", "schematic", "schem", "litematic"][..],
        ),
        ("Minecraft SNBT data	snbt	", &["nbt", "snbt", "json"][..]),
        (
            "Minecraft schematic	schematic	",
            &["nbt", "json", "schematic", "schem", "litematic"][..],
        ),
        (
            "Sponge schematic	schem	",
            &["nbt", "json", "schematic", "schem", "litematic"][..],
        ),
        (
            "Litematica schematic	litematic	",
            &["nbt", "json", "schematic", "schem", "litematic"][..],
        ),
        ("Minecraft map file	dat	", &["dat", "png"][..]),
        ("MIDI audio	mid	", &["mid", "rtttl", "grub", "png"][..]),
        (
            "RTTTL ringtone	rtttl	",
            &["mid", "rtttl", "grub", "png"][..],
        ),
        ("GRUB init tune	grub	", &["mid", "rtttl", "grub", "png"][..]),
        ("MusicXML document	musicxml	", &["mid"][..]),
        ("Compressed MusicXML	mxl	", &["mid"][..]),
        ("Portable Game Notation	pgn	", &["pgn", "fen", "txt"][..]),
        ("Forsyth-Edwards Notation	fen	", &["pgn", "fen", "txt"][..]),
        ("WebAssembly binary	wasm	", &["wasm", "wat"][..]),
        ("WebAssembly text	wat	", &["wasm", "wat"][..]),
        ("Geometry Dash level	gmd	", &["gmd", "gmd2", "gdlvl"][..]),
        (
            "Geometry Dash level archive	gmd2	",
            &["gmd", "gmd2", "gdlvl"][..],
        ),
        (
            "Geometry Dash compressed level	gdlvl	",
            &["gmd", "gmd2", "gdlvl"][..],
        ),
        ("Doom WAD archive	wad	", &["wad"][..]),
        ("Quite OK Audio	qoa	", &["qoa", "wav"][..]),
        ("Windows executable	exe	", &["bat"][..]),
        ("Pâquerette Down the Bunburrows level	level	", &["png"][..]),
        (
            "3D Manufacturing Format	3mf	",
            &["stl", "obj", "glb", "ply"][..],
        ),
        ("Stereolithography	stl	", &["stl", "obj", "glb", "ply"][..]),
        (
            "GL Transmission Format Binary	glb	",
            &["stl", "obj", "glb", "ply"][..],
        ),
        ("Wavefront OBJ	obj	", &["stl", "obj", "glb", "ply"][..]),
        ("Autodesk FBX	fbx	", &["stl", "obj", "glb", "ply"][..]),
        (
            "GL Transmission Format	gltf	",
            &["stl", "obj", "glb", "ply"][..],
        ),
        ("COLLADA	dae	", &["stl", "obj", "glb", "ply"][..]),
        (
            "Polygon File Format	ply	",
            &["stl", "obj", "glb", "ply"][..],
        ),
        ("Master Boot Record	mbr	", &["mbr", "gpt"][..]),
        ("GUID Partition Table	gpt	", &["mbr", "gpt"][..]),
        (
            "Virtual Hard Disk	vhd	",
            &["vhd", "vhdx", "vmdk", "vdi", "qcow", "dmg"][..],
        ),
        (
            "Hyper-V Virtual Hard Disk v2	vhdx	",
            &["vhd", "vhdx", "vmdk", "vdi", "qcow", "dmg"][..],
        ),
        (
            "VMware Virtual Machine Disk	vmdk	",
            &["vhd", "vhdx", "vmdk", "vdi", "qcow", "dmg"][..],
        ),
        (
            "VirtualBox Virtual Disk Image	vdi	",
            &["vhd", "vhdx", "vmdk", "vdi", "qcow", "dmg"][..],
        ),
        (
            "QEMU QCOW2 Disk Image	qcow	",
            &["vhd", "vhdx", "vmdk", "vdi", "qcow", "dmg"][..],
        ),
        (
            "Apple Disk Image	dmg	",
            &["vhd", "vhdx", "vmdk", "vdi", "qcow", "dmg"][..],
        ),
    ] {
        let line = stdout
            .lines()
            .find(|line| line.starts_with(row))
            .unwrap_or_else(|| panic!("{row} is missing from\n{stdout}"));
        let outputs: Vec<&str> = line.split('\t').nth(2).unwrap().split(',').collect();
        for target in targets {
            assert!(outputs.contains(target), "{target} missing from {line}");
        }
    }
    // The registry rows stay three tab-separated fields, so tooling that reads
    // them keeps working; the metadata note is a separate paragraph.
    for line in stdout.lines() {
        if line.starts_with("Metadata:")
            || line.starts_with("Data:")
            || line.starts_with("Video:")
            || line.starts_with("Office:")
            || line.starts_with("Ebooks:")
            || line.starts_with("SVG:")
            || line.starts_with("Models:")
            || line.starts_with("Source and demos:")
            || line.starts_with("Disks:")
            || line.is_empty()
        {
            continue;
        }
        assert_eq!(
            line.split('\t').count(),
            3,
            "a registry row changed shape: {line}"
        );
    }
}

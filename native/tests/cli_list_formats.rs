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
    assert!(stdout.contains("EPUB ebook\tepub\t"), "{stdout}");
    assert!(stdout.contains("HTML document\thtml\t"), "{stdout}");
    assert!(stdout.contains("Markdown document\tmd\t"), "{stdout}");
    // Raw AV1 bitstreams are video inputs, so the Video row keeps the video
    // targets and the note names the extensions that always encode.
    let video = stdout
        .lines()
        .find(|line| line.starts_with("Video\tmp4\t"))
        .unwrap_or_else(|| panic!("Video row is missing from\n{stdout}"));
    let video_outputs: Vec<&str> = video.split('\t').nth(2).unwrap().split(',').collect();
    for target in ["mp4", "webm", "mov", "avi", "gif", "png", "jpg", "webp"] {
        assert!(video_outputs.contains(&target), "{video}");
    }
    assert!(stdout.contains("raw AV1 (av1/ivf/obu)"), "{stdout}");
    // The GIF and audio rows reach the MP4 container and nothing else new.
    for row in ["GIF image\tgif\t", "MP3 audio\tmp3\t", "M4A audio\tm4a\t"] {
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
    let mp3 = stdout
        .lines()
        .find(|line| line.starts_with("MP3 audio\tmp3\t"))
        .unwrap_or_else(|| panic!("the MP3 row is missing from\n{stdout}"));
    let mp3_outputs: Vec<&str> = mp3.split('\t').nth(2).unwrap().split(',').collect();
    assert!(mp3_outputs.contains(&"ogg"), "{mp3}");
    let pdf = stdout
        .lines()
        .find(|line| line.starts_with("PDF document\tpdf\t"))
        .unwrap_or_else(|| panic!("the PDF row is missing from\n{stdout}"));
    let pdf_outputs: Vec<&str> = pdf.split('\t').nth(2).unwrap().split(',').collect();
    assert!(pdf_outputs.contains(&"docx"), "{pdf}");
    assert!(pdf_outputs.contains(&"pptx"), "{pdf}");
    assert!(pdf_outputs.contains(&"epub"), "{pdf}");
    let epub = stdout
        .lines()
        .find(|line| line.starts_with("EPUB ebook\tepub\t"))
        .unwrap_or_else(|| panic!("the EPUB row is missing from\n{stdout}"));
    let epub_outputs: Vec<&str> = epub.split('\t').nth(2).unwrap().split(',').collect();
    assert!(epub_outputs.contains(&"pdf"), "{epub}");
    // All three SVG targets write `.svg`, so the registry prints the `--format`
    // spelling that selects one of them.
    assert!(stdout.contains("--audio-container"), "{stdout}");
    assert!(stdout.contains("--epub-toc"), "{stdout}");
    assert!(stdout.contains("svg-trace"), "{stdout}");
    assert!(stdout.contains("svg-page"), "{stdout}");
    // The registry rows stay three tab-separated fields, so tooling that reads
    // them keeps working; the metadata note is a separate paragraph.
    for line in stdout.lines() {
        if line.starts_with("Metadata:")
            || line.starts_with("Video:")
            || line.starts_with("Office:")
            || line.starts_with("Ebooks:")
            || line.starts_with("SVG:")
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

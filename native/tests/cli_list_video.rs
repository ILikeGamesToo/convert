use std::process::Command;

#[test]
fn list_video_reports_copy_lists_and_encode_routes() {
    let output = Command::new(env!("CARGO_BIN_EXE_convert2it"))
        .arg("--list-video")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "--list-video failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("source\ttarget\troute\tvideo\taudio\tfallback\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("mp4\twebm\tremux\tvp8,vp9,av1\topus,vorbis\ttranscode"),
        "{stdout}"
    );
    assert!(
        stdout.contains("webm\tmp4\tremux\th264,hevc,vp9,av1\taac,opus,mp3,ac3,eac3\ttranscode"),
        "{stdout}"
    );
    assert!(
        stdout.contains("mp4\tmov\tremux\th264,hevc\taac,mp3,ac3,eac3,vorbis\ttranscode"),
        "{stdout}"
    );
    assert!(
        stdout.contains("webm\tmov\tremux\th264,hevc\taac,mp3,ac3,eac3,vorbis\ttranscode"),
        "{stdout}"
    );
    // AVI is always encoded to MPEG-4 Part 2 + MP3, so it has no copy list.
    assert!(stdout.contains("mp4\tavi\ttranscode\t\t\tnone"), "{stdout}");
    assert!(stdout.contains("avi\tavi\ttranscode\t\t\tnone"), "{stdout}");
    assert!(stdout.contains("avi\tmov\ttranscode\t\t\tnone"), "{stdout}");
    // Only ffmpeg reads AVI, so there is no codec list to copy and nothing to
    // fall back from.
    assert!(stdout.contains("avi\tmp4\ttranscode\t\t\tnone"), "{stdout}");
    // Raw AV1 bitstreams are ffmpeg-only inputs and always encode.
    for source in ["av1", "ivf", "obu"] {
        assert!(
            stdout.contains(&format!("{source}\tmp4\ttranscode\t\t\tnone")),
            "{source} MP4 route is missing from\n{stdout}"
        );
        assert!(
            stdout.contains(&format!("{source}\twebm\ttranscode\t\t\tnone")),
            "{source} WebM route is missing from\n{stdout}"
        );
        assert!(
            stdout.contains(&format!("{source}\tgif\ttranscode\t\t\tnone")),
            "{source} GIF route is missing from\n{stdout}"
        );
        assert!(
            stdout.contains(&format!("{source}\tmov\ttranscode\t\t\tnone")),
            "{source} MOV route is missing from\n{stdout}"
        );
        assert!(
            stdout.contains(&format!("{source}\tavi\ttranscode\t\t\tnone")),
            "{source} AVI route is missing from\n{stdout}"
        );
    }
    assert!(stdout.contains("mp4\tgif\ttranscode\t\t\tnone"), "{stdout}");
    for target in [
        "a64",
        "filmstrip",
        "film_cpk",
        "ivf",
        "obu",
        "psp",
        "smjpeg",
        "vc1test",
        "lrc",
        "mcc",
        "scc",
        "rcwt",
    ] {
        assert!(
            stdout.contains(&format!("mp4\t{target}\ttranscode\t\t\tnone")),
            "{target} MP4 route is missing from\n{stdout}"
        );
    }
    // Non-video sources: a GIF is encoded, an audio-only stream is copied.
    assert!(stdout.contains("gif\tmp4\ttranscode\t\t\tnone"), "{stdout}");
    // The MP3 row is the default `--audio-container auto` route: the pair is
    // legal but not universal, so the default encodes instead of copying.
    assert!(stdout.contains("mp3\tmp4\ttranscode\t\t\tnone"), "{stdout}");
    assert!(
        stdout.contains("m4a\tmp4\tremux\t\taac,opus,mp3,ac3,eac3\tnone"),
        "{stdout}"
    );
    for row in stdout.lines().filter(|line| line.contains('\t')) {
        let columns: Vec<&str> = row.split('\t').collect();
        assert_eq!(columns.len(), 6, "wrong column count in {row:?}");
        if columns[2] == "transcode" {
            assert!(
                columns[3].is_empty() && columns[4].is_empty(),
                "a transcode row must not advertise a copy list: {row:?}"
            );
        }
    }
    assert!(stdout.contains("any other pair is re-encoded"), "{stdout}");
    assert!(stdout.contains("Routing is automatic"), "{stdout}");
    assert!(stdout.contains("--audio-container"), "{stdout}");
}

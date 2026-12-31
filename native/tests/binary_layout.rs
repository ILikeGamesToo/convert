use std::process::Command;

#[test]
fn help_prints_usage_to_stdout_and_exits_zero() {
    let output = Command::new(env!("CARGO_BIN_EXE_convert2it"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.starts_with("convert2it - convert files without the GUI"),
        "{stdout}"
    );
    assert!(stdout.contains("--format <FORMAT>"), "{stdout}");
    assert!(stdout.contains("--list-formats"), "{stdout}");
}

#[test]
fn file_arguments_without_a_format_exit_with_code_two() {
    let output = Command::new(env!("CARGO_BIN_EXE_convert2it"))
        .arg("file.png")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.starts_with("convert2it: --format is required"),
        "{stderr}"
    );
}

#[cfg(windows)]
#[test]
fn windows_binary_is_console_subsystem_with_detached_console_policy() {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_convert2it")).unwrap();
    let pe_offset = u32::from_le_bytes(exe[0x3c..0x40].try_into().unwrap()) as usize;
    assert_eq!(&exe[pe_offset..pe_offset + 4], b"PE\0\0");
    let optional_header = pe_offset + 24;
    let subsystem = u16::from_le_bytes(
        exe[optional_header + 68..optional_header + 70]
            .try_into()
            .unwrap(),
    );
    assert_eq!(
        subsystem, 3,
        "the binary must be a console-subsystem image so shells wait for it"
    );
    let manifest = b"<consoleAllocationPolicy xmlns=\"http://schemas.microsoft.com/SMI/2024/WindowsSettings\">detached</consoleAllocationPolicy>";
    assert!(
        exe.windows(manifest.len()).any(|window| window == manifest),
        "the detached console allocation policy manifest is missing"
    );
}

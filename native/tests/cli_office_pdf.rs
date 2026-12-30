use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("convert2it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn cli_renders_docx_pptx_and_xlsx_to_pdf() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
    for input in [
        "sample-office.docx",
        "sample-office.pptx",
        "sample-office.xlsx",
        "sample-office.odt",
    ] {
        let out = temp_dir(input);
        let output = Command::new(env!("CARGO_BIN_EXE_convert2it"))
            .args(["-f", "pdf", "-o"])
            .arg(&out)
            .arg("--overwrite")
            .arg(fixtures.join(input))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{input} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let pdf = out.join("sample-office.pdf");
        let bytes = std::fs::read(&pdf).unwrap_or_else(|error| panic!("{input}: {error}"));
        assert!(bytes.starts_with(b"%PDF-"), "{input} did not write a PDF");
        let _ = std::fs::remove_dir_all(&out);
    }
}

#[test]
fn list_formats_offers_pdf_for_rendered_office_formats() {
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
    for (label, extension) in [
        ("WordprocessingML Document", "docx"),
        ("SpreadsheetML Workbook", "xlsx"),
        ("PresentationML Presentation", "pptx"),
        ("OpenDocument Text", "odt"),
        ("OpenDocument Presentation", "odp"),
    ] {
        let row = format!("{label}\t{extension}\t");
        let line = stdout
            .lines()
            .find(|line| line.starts_with(&row))
            .unwrap_or_else(|| panic!("{row} is missing from\n{stdout}"));
        let outputs: Vec<&str> = line.split('\t').nth(2).unwrap().split(',').collect();
        assert!(outputs.contains(&"pdf"), "{line}");
    }
    for (label, extension) in [
        ("Excel 97 workbook", "xls"),
        ("OpenDocument Spreadsheet", "ods"),
    ] {
        let row = format!("{label}\t{extension}\t");
        let line = stdout
            .lines()
            .find(|line| line.starts_with(&row))
            .unwrap_or_else(|| panic!("{row} is missing from\n{stdout}"));
        let outputs: Vec<&str> = line.split('\t').nth(2).unwrap().split(',').collect();
        assert!(!outputs.contains(&"pdf"), "{line}");
    }
}

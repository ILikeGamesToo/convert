use convert_to_it_native::{
    convert_bytes, input_format::InputFormat, native_format_registry, OutputFormat,
};

fn fixed_vhd(disk: &[u8]) -> Vec<u8> {
    let mut output = disk.to_vec();
    let mut footer = vec![0u8; 512];
    footer[..8].copy_from_slice(b"conectix");
    footer[16..24].copy_from_slice(&u64::MAX.to_be_bytes());
    footer[40..48].copy_from_slice(&(disk.len() as u64).to_be_bytes());
    footer[48..56].copy_from_slice(&(disk.len() as u64).to_be_bytes());
    footer[60..64].copy_from_slice(&2u32.to_be_bytes());
    output.extend_from_slice(&footer);
    output
}

fn sample_disk() -> Vec<u8> {
    let mut disk = vec![0u8; 2 * 1024 * 1024];
    disk[..16].copy_from_slice(b"DISK-SAMPLE-DATA");
    disk[1024 * 1024..1024 * 1024 + 12].copy_from_slice(b"second-half!");
    disk
}

fn has_magic(target: OutputFormat, bytes: &[u8]) -> bool {
    match target {
        OutputFormat::Vhd => {
            bytes.len() >= 512 && &bytes[bytes.len() - 512..bytes.len() - 504] == b"conectix"
        }
        OutputFormat::Vhdx => bytes.starts_with(b"vhdxfile"),
        OutputFormat::Vmdk => bytes.starts_with(b"KDMV"),
        OutputFormat::Vdi => {
            bytes.len() >= 512
                && u32::from_le_bytes(bytes[64..68].try_into().unwrap()) == 0xBEDA_107F
        }
        OutputFormat::Qcow => bytes.starts_with(b"QFI\xfb"),
        OutputFormat::Dmg => {
            bytes.len() >= 512 && &bytes[bytes.len() - 512..bytes.len() - 508] == b"koly"
        }
        _ => true,
    }
}

fn disk_targets() -> [OutputFormat; 6] {
    [
        OutputFormat::Vhd,
        OutputFormat::Vhdx,
        OutputFormat::Vmdk,
        OutputFormat::Vdi,
        OutputFormat::Qcow,
        OutputFormat::Dmg,
    ]
}

fn extension(target: OutputFormat) -> &'static str {
    target.extension()
}

#[test]
fn partition_tables_convert_between_mbr_and_gpt() {
    let mut mbr = vec![0u8; 512];
    mbr[..4].copy_from_slice(b"BOOT");
    mbr[446] = 0x80;
    mbr[450] = 0x0C;
    mbr[454..458].copy_from_slice(&2048u32.to_le_bytes());
    mbr[458..462].copy_from_slice(&8192u32.to_le_bytes());
    mbr[462 + 4] = 0x83;
    mbr[462 + 8..462 + 12].copy_from_slice(&10240u32.to_le_bytes());
    mbr[462 + 12..462 + 16].copy_from_slice(&4096u32.to_le_bytes());
    mbr[510..512].copy_from_slice(&[0x55, 0xAA]);

    let gpt = convert_bytes("disk.mbr", &mbr, OutputFormat::Gpt).unwrap();
    assert_eq!(gpt.len(), 1);
    assert_eq!(&gpt[0].bytes[512..520], b"EFI PART");
    assert_eq!(&gpt[0].bytes[0..4], b"BOOT");
    assert_eq!(gpt[0].bytes[446 + 4], 0xEE);

    let back = convert_bytes("disk.gpt", &gpt[0].bytes, OutputFormat::Mbr).unwrap();
    assert_eq!(back.len(), 1);
    let out = &back[0].bytes;
    assert_eq!(&out[..4], b"BOOT");
    assert_eq!(out[446], 0x80);
    assert_eq!(out[450], 0x07);
    assert_eq!(u32::from_le_bytes(out[454..458].try_into().unwrap()), 2048);
    assert_eq!(u32::from_le_bytes(out[458..462].try_into().unwrap()), 8192);
    assert_eq!(out[462 + 4], 0x83);
    assert_eq!(
        u32::from_le_bytes(out[462 + 8..462 + 12].try_into().unwrap()),
        10240
    );
}

#[test]
fn every_disk_container_converts_to_every_other() {
    let disk = sample_disk();
    let source = fixed_vhd(&disk);
    let mut produced = Vec::new();
    for target in disk_targets() {
        let files = convert_bytes("disk.vhd", &source, target)
            .unwrap_or_else(|error| panic!("vhd -> {target:?}: {error:?}"));
        assert_eq!(files.len(), 1);
        assert!(
            has_magic(target, &files[0].bytes),
            "vhd -> {target:?} produced the wrong container magic"
        );
        produced.push((target, files[0].bytes.clone()));
    }
    for (source_target, bytes) in &produced {
        let input_name = format!("disk.{}", extension(*source_target));
        for target in disk_targets() {
            if target == *source_target {
                continue;
            }
            let files = convert_bytes(&input_name, bytes, target)
                .unwrap_or_else(|error| panic!("{source_target:?} -> {target:?}: {error:?}"));
            assert_eq!(files.len(), 1);
            assert!(
                has_magic(target, &files[0].bytes),
                "{source_target:?} -> {target:?} produced the wrong container magic"
            );
        }
    }
}

#[test]
fn disk_formats_are_registered_with_their_conversion_matrix() {
    let registry = native_format_registry();
    let row = |input: InputFormat| {
        registry
            .iter()
            .find(|handler| handler.input == input)
            .unwrap_or_else(|| panic!("{input:?} is missing from the registry"))
    };
    let outputs = |input: InputFormat| -> Vec<OutputFormat> { row(input).outputs.clone() };
    for input in [InputFormat::Mbr, InputFormat::Gpt] {
        let outputs = outputs(input);
        assert!(outputs.contains(&OutputFormat::Mbr), "{input:?}");
        assert!(outputs.contains(&OutputFormat::Gpt), "{input:?}");
        assert!(!outputs.contains(&OutputFormat::Vhd), "{input:?}");
    }
    for input in [
        InputFormat::Vhd,
        InputFormat::Vhdx,
        InputFormat::Vmdk,
        InputFormat::Vdi,
        InputFormat::Qcow,
        InputFormat::Dmg,
    ] {
        let outputs = outputs(input);
        for target in disk_targets() {
            assert!(outputs.contains(&target), "{input:?} -> {target:?}");
        }
        assert!(!outputs.contains(&OutputFormat::Mbr), "{input:?}");
        assert!(!outputs.contains(&OutputFormat::Gpt), "{input:?}");
    }
    assert_eq!(row(InputFormat::Qcow).canonical_extension, Some("qcow"));
}

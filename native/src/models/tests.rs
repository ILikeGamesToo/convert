// SPDX-License-Identifier: GPL-2.0-or-later

use super::mesh::Mesh;
use crate::convert::convert_bytes;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::input_format::{detect, InputFormat};
use std::io::{Cursor, Write};

fn tetrahedron() -> Mesh {
    Mesh {
        positions: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        normals: Vec::new(),
        colors: Vec::new(),
        indices: vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]],
    }
}

fn assert_tetrahedron(mesh: &Mesh) {
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.indices.len(), 4);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for position in &mesh.positions {
        for axis in 0..3 {
            min[axis] = min[axis].min(position[axis]);
            max[axis] = max[axis].max(position[axis]);
        }
    }
    for axis in 0..3 {
        assert!((min[axis] + 0.0).abs() < 1e-4, "{min:?}");
        assert!((max[axis] - 1.0).abs() < 1e-4, "{max:?}");
    }
}

const ASCII_STL: &str = "solid tetra
facet normal 0 0 1
outer loop
vertex 0 0 0
vertex 0 1 0
vertex 1 0 0
endloop
endfacet
facet normal 0 -1 0
outer loop
vertex 0 0 0
vertex 1 0 0
vertex 0 0 1
endloop
endfacet
facet normal 1 0 0
outer loop
vertex 1 0 0
vertex 0 1 0
vertex 0 0 1
endloop
endfacet
facet normal -1 -1 -1
outer loop
vertex 0 1 0
vertex 0 0 1
vertex 0 0 0
endloop
endfacet
endsolid tetra
";

#[test]
fn stl_reads_ascii_and_converts_to_every_model_target() {
    for target in [
        OutputFormat::Stl,
        OutputFormat::Obj,
        OutputFormat::Glb,
        OutputFormat::Ply,
    ] {
        let files = convert_bytes("tetra.stl", ASCII_STL.as_bytes(), target).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].name,
            std::path::PathBuf::from(format!("tetra.{}", target.extension()))
        );
        assert!(!files[0].bytes.is_empty());
    }
    let obj = convert_bytes("tetra.stl", ASCII_STL.as_bytes(), OutputFormat::Obj).unwrap();
    let text = String::from_utf8(obj[0].bytes.clone()).unwrap();
    assert_eq!(
        text.lines().filter(|line| line.starts_with("v ")).count(),
        4
    );
    assert_eq!(
        text.lines().filter(|line| line.starts_with("f ")).count(),
        4
    );
    // STL is Z-up and OBJ is Y-up, so the STL vertex (0, 0, 1) becomes (0, 1, 0).
    assert!(text.contains("v 0 1 0"), "{text}");
}

#[test]
fn obj_reads_quads_and_writes_stl_and_glb() {
    let obj = b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n";
    let stl = convert_bytes("quad.obj", obj, OutputFormat::Stl).unwrap();
    assert_eq!(stl[0].bytes.len(), 84 + 50 * 2);
    let glb = convert_bytes("quad.obj", obj, OutputFormat::Glb).unwrap();
    assert!(glb[0].bytes.starts_with(b"glTF"));
    let mesh = super::gltf::read(&glb[0].bytes, "glb").unwrap();
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.indices.len(), 2);
}

#[test]
fn glb_round_trips_positions_and_colours() {
    let mut mesh = tetrahedron();
    mesh.colors = vec![
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 255, 255],
    ];
    let bytes = super::gltf::write_glb(&mesh).unwrap();
    let read = super::gltf::read(&bytes, "glb").unwrap();
    assert_tetrahedron(&read);
    assert_eq!(read.colors.len(), 4);
    assert_eq!(read.colors[0], [255, 0, 0, 255]);
    assert_eq!(read.normals.len(), 4);
}

#[test]
fn ply_round_trips_binary_and_reads_ascii() {
    let mut mesh = tetrahedron();
    mesh.colors = vec![
        [10, 20, 30, 255],
        [40, 50, 60, 255],
        [70, 80, 90, 255],
        [100, 110, 120, 255],
    ];
    let bytes = super::ply::write(&mesh).unwrap();
    assert!(bytes.starts_with(b"ply\nformat binary_little_endian 1.0\n"));
    let read = super::ply::read(&bytes).unwrap();
    assert_tetrahedron(&read);
    assert_eq!(read.colors[0], [10, 20, 30, 255]);
    assert_eq!(read.normals.len(), 4);

    let ascii = b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n";
    let read = super::ply::read(ascii).unwrap();
    assert_eq!(read.positions.len(), 3);
    assert_eq!(read.indices, vec![[0, 1, 2]]);
}

fn three_mf_package() -> Vec<u8> {
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
<Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#;
    let model = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
<resources>
<object id="1" type="model">
<mesh>
<vertices>
<vertex x="0" y="0" z="0"/>
<vertex x="1" y="0" z="0"/>
<vertex x="0" y="1" z="0"/>
<vertex x="0" y="0" z="1"/>
</vertices>
<triangles>
<triangle v1="0" v2="2" v3="1"/>
<triangle v1="0" v2="1" v3="3"/>
<triangle v1="1" v2="2" v3="3"/>
<triangle v1="2" v2="0" v3="3"/>
</triangles>
</mesh>
</object>
</resources>
<build><item objectid="1" transform="1 0 0 0 1 0 0 0 1 2 0 0"/></build>
</model>"#;
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("_rels/.rels", options).unwrap();
    writer.write_all(rels.as_bytes()).unwrap();
    writer.start_file("3D/3dmodel.model", options).unwrap();
    writer.write_all(model.as_bytes()).unwrap();
    writer.finish().unwrap().into_inner()
}

#[test]
fn three_mf_reads_zip_xml_and_applies_transform_and_up_axis() {
    let bytes = three_mf_package();
    let mesh = super::threemf::read(&bytes).unwrap();
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.indices.len(), 4);
    // Build item translates X by 2; 3MF is Z-up, so (0, 0, 1) becomes (2, 1, 0).
    assert!(mesh
        .positions
        .iter()
        .any(|position| (position[0] - 2.0).abs() < 1e-4
            && (position[1] - 1.0).abs() < 1e-4
            && position[2].abs() < 1e-4));
}

const COLLADA: &str = r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
<asset><up_axis>Z_UP</up_axis></asset>
<library_geometries>
<geometry id="tetra-mesh">
<mesh>
<source id="tetra-positions">
<float_array id="tetra-positions-array" count="12">0 0 0 1 0 0 0 1 0 0 0 1</float_array>
<technique_common><accessor source="#tetra-positions-array" count="4" stride="3"/></technique_common>
</source>
<vertices id="tetra-vertices">
<input semantic="POSITION" source="#tetra-positions"/>
</vertices>
<triangles count="4">
<input semantic="VERTEX" source="#tetra-vertices" offset="0"/>
<p>0 2 1 0 1 3 1 2 3 2 0 3</p>
</triangles>
</mesh>
</geometry>
</library_geometries>
<library_visual_scenes>
<visual_scene id="scene">
<node id="node" name="node">
<translate>1 0 0</translate>
<instance_geometry url="#tetra-mesh"/>
</node>
</visual_scene>
</library_visual_scenes>
<scene><instance_visual_scene url="#scene"/></scene>
</COLLADA>
"##;

#[test]
fn collada_reads_geometry_scene_transform_and_up_axis() {
    let mesh = super::collada::read(COLLADA.as_bytes()).unwrap();
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.indices.len(), 4);
    // Translate X by 1, then Z-up to Y-up: (0, 0, 1) becomes (1, 1, 0).
    assert!(mesh
        .positions
        .iter()
        .any(|position| (position[0] - 1.0).abs() < 1e-4
            && (position[1] - 1.0).abs() < 1e-4
            && position[2].abs() < 1e-4));
}

const ASCII_FBX: &str = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
    FBXHeaderVersion: 1003
}
GlobalSettings:  {
    Version: 1000
    Properties70:  {
        P: "UpAxis", "int", "", "", 1
    }
}
Objects:  {
    Geometry: 100, "Geometry::Tetra", "Mesh" {
        Vertices: *12 {
            a: 0,0,0,1,0,0,0,1,0,0,0,1
        }
        PolygonVertexIndex: *12 {
            a: 0,2,-2,0,1,-4,1,2,-4,2,0,-4
        }
    }
    Model: 200, "Model::Tetra", "Mesh" {
        Version: 232
        Properties70:  {
            P: "Lcl Translation", "Lcl Translation", "", "A",1,0,0
            P: "Lcl Rotation", "Lcl Rotation", "", "A",0,0,0
            P: "Lcl Scaling", "Lcl Scaling", "", "A",1,1,1
        }
    }
}
Connections:  {
    C: "OO",100,200
}
"#;

#[test]
fn fbx_ascii_reads_geometry_and_model_transform() {
    let mesh = super::fbx::read(ASCII_FBX.as_bytes()).unwrap();
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.indices.len(), 4);
    assert!(mesh
        .positions
        .iter()
        .any(|position| (position[0] - 2.0).abs() < 1e-4
            && position[1].abs() < 1e-4
            && position[2].abs() < 1e-4));
}

fn fbx_prop_i32(value: i32) -> Vec<u8> {
    let mut bytes = vec![b'I'];
    bytes.extend_from_slice(&value.to_le_bytes());
    bytes
}

fn fbx_prop_f64(value: f64) -> Vec<u8> {
    let mut bytes = vec![b'D'];
    bytes.extend_from_slice(&value.to_le_bytes());
    bytes
}

fn fbx_prop_str(value: &str) -> Vec<u8> {
    let mut bytes = vec![b'S'];
    bytes.extend_from_slice(&(value.len() as u32).to_le_bytes());
    bytes.extend_from_slice(value.as_bytes());
    bytes
}

fn fbx_prop_f64_array(values: &[f64]) -> Vec<u8> {
    let mut bytes = vec![b'd'];
    bytes.extend_from_slice(&(values.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    let data: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&data);
    bytes
}

fn fbx_prop_i64_array(values: &[i64]) -> Vec<u8> {
    let mut bytes = vec![b'l'];
    bytes.extend_from_slice(&(values.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    let data: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&data);
    bytes
}

struct FbxBinaryWriter {
    bytes: Vec<u8>,
}

impl FbxBinaryWriter {
    fn node(&mut self, name: &str, props: &[u8], num_props: u32, children: impl FnOnce(&mut Self)) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(&[0_u8; 12]);
        self.bytes.push(name.len() as u8);
        self.bytes.extend_from_slice(name.as_bytes());
        self.bytes.extend_from_slice(props);
        let before_children = self.bytes.len();
        children(self);
        let has_children = self.bytes.len() > before_children;
        if has_children {
            self.bytes.extend_from_slice(&[0_u8; 13]);
        }
        let end_offset = self.bytes.len() as u32;
        self.bytes[start..start + 4].copy_from_slice(&end_offset.to_le_bytes());
        self.bytes[start + 4..start + 8].copy_from_slice(&num_props.to_le_bytes());
        self.bytes[start + 8..start + 12].copy_from_slice(&(props.len() as u32).to_le_bytes());
    }
}

fn binary_fbx() -> Vec<u8> {
    let mut writer = FbxBinaryWriter {
        bytes: b"Kaydara FBX Binary  \x00\x1a\x00".to_vec(),
    };
    writer.bytes.extend_from_slice(&7400_u32.to_le_bytes());
    writer.node("GlobalSettings", &[], 0, |writer| {
        writer.node("Properties70", &[], 0, |writer| {
            let mut props = Vec::new();
            props.extend(fbx_prop_str("UpAxis"));
            props.extend(fbx_prop_str("int"));
            props.extend(fbx_prop_str(""));
            props.extend(fbx_prop_str(""));
            props.extend(fbx_prop_i32(1));
            writer.node("P", &props, 5, |_| {});
        });
    });
    writer.node("Objects", &[], 0, |writer| {
        let mut geometry_props = Vec::new();
        geometry_props.extend(fbx_prop_i32(100));
        geometry_props.extend(fbx_prop_str("Geometry::Tetra"));
        geometry_props.extend(fbx_prop_str("Mesh"));
        writer.node("Geometry", &geometry_props, 3, |writer| {
            let vertices =
                fbx_prop_f64_array(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
            writer.node("Vertices", &vertices, 1, |_| {});
            let indices = fbx_prop_i64_array(&[0, 2, -2, 0, 1, -4, 1, 2, -4, 2, 0, -4]);
            writer.node("PolygonVertexIndex", &indices, 1, |_| {});
        });
        let mut model_props = Vec::new();
        model_props.extend(fbx_prop_i32(200));
        model_props.extend(fbx_prop_str("Model::Tetra"));
        model_props.extend(fbx_prop_str("Mesh"));
        writer.node("Model", &model_props, 3, |writer| {
            writer.node("Properties70", &[], 0, |writer| {
                let mut props = Vec::new();
                props.extend(fbx_prop_str("Lcl Translation"));
                props.extend(fbx_prop_str("Lcl Translation"));
                props.extend(fbx_prop_str(""));
                props.extend(fbx_prop_str("A"));
                props.extend(fbx_prop_f64(1.0));
                props.extend(fbx_prop_f64(0.0));
                props.extend(fbx_prop_f64(0.0));
                writer.node("P", &props, 7, |_| {});
            });
        });
    });
    writer.node("Connections", &[], 0, |writer| {
        let mut props = Vec::new();
        props.extend(fbx_prop_str("OO"));
        props.extend(fbx_prop_i32(100));
        props.extend(fbx_prop_i32(200));
        writer.node("C", &props, 3, |_| {});
    });
    writer.bytes
}

#[test]
fn fbx_binary_reads_geometry_and_model_transform() {
    let bytes = binary_fbx();
    let mesh = super::fbx::read(&bytes).unwrap();
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.indices.len(), 4);
    assert!(mesh
        .positions
        .iter()
        .any(|position| (position[0] - 2.0).abs() < 1e-4
            && position[1].abs() < 1e-4
            && position[2].abs() < 1e-4));
}

#[test]
fn model_inputs_and_targets_are_isolated_from_other_media() {
    assert!(matches!(
        convert_bytes("tetra.stl", ASCII_STL.as_bytes(), OutputFormat::Png),
        Err(ConvertError::Unsupported { .. })
    ));
    assert!(matches!(
        convert_bytes("image.png", b"not a png", OutputFormat::Stl),
        Err(ConvertError::Unsupported { .. })
    ));
    assert!(matches!(
        convert_bytes("tetra.stl", ASCII_STL.as_bytes(), OutputFormat::Text),
        Err(ConvertError::Unsupported { .. })
    ));
    let zipped = convert_bytes("tetra.stl", ASCII_STL.as_bytes(), OutputFormat::Zip).unwrap();
    assert_eq!(zipped[0].name, std::path::PathBuf::from("tetra.zip"));
}

#[test]
fn model_extensions_are_detected() {
    let directory = std::env::temp_dir();
    let cases: [(&str, &[u8], InputFormat); 8] = [
        ("model.3mf", b"PK\x03\x04", InputFormat::ThreeMf),
        ("model.stl", b"solid x\n", InputFormat::Stl),
        ("model.glb", b"glTF\x02\x00\x00\x00", InputFormat::Glb),
        ("model.obj", b"v 0 0 0\n", InputFormat::Obj),
        ("model.fbx", b"; FBX 7.4.0\n", InputFormat::Fbx),
        ("model.gltf", b"{\"asset\":{}}", InputFormat::Gltf),
        ("model.dae", b"<COLLADA/>", InputFormat::Dae),
        ("model.ply", b"ply\n", InputFormat::Ply),
    ];
    for (name, bytes, expected) in cases {
        let path = directory.join(format!("convert2it-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(detect(&path), expected, "{name}");
        let _ = std::fs::remove_file(&path);
    }
}

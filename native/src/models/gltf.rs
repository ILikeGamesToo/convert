// SPDX-License-Identifier: GPL-2.0-or-later

//! glTF 2.0 (`.gltf`) and binary glTF (`.glb`) scenes. Reading uses the `gltf`
//! crate for both containers and embedded data-URI buffers; writing emits a
//! single-mesh GLB with positions, normals, optional vertex colours and
//! indices.

use super::mesh::{identity, mul, Mat4, Mesh, Vec3};
use crate::error::ConvertError;
use gltf::mesh::Mode;
use gltf::Gltf;
use serde_json::json;

pub(crate) fn read(input: &[u8], extension: &str) -> Result<Mesh, ConvertError> {
    let gltf = Gltf::from_slice(input).map_err(|error| {
        ConvertError::Model(format!(
            "could not read the {}: {error}",
            if extension == "glb" { "GLB" } else { "glTF" }
        ))
    })?;
    let buffers = gltf::import_buffers(&gltf.document, None, gltf.blob).map_err(|error| {
        ConvertError::Model(format!(
            "could not read the {} buffers: {error}",
            if extension == "glb" { "GLB" } else { "glTF" }
        ))
    })?;
    let document = &gltf.document;
    let mut mesh = Mesh::default();
    if let Some(scene) = document
        .default_scene()
        .or_else(|| document.scenes().next())
    {
        for node in scene.nodes() {
            append_node(&mut mesh, &node, &buffers, &identity(), 0)?;
        }
    } else {
        for gltf_mesh in document.meshes() {
            append_mesh(&mut mesh, &gltf_mesh, &buffers, &identity())?;
        }
    }
    Ok(mesh)
}

fn append_node(
    out: &mut Mesh,
    node: &gltf::Node<'_>,
    buffers: &[gltf::buffer::Data],
    parent: &Mat4,
    depth: usize,
) -> Result<(), ConvertError> {
    if depth > 64 {
        return Err(ConvertError::Model(
            "the glTF node hierarchy is nested too deeply".to_owned(),
        ));
    }
    let world = mul(parent, &node.transform().matrix());
    if let Some(mesh) = node.mesh() {
        append_mesh(out, &mesh, buffers, &world)?;
    }
    for child in node.children() {
        append_node(out, &child, buffers, &world, depth + 1)?;
    }
    Ok(())
}

fn append_mesh(
    out: &mut Mesh,
    mesh: &gltf::Mesh<'_>,
    buffers: &[gltf::buffer::Data],
    transform: &Mat4,
) -> Result<(), ConvertError> {
    for primitive in mesh.primitives() {
        let reader = primitive.reader(|buffer| Some(&buffers[buffer.index()]));
        let Some(positions) = reader.read_positions() else {
            continue;
        };
        let positions: Vec<Vec3> = positions.collect();
        if positions.is_empty() {
            continue;
        }
        let normals: Vec<Vec3> = reader
            .read_normals()
            .map(|normals| normals.collect())
            .unwrap_or_default();
        let normals = if normals.len() == positions.len() {
            normals
        } else {
            Vec::new()
        };
        let colors: Vec<[u8; 4]> = reader
            .read_colors(0)
            .map(|colors| colors.into_rgba_u8().collect())
            .unwrap_or_default();
        let colors = if colors.len() == positions.len() {
            colors
        } else {
            Vec::new()
        };
        let indices: Vec<u32> = match reader.read_indices() {
            Some(indices) => indices.into_u32().collect(),
            None => (0..positions.len() as u32).collect(),
        };
        let mut triangles = Vec::new();
        match primitive.mode() {
            Mode::Triangles => {
                for triangle in indices.as_chunks::<3>().0 {
                    triangles.push(*triangle);
                }
            }
            Mode::TriangleStrip => {
                for index in 0..indices.len().saturating_sub(2) {
                    if index % 2 == 0 {
                        triangles.push([indices[index], indices[index + 1], indices[index + 2]]);
                    } else {
                        triangles.push([indices[index + 1], indices[index], indices[index + 2]]);
                    }
                }
            }
            Mode::TriangleFan => {
                for index in 1..indices.len().saturating_sub(1) {
                    triangles.push([indices[0], indices[index], indices[index + 1]]);
                }
            }
            Mode::Points => {}
            _ => continue,
        }
        for &[a, b, c] in &triangles {
            if a as usize >= positions.len()
                || b as usize >= positions.len()
                || c as usize >= positions.len()
            {
                return Err(ConvertError::Model(
                    "the glTF contains a face that references a missing vertex".to_owned(),
                ));
            }
        }
        let part = Mesh {
            positions,
            normals,
            colors,
            indices: triangles,
        };
        out.append(&part, transform);
    }
    Ok(())
}

pub(crate) fn write_glb(mesh: &Mesh) -> Result<Vec<u8>, ConvertError> {
    let mut mesh = mesh.clone();
    mesh.ensure_normals();
    let (min, max) = mesh.bounds().unwrap_or(([0.0; 3], [0.0; 3]));
    let has_colors = mesh.colors.len() == mesh.positions.len();
    let has_indices = !mesh.indices.is_empty();

    let mut binary = Vec::new();
    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();

    let position_offset = binary.len();
    for position in &mesh.positions {
        for value in position {
            binary.extend_from_slice(&value.to_le_bytes());
        }
    }
    buffer_views.push(json!({
        "buffer": 0,
        "byteOffset": position_offset,
        "byteLength": mesh.positions.len() * 12,
        "target": 34962,
    }));
    accessors.push(json!({
        "bufferView": 0,
        "componentType": 5126,
        "count": mesh.positions.len(),
        "type": "VEC3",
        "min": min,
        "max": max,
    }));

    let normal_offset = binary.len();
    for normal in &mesh.normals {
        for value in normal {
            binary.extend_from_slice(&value.to_le_bytes());
        }
    }
    buffer_views.push(json!({
        "buffer": 0,
        "byteOffset": normal_offset,
        "byteLength": mesh.normals.len() * 12,
        "target": 34962,
    }));
    accessors.push(json!({
        "bufferView": 1,
        "componentType": 5126,
        "count": mesh.normals.len(),
        "type": "VEC3",
    }));

    let mut attributes = json!({
        "POSITION": 0,
        "NORMAL": 1,
    });
    if has_colors {
        let color_offset = binary.len();
        for color in &mesh.colors {
            binary.extend_from_slice(color);
        }
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": color_offset,
            "byteLength": mesh.colors.len() * 4,
            "target": 34962,
        }));
        accessors.push(json!({
            "bufferView": 2,
            "componentType": 5121,
            "normalized": true,
            "count": mesh.colors.len(),
            "type": "VEC4",
        }));
        attributes["COLOR_0"] = json!(2);
    }

    let mut primitive = json!({
        "attributes": attributes,
        "mode": if has_indices { 4 } else { 0 },
    });
    if has_indices {
        let index_offset = binary.len();
        for [a, b, c] in &mesh.indices {
            for index in [a, b, c] {
                binary.extend_from_slice(&index.to_le_bytes());
            }
        }
        let view_index = buffer_views.len();
        buffer_views.push(json!({
            "buffer": 0,
            "byteOffset": index_offset,
            "byteLength": mesh.indices.len() * 12,
            "target": 34963,
        }));
        let accessor_index = accessors.len();
        accessors.push(json!({
            "bufferView": view_index,
            "componentType": 5125,
            "count": mesh.indices.len() * 3,
            "type": "SCALAR",
        }));
        primitive["indices"] = json!(accessor_index);
    }

    let document = json!({
        "asset": {
            "version": "2.0",
            "generator": "convert2it",
        },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0 }],
        "meshes": [{ "primitives": [primitive] }],
        "accessors": accessors,
        "bufferViews": buffer_views,
        "buffers": [{ "byteLength": binary.len() }],
    });
    let mut json_bytes = serde_json::to_vec(&document)
        .map_err(|error| ConvertError::Model(format!("could not write the GLB: {error}")))?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while binary.len() % 4 != 0 {
        binary.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + binary.len();
    let mut output = Vec::with_capacity(total);
    output.extend_from_slice(b"glTF");
    output.extend_from_slice(&2_u32.to_le_bytes());
    output.extend_from_slice(&(total as u32).to_le_bytes());
    output.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    output.extend_from_slice(&0x4E4F_534A_u32.to_le_bytes());
    output.extend_from_slice(&json_bytes);
    output.extend_from_slice(&(binary.len() as u32).to_le_bytes());
    output.extend_from_slice(&0x004E_4942_u32.to_le_bytes());
    output.extend_from_slice(&binary);
    Ok(output)
}

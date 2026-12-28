// SPDX-License-Identifier: GPL-2.0-or-later

//! Polygon File Format (PLY) meshes, read and written with `ply-rs`. ASCII,
//! binary little-endian and binary big-endian inputs are accepted; output is
//! binary little-endian with positions, normals, optional colours and triangle
//! faces.

use super::mesh::Mesh;
use crate::error::ConvertError;
use ply_rs::parser::Parser;
use ply_rs::ply::{DefaultElement, Property};
use std::fmt::Write as _;
use std::io::Cursor;

pub(crate) fn read(input: &[u8]) -> Result<Mesh, ConvertError> {
    let parser = Parser::<DefaultElement>::new();
    let ply = parser
        .read_ply(&mut Cursor::new(input))
        .map_err(|error| ConvertError::Model(format!("could not read the PLY: {error}")))?;
    let vertices = ply
        .payload
        .get("vertex")
        .ok_or_else(|| ConvertError::Model("the PLY has no vertex element".to_owned()))?;
    let mut mesh = Mesh::default();
    for vertex in vertices {
        let (Some(x), Some(y), Some(z)) = (
            property_f64(vertex, "x"),
            property_f64(vertex, "y"),
            property_f64(vertex, "z"),
        ) else {
            return Err(ConvertError::Model(
                "a PLY vertex is missing x, y or z".to_owned(),
            ));
        };
        mesh.positions.push([x as f32, y as f32, z as f32]);
    }
    let has_normals = vertices.iter().all(|vertex| {
        property_f64(vertex, "nx").is_some()
            && property_f64(vertex, "ny").is_some()
            && property_f64(vertex, "nz").is_some()
    });
    if has_normals {
        mesh.normals = vertices
            .iter()
            .map(|vertex| {
                [
                    property_f64(vertex, "nx").unwrap_or(0.0) as f32,
                    property_f64(vertex, "ny").unwrap_or(0.0) as f32,
                    property_f64(vertex, "nz").unwrap_or(0.0) as f32,
                ]
            })
            .collect();
    }
    let has_colors = vertices.iter().all(|vertex| {
        color_channel(vertex, "red").is_some()
            && color_channel(vertex, "green").is_some()
            && color_channel(vertex, "blue").is_some()
    });
    if has_colors {
        mesh.colors = vertices
            .iter()
            .map(|vertex| {
                [
                    color_channel(vertex, "red").unwrap_or(255),
                    color_channel(vertex, "green").unwrap_or(255),
                    color_channel(vertex, "blue").unwrap_or(255),
                    color_channel(vertex, "alpha").unwrap_or(255),
                ]
            })
            .collect();
    }
    if let Some(faces) = ply.payload.get("face") {
        for face in faces {
            let Some(indices) = face_indices(face) else {
                continue;
            };
            if indices.len() < 3 {
                continue;
            }
            for index in 1..indices.len() - 1 {
                let triangle = [indices[0], indices[index], indices[index + 1]];
                if triangle
                    .iter()
                    .any(|index| *index as usize >= mesh.positions.len())
                {
                    return Err(ConvertError::Model(
                        "the PLY contains a face that references a missing vertex".to_owned(),
                    ));
                }
                mesh.indices.push(triangle);
            }
        }
    }
    Ok(mesh)
}

fn property_f64(element: &DefaultElement, name: &str) -> Option<f64> {
    match element.get(name)? {
        Property::Char(value) => Some(*value as f64),
        Property::UChar(value) => Some(*value as f64),
        Property::Short(value) => Some(*value as f64),
        Property::UShort(value) => Some(*value as f64),
        Property::Int(value) => Some(*value as f64),
        Property::UInt(value) => Some(*value as f64),
        Property::Float(value) => Some(*value as f64),
        Property::Double(value) => Some(*value),
        _ => None,
    }
}

fn color_channel(element: &DefaultElement, name: &str) -> Option<u8> {
    match element.get(name)? {
        Property::Float(value) => Some(if *value <= 1.0 {
            (*value * 255.0).round().clamp(0.0, 255.0) as u8
        } else {
            value.round().clamp(0.0, 255.0) as u8
        }),
        Property::Double(value) => Some(if *value <= 1.0 {
            (*value * 255.0).round().clamp(0.0, 255.0) as u8
        } else {
            value.round().clamp(0.0, 255.0) as u8
        }),
        _ => property_f64(element, name).map(|value| value.round().clamp(0.0, 255.0) as u8),
    }
}

fn face_indices(element: &DefaultElement) -> Option<Vec<u32>> {
    let property = element
        .get("vertex_indices")
        .or_else(|| element.get("vertex_index"))?;
    let values: Vec<u32> = match property {
        Property::ListChar(values) => values.iter().map(|value| (*value).max(0) as u32).collect(),
        Property::ListUChar(values) => values.iter().map(|value| *value as u32).collect(),
        Property::ListShort(values) => values.iter().map(|value| (*value).max(0) as u32).collect(),
        Property::ListUShort(values) => values.iter().map(|value| *value as u32).collect(),
        Property::ListInt(values) => values.iter().map(|value| (*value).max(0) as u32).collect(),
        Property::ListUInt(values) => values.clone(),
        _ => return None,
    };
    Some(values)
}

pub(crate) fn write(mesh: &Mesh) -> Result<Vec<u8>, ConvertError> {
    let mut mesh = mesh.clone();
    mesh.ensure_normals();
    let has_colors = mesh.colors.len() == mesh.positions.len();

    let mut header = String::from("ply\nformat binary_little_endian 1.0\ncomment convert2it\n");
    let _ = writeln!(header, "element vertex {}", mesh.positions.len());
    header.push_str("property float x\nproperty float y\nproperty float z\n");
    header.push_str("property float nx\nproperty float ny\nproperty float nz\n");
    if has_colors {
        header.push_str(
            "property uchar red\nproperty uchar green\nproperty uchar blue\nproperty uchar alpha\n",
        );
    }
    let _ = writeln!(header, "element face {}", mesh.indices.len());
    header.push_str("property list uchar int vertex_indices\nend_header\n");

    let mut output = header.into_bytes();
    for (index, position) in mesh.positions.iter().enumerate() {
        for value in position {
            output.extend_from_slice(&value.to_le_bytes());
        }
        for value in &mesh.normals[index] {
            output.extend_from_slice(&value.to_le_bytes());
        }
        if has_colors {
            output.extend_from_slice(&mesh.colors[index]);
        }
    }
    for &[a, b, c] in &mesh.indices {
        output.push(3);
        for index in [a, b, c] {
            output.extend_from_slice(&(index as i32).to_le_bytes());
        }
    }
    Ok(output)
}

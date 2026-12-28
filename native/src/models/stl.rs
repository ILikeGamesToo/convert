// SPDX-License-Identifier: GPL-2.0-or-later

//! STL (stereolithography) triangle meshes, read and written with `stl_io`.
//! STL is Z-up, so it is rotated into the internal Y-up frame on read and back
//! on write, matching the website's three.js loader and exporter.

use super::mesh::{face_normal, transform_point, y_up_to_z_up, z_up_to_y_up, Mesh};
use crate::error::ConvertError;
use std::io::Cursor;

pub(crate) fn read(input: &[u8]) -> Result<Mesh, ConvertError> {
    let mut cursor = Cursor::new(input);
    let indexed = stl_io::read_stl(&mut cursor)
        .map_err(|error| ConvertError::Model(format!("could not read the STL: {error}")))?;
    let rotation = z_up_to_y_up();
    let mut mesh = Mesh {
        positions: indexed
            .vertices
            .iter()
            .map(|vertex| transform_point(&rotation, vertex.0))
            .collect(),
        ..Mesh::default()
    };
    let vertex_count = mesh.positions.len();
    for face in &indexed.faces {
        let [a, b, c] = face.vertices;
        if a >= vertex_count || b >= vertex_count || c >= vertex_count {
            return Err(ConvertError::Model(
                "the STL contains a face that references a missing vertex".to_owned(),
            ));
        }
        mesh.indices.push([a as u32, b as u32, c as u32]);
    }
    Ok(mesh)
}

pub(crate) fn write(mesh: &Mesh) -> Result<Vec<u8>, ConvertError> {
    if mesh.indices.is_empty() {
        return Err(ConvertError::Model(
            "STL output needs triangles, but the model has no faces".to_owned(),
        ));
    }
    let rotation = y_up_to_z_up();
    let mut triangles = Vec::with_capacity(mesh.indices.len());
    for &[a, b, c] in &mesh.indices {
        let (Some(pa), Some(pb), Some(pc)) = (
            mesh.positions.get(a as usize),
            mesh.positions.get(b as usize),
            mesh.positions.get(c as usize),
        ) else {
            return Err(ConvertError::Model(
                "the model contains a face that references a missing vertex".to_owned(),
            ));
        };
        let va = transform_point(&rotation, *pa);
        let vb = transform_point(&rotation, *pb);
        let vc = transform_point(&rotation, *pc);
        triangles.push(stl_io::Triangle {
            normal: stl_io::Normal::new(face_normal(va, vb, vc)),
            vertices: [
                stl_io::Vertex::new(va),
                stl_io::Vertex::new(vb),
                stl_io::Vertex::new(vc),
            ],
        });
    }
    let mut output = Vec::new();
    stl_io::write_stl(&mut output, triangles.iter())
        .map_err(|error| ConvertError::Model(format!("could not write the STL: {error}")))?;
    Ok(output)
}

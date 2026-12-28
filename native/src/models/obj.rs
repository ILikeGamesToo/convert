// SPDX-License-Identifier: GPL-2.0-or-later

//! Wavefront OBJ meshes. Reading uses `tobj` with triangulation and a single
//! index; writing emits `v`, `vn` and triangle `f` records.

use super::mesh::{Mesh, Vec3};
use crate::error::ConvertError;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;

pub(crate) fn read(input: &[u8]) -> Result<Mesh, ConvertError> {
    let mut cursor = Cursor::new(input);
    let options = tobj::LoadOptions {
        triangulate: true,
        single_index: true,
        ..Default::default()
    };
    let (models, _) =
        tobj::load_obj_buf(&mut cursor, &options, |_| Ok((Vec::new(), HashMap::new())))
            .map_err(|error| ConvertError::Model(format!("could not read the OBJ: {error:?}")))?;

    let mut mesh = Mesh::default();
    for model in models {
        let source = &model.mesh;
        let positions: Vec<Vec3> = source
            .positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|chunk| [chunk[0], chunk[1], chunk[2]])
            .collect();
        let normals: Vec<Vec3> = if source.normals.len() == source.positions.len() {
            source
                .normals
                .as_chunks::<3>()
                .0
                .iter()
                .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                .collect()
        } else {
            Vec::new()
        };
        let colors: Vec<[u8; 4]> = if source.vertex_color.len() == source.positions.len() {
            source
                .vertex_color
                .as_chunks::<3>()
                .0
                .iter()
                .map(|chunk| {
                    [
                        channel_to_u8(chunk[0]),
                        channel_to_u8(chunk[1]),
                        channel_to_u8(chunk[2]),
                        255,
                    ]
                })
                .collect()
        } else {
            Vec::new()
        };
        let mut indices = Vec::with_capacity(source.indices.len() / 3);
        for triangle in source.indices.as_chunks::<3>().0 {
            let [a, b, c] = *triangle;
            if (a as usize) >= positions.len()
                || (b as usize) >= positions.len()
                || (c as usize) >= positions.len()
            {
                return Err(ConvertError::Model(
                    "the OBJ contains a face that references a missing vertex".to_owned(),
                ));
            }
            indices.push([a, b, c]);
        }
        let part = Mesh {
            positions,
            normals,
            colors,
            indices,
        };
        mesh.append(&part, &super::mesh::identity());
    }
    Ok(mesh)
}

fn channel_to_u8(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

pub(crate) fn write(mesh: &Mesh) -> Vec<u8> {
    let mut output = String::from("# convert2it\n");
    for position in &mesh.positions {
        let _ = writeln!(output, "v {} {} {}", position[0], position[1], position[2]);
    }
    let mut with_normals = mesh.clone();
    with_normals.ensure_normals();
    for normal in &with_normals.normals {
        let _ = writeln!(output, "vn {} {} {}", normal[0], normal[1], normal[2]);
    }
    for &[a, b, c] in &mesh.indices {
        let _ = writeln!(
            output,
            "f {}//{} {}//{} {}//{}",
            a + 1,
            a + 1,
            b + 1,
            b + 1,
            c + 1,
            c + 1
        );
    }
    output.into_bytes()
}

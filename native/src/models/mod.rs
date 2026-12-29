// SPDX-License-Identifier: GPL-2.0-or-later

//! 3D model formats: mesh readers and writers for STL, OBJ, glTF/GLB, PLY,
//! 3MF, COLLADA and FBX. Every conversion is one mesh format to another; the
//! internal mesh is Y-up and triangle-indexed.

mod collada;
mod fbx;
mod gltf;
mod mesh;
mod obj;
mod ply;
mod stl;
mod threemf;
mod xml;

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::{output_name, unsupported};
pub(crate) use mesh::Mesh;

pub(crate) fn write_obj(mesh: &Mesh) -> Vec<u8> {
    obj::write(mesh)
}

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if !target.is_model_target() || !crate::shared::is_model_extension(extension) {
        return Err(unsupported(extension, target));
    }
    let mesh = read(extension, input)?;
    if mesh.is_empty() {
        return Err(ConvertError::Model(
            "the model contains no vertices".to_owned(),
        ));
    }
    let bytes = match target {
        OutputFormat::Stl => stl::write(&mesh)?,
        OutputFormat::Obj => obj::write(&mesh),
        OutputFormat::Glb => gltf::write_glb(&mesh)?,
        OutputFormat::Ply => ply::write(&mesh)?,
        _ => unreachable!("only model targets reach the model converter"),
    };
    Ok(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }])
}

fn read(extension: &str, input: &[u8]) -> Result<Mesh, ConvertError> {
    match extension {
        "stl" => stl::read(input),
        "obj" => obj::read(input),
        "glb" | "gltf" => gltf::read(input, extension),
        "ply" => ply::read(input),
        "3mf" => threemf::read(input),
        "dae" => collada::read(input),
        "fbx" => fbx::read(input),
        _ => Err(ConvertError::Model(format!(
            "unsupported 3D model input .{extension}"
        ))),
    }
}

#[cfg(test)]
mod tests;

// SPDX-License-Identifier: GPL-2.0-or-later

//! 3D Manufacturing Format (`.3mf`): a ZIP package whose model part is XML
//! holding objects, meshes, components and build items. 3MF is Z-up, so the
//! assembled scene is rotated into the internal Y-up frame.

use super::mesh::{from_3mf_transform, identity, mul, z_up_to_y_up, Mat4, Mesh};
use super::xml::XmlNode;
use crate::error::ConvertError;
use std::collections::HashMap;
use std::io::{Cursor, Read};

#[derive(Default)]
struct Object {
    mesh: Option<Mesh>,
    components: Vec<(u64, Mat4)>,
}

pub(crate) fn read(input: &[u8]) -> Result<Mesh, ConvertError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input))
        .map_err(|error| ConvertError::Model(format!("could not open the 3MF package: {error}")))?;
    let part = model_part(&mut archive)?;
    let mut bytes = Vec::new();
    archive
        .by_name(&part)
        .map_err(|error| {
            ConvertError::Model(format!("could not read the 3MF model part: {error}"))
        })?
        .read_to_end(&mut bytes)?;
    let root = XmlNode::parse(&bytes, "3MF")?;

    let mut objects: HashMap<u64, Object> = HashMap::new();
    for resources in root.children_named("resources") {
        for object in resources.children_named("object") {
            let Some(id) = object
                .attr("id")
                .and_then(|value| value.parse::<u64>().ok())
            else {
                continue;
            };
            let mut entry = Object::default();
            if let Some(mesh_node) = object.child("mesh") {
                entry.mesh = Some(parse_mesh(mesh_node)?);
            }
            if let Some(components) = object.child("components") {
                for component in components.children_named("component") {
                    let Some(object_id) = component
                        .attr("objectid")
                        .and_then(|value| value.parse::<u64>().ok())
                    else {
                        continue;
                    };
                    entry
                        .components
                        .push((object_id, parse_transform(component.attr("transform"))));
                }
            }
            objects.insert(id, entry);
        }
    }

    let mut build_items = Vec::new();
    for build in root.children_named("build") {
        for item in build.children_named("item") {
            let Some(object_id) = item
                .attr("objectid")
                .and_then(|value| value.parse::<u64>().ok())
            else {
                continue;
            };
            build_items.push((object_id, parse_transform(item.attr("transform"))));
        }
    }

    let mut mesh = Mesh::default();
    if build_items.is_empty() {
        for object in objects.values() {
            if let Some(local) = &object.mesh {
                mesh.append(local, &identity());
            }
        }
    } else {
        for (object_id, transform) in build_items {
            append_object(&mut mesh, &objects, object_id, &transform, 0)?;
        }
    }
    mesh.transform(&z_up_to_y_up());
    Ok(mesh)
}

fn model_part(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Result<String, ConvertError> {
    let rels_bytes = archive.by_name("_rels/.rels").ok().and_then(|mut rels| {
        let mut bytes = Vec::new();
        rels.read_to_end(&mut bytes).ok().map(|_| bytes)
    });
    if let Some(bytes) = rels_bytes {
        if let Ok(root) = XmlNode::parse(&bytes, "3MF") {
            for relationship in root.children_named("Relationship") {
                let is_model = relationship
                    .attr("Type")
                    .is_some_and(|kind| kind.ends_with("/3dmodel"));
                if !is_model {
                    continue;
                }
                if let Some(target) = relationship.attr("Target") {
                    let target = target.trim_start_matches('/');
                    if archive.by_name(target).is_ok() {
                        return Ok(target.to_owned());
                    }
                }
            }
        }
    }
    for candidate in ["3D/3dmodel.model", "3d/3dmodel.model"] {
        if archive.by_name(candidate).is_ok() {
            return Ok(candidate.to_owned());
        }
    }
    let names: Vec<String> = archive.file_names().map(str::to_owned).collect();
    names
        .into_iter()
        .find(|name| name.to_ascii_lowercase().ends_with(".model"))
        .ok_or_else(|| ConvertError::Model("the 3MF package contains no model part".to_owned()))
}

fn parse_mesh(node: &XmlNode) -> Result<Mesh, ConvertError> {
    let mut mesh = Mesh::default();
    if let Some(vertices) = node.child("vertices") {
        for vertex in vertices.children_named("vertex") {
            let x = vertex
                .attr("x")
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(0.0);
            let y = vertex
                .attr("y")
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(0.0);
            let z = vertex
                .attr("z")
                .and_then(|value| value.parse::<f32>().ok())
                .unwrap_or(0.0);
            mesh.positions.push([x, y, z]);
        }
    }
    if let Some(triangles) = node.child("triangles") {
        for triangle in triangles.children_named("triangle") {
            let v1 = triangle
                .attr("v1")
                .and_then(|value| value.parse::<usize>().ok());
            let v2 = triangle
                .attr("v2")
                .and_then(|value| value.parse::<usize>().ok());
            let v3 = triangle
                .attr("v3")
                .and_then(|value| value.parse::<usize>().ok());
            let (Some(v1), Some(v2), Some(v3)) = (v1, v2, v3) else {
                continue;
            };
            if v1 >= mesh.positions.len()
                || v2 >= mesh.positions.len()
                || v3 >= mesh.positions.len()
            {
                return Err(ConvertError::Model(
                    "the 3MF contains a triangle that references a missing vertex".to_owned(),
                ));
            }
            mesh.indices.push([v1 as u32, v2 as u32, v3 as u32]);
        }
    }
    Ok(mesh)
}

fn parse_transform(value: Option<&str>) -> Mat4 {
    let Some(value) = value else {
        return identity();
    };
    let values: Vec<f32> = value
        .split_whitespace()
        .filter_map(|token| token.parse::<f32>().ok())
        .collect();
    from_3mf_transform(&values)
}

fn append_object(
    mesh: &mut Mesh,
    objects: &HashMap<u64, Object>,
    id: u64,
    transform: &Mat4,
    depth: usize,
) -> Result<(), ConvertError> {
    if depth > 64 {
        return Err(ConvertError::Model(
            "the 3MF component hierarchy is nested too deeply".to_owned(),
        ));
    }
    let Some(object) = objects.get(&id) else {
        return Ok(());
    };
    if let Some(local) = &object.mesh {
        mesh.append(local, transform);
    }
    for (child_id, child_transform) in &object.components {
        let combined = mul(transform, child_transform);
        append_object(mesh, objects, *child_id, &combined, depth + 1)?;
    }
    Ok(())
}

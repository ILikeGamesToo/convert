// SPDX-License-Identifier: GPL-2.0-or-later

//! COLLADA (`.dae`) scenes: XML geometry sources, triangle/polygon primitives
//! and the visual-scene node hierarchy with its transforms.

use super::mesh::{
    from_collada_matrix, identity, mul, rotation_axis, rotation_x, rotation_z, scaling,
    translation, Mat4, Mesh, Vec3,
};
use super::xml::XmlNode;
use crate::error::ConvertError;
use std::collections::HashMap;

struct Source {
    values: Vec<f64>,
    stride: usize,
}

struct Geometry {
    positions: Vec<Vec3>,
    indices: Vec<[u32; 3]>,
}

pub(crate) fn read(input: &[u8]) -> Result<Mesh, ConvertError> {
    let root = XmlNode::parse(input, "COLLADA")?;
    let up_axis = root
        .child("asset")
        .and_then(|asset| asset.child("up_axis"))
        .map(|axis| axis.text_trimmed().to_ascii_uppercase())
        .unwrap_or_else(|| "Y_UP".to_owned());
    let unit = root
        .child("asset")
        .and_then(|asset| asset.child("unit"))
        .and_then(|unit| unit.attr("meter"))
        .and_then(|meter| meter.parse::<f32>().ok())
        .unwrap_or(1.0);

    let mut geometries: HashMap<String, Geometry> = HashMap::new();
    for library in root.children_named("library_geometries") {
        for geometry in library.children_named("geometry") {
            let Some(id) = geometry.attr("id") else {
                continue;
            };
            let Some(mesh) = geometry.child("mesh") else {
                continue;
            };
            if let Some(parsed) = parse_mesh(mesh)? {
                geometries.insert(id.to_owned(), parsed);
            }
        }
    }

    let mut library_nodes: HashMap<String, &XmlNode> = HashMap::new();
    for library in root.children_named("library_nodes") {
        for node in library.children_named("node") {
            if let Some(id) = node.attr("id") {
                library_nodes.insert(id.to_owned(), node);
            }
        }
    }

    let mut mesh = Mesh::default();
    let visual_scene = find_visual_scene(&root);
    if let Some(scene) = visual_scene {
        for node in scene.children_named("node") {
            traverse_node(node, &identity(), &geometries, &library_nodes, &mut mesh, 0)?;
        }
    } else {
        for geometry in geometries.values() {
            let part = Mesh {
                positions: geometry.positions.clone(),
                indices: geometry.indices.clone(),
                ..Mesh::default()
            };
            mesh.append(&part, &identity());
        }
    }

    let up = match up_axis.as_str() {
        "Z_UP" => rotation_x(-90.0),
        "X_UP" => rotation_z(90.0),
        _ => identity(),
    };
    mesh.transform(&up);
    if (unit - 1.0).abs() > f32::EPSILON {
        mesh.transform(&scaling([unit, unit, unit]));
    }
    Ok(mesh)
}

fn find_visual_scene(root: &XmlNode) -> Option<&XmlNode> {
    let wanted = root
        .child("scene")
        .and_then(|scene| scene.child("instance_visual_scene"))
        .and_then(|instance| instance.attr("url"))
        .map(|url| url.trim_start_matches('#').to_owned());
    let mut first = None;
    for library in root.children_named("library_visual_scenes") {
        for scene in library.children_named("visual_scene") {
            if first.is_none() {
                first = Some(scene);
            }
            if let Some(wanted) = &wanted {
                if scene.attr("id") == Some(wanted.as_str()) {
                    return Some(scene);
                }
            }
        }
    }
    first
}

fn parse_mesh(mesh: &XmlNode) -> Result<Option<Geometry>, ConvertError> {
    let mut sources: HashMap<String, Source> = HashMap::new();
    for source in mesh.children_named("source") {
        let Some(id) = source.attr("id") else {
            continue;
        };
        let values = source
            .child("float_array")
            .map(XmlNode::parse_f64s)
            .unwrap_or_default();
        let stride = source
            .child("technique_common")
            .and_then(|technique| technique.child("accessor"))
            .and_then(|accessor| accessor.attr("stride"))
            .and_then(|stride| stride.parse::<usize>().ok())
            .filter(|stride| *stride > 0)
            .unwrap_or(3);
        sources.insert(id.to_owned(), Source { values, stride });
    }

    let mut vertices: HashMap<String, String> = HashMap::new();
    for vertex in mesh.children_named("vertices") {
        let Some(id) = vertex.attr("id") else {
            continue;
        };
        if let Some(position) = vertex.children_named("input").find(|input| {
            input
                .attr("semantic")
                .is_some_and(|semantic| semantic.eq_ignore_ascii_case("POSITION"))
        }) {
            if let Some(source) = position.attr("source") {
                vertices.insert(id.to_owned(), source.trim_start_matches('#').to_owned());
            }
        }
    }

    let mut positions = Vec::new();
    let mut indices = Vec::new();

    for primitive in &mesh.children {
        if !matches!(
            primitive.name.as_str(),
            "triangles" | "polylist" | "polygons" | "tristrips" | "trifans"
        ) {
            continue;
        }
        let inputs: Vec<(String, String, usize)> = primitive
            .children_named("input")
            .filter_map(|input| {
                let semantic = input.attr("semantic")?.to_ascii_uppercase();
                let source = input.attr("source")?.trim_start_matches('#').to_owned();
                let offset = input
                    .attr("offset")
                    .and_then(|offset| offset.parse::<usize>().ok())
                    .unwrap_or(0);
                Some((semantic, source, offset))
            })
            .collect();
        let Some((_, vertex_source, vertex_offset)) =
            inputs.iter().find(|(semantic, _, _)| semantic == "VERTEX")
        else {
            continue;
        };
        let source_id = vertices
            .get(vertex_source)
            .cloned()
            .unwrap_or_else(|| vertex_source.clone());
        let Some(source) = sources.get(&source_id) else {
            continue;
        };
        if positions.is_empty() {
            positions = source
                .values
                .chunks(source.stride)
                .map(|chunk| {
                    [
                        chunk.first().copied().unwrap_or(0.0) as f32,
                        chunk.get(1).copied().unwrap_or(0.0) as f32,
                        chunk.get(2).copied().unwrap_or(0.0) as f32,
                    ]
                })
                .collect();
        }
        let stride = inputs
            .iter()
            .map(|(_, _, offset)| offset + 1)
            .max()
            .unwrap_or(1);
        let vertex_offset = *vertex_offset;
        let mut push_triangle = |a: i64, b: i64, c: i64| -> Result<(), ConvertError> {
            let convert = |value: i64| -> Result<u32, ConvertError> {
                if value < 0 || value as usize >= positions.len() {
                    Err(ConvertError::Model(
                        "the COLLADA file contains a face that references a missing vertex"
                            .to_owned(),
                    ))
                } else {
                    Ok(value as u32)
                }
            };
            indices.push([convert(a)?, convert(b)?, convert(c)?]);
            Ok(())
        };
        match primitive.name.as_str() {
            "triangles" => {
                let values = primitive
                    .child("p")
                    .map(XmlNode::parse_i64s)
                    .unwrap_or_default();
                for triangle in values.chunks_exact(stride * 3) {
                    let a = triangle[vertex_offset];
                    let b = triangle[stride + vertex_offset];
                    let c = triangle[2 * stride + vertex_offset];
                    push_triangle(a, b, c)?;
                }
            }
            "polylist" => {
                let counts = primitive
                    .child("vcount")
                    .map(XmlNode::parse_i64s)
                    .unwrap_or_default();
                let values = primitive
                    .child("p")
                    .map(XmlNode::parse_i64s)
                    .unwrap_or_default();
                let mut cursor = 0;
                for count in counts {
                    let count = count.max(0) as usize;
                    if cursor + count * stride > values.len() {
                        break;
                    }
                    if count >= 3 {
                        let first = values[cursor + vertex_offset];
                        for index in 1..count - 1 {
                            let b = values[cursor + index * stride + vertex_offset];
                            let c = values[cursor + (index + 1) * stride + vertex_offset];
                            push_triangle(first, b, c)?;
                        }
                    }
                    cursor += count * stride;
                }
            }
            "polygons" => {
                for polygon in primitive.children_named("p") {
                    let values = polygon.parse_i64s();
                    let count = values.len() / stride;
                    if count < 3 {
                        continue;
                    }
                    let first = values[vertex_offset];
                    for index in 1..count - 1 {
                        let b = values[index * stride + vertex_offset];
                        let c = values[(index + 1) * stride + vertex_offset];
                        push_triangle(first, b, c)?;
                    }
                }
            }
            "tristrips" | "trifans" => {
                let values = primitive
                    .child("p")
                    .map(XmlNode::parse_i64s)
                    .unwrap_or_default();
                let strip: Vec<i64> = values
                    .chunks_exact(stride)
                    .map(|chunk| chunk[vertex_offset])
                    .collect();
                if primitive.name == "tristrips" {
                    for index in 0..strip.len().saturating_sub(2) {
                        if index % 2 == 0 {
                            push_triangle(strip[index], strip[index + 1], strip[index + 2])?;
                        } else {
                            push_triangle(strip[index + 1], strip[index], strip[index + 2])?;
                        }
                    }
                } else {
                    for index in 1..strip.len().saturating_sub(1) {
                        push_triangle(strip[0], strip[index], strip[index + 1])?;
                    }
                }
            }
            _ => {}
        }
    }

    if positions.is_empty() {
        return Ok(None);
    }
    Ok(Some(Geometry { positions, indices }))
}

fn traverse_node(
    node: &XmlNode,
    parent: &Mat4,
    geometries: &HashMap<String, Geometry>,
    library_nodes: &HashMap<String, &XmlNode>,
    out: &mut Mesh,
    depth: usize,
) -> Result<(), ConvertError> {
    if depth > 64 {
        return Err(ConvertError::Model(
            "the COLLADA node hierarchy is nested too deeply".to_owned(),
        ));
    }
    let mut local = identity();
    for child in &node.children {
        match child.name.as_str() {
            "matrix" => {
                let values = child.parse_f32s();
                local = mul(&local, &from_collada_matrix(&values));
            }
            "translate" => {
                let values = child.parse_f32s();
                if values.len() >= 3 {
                    local = mul(&local, &translation([values[0], values[1], values[2]]));
                }
            }
            "rotate" => {
                let values = child.parse_f32s();
                if values.len() >= 4 {
                    local = mul(
                        &local,
                        &rotation_axis([values[0], values[1], values[2]], values[3]),
                    );
                }
            }
            "scale" => {
                let values = child.parse_f32s();
                if values.len() >= 3 {
                    local = mul(&local, &scaling([values[0], values[1], values[2]]));
                }
            }
            _ => {}
        }
    }
    let world = mul(parent, &local);
    for child in &node.children {
        match child.name.as_str() {
            "instance_geometry" => {
                if let Some(url) = child.attr("url") {
                    let id = url.trim_start_matches('#');
                    if let Some(geometry) = geometries.get(id) {
                        let part = Mesh {
                            positions: geometry.positions.clone(),
                            indices: geometry.indices.clone(),
                            ..Mesh::default()
                        };
                        out.append(&part, &world);
                    }
                }
            }
            "instance_node" => {
                if let Some(url) = child.attr("url") {
                    let id = url.trim_start_matches('#');
                    if let Some(referenced) = library_nodes.get(id) {
                        traverse_node(
                            referenced,
                            &world,
                            geometries,
                            library_nodes,
                            out,
                            depth + 1,
                        )?;
                    }
                }
            }
            "node" => {
                traverse_node(child, &world, geometries, library_nodes, out, depth + 1)?;
            }
            _ => {}
        }
    }
    Ok(())
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Blockbench project (`.bbmodel`) to Wavefront OBJ.
//!
//! The website's `bbmodel` handler builds a three.js scene from the project's
//! cubes, meshes and group outliner and hands it to `OBJExporter`. This module
//! performs the same transforms in pure Rust and writes the same `v`/`f` OBJ
//! geometry, without a 3D engine.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::models::{write_obj, Mesh as ModelMesh};
use crate::options::ConversionOptions;
use crate::shared::output_name;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn bbmodel_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "bbmodel",
        message: message.into(),
    }
}

#[derive(Clone, Copy)]
struct Mat4([[f64; 4]; 4]);

impl Mat4 {
    fn identity() -> Self {
        Self([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    fn translation(x: f64, y: f64, z: f64) -> Self {
        Self([
            [1.0, 0.0, 0.0, x],
            [0.0, 1.0, 0.0, y],
            [0.0, 0.0, 1.0, z],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    fn mul(self, other: Self) -> Self {
        let mut out = [[0.0; 4]; 4];
        for row in 0..4 {
            for col in 0..4 {
                out[row][col] = (0..4).map(|k| self.0[row][k] * other.0[k][col]).sum();
            }
        }
        Self(out)
    }

    fn transform(self, point: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = point;
        [
            self.0[0][0] * x + self.0[0][1] * y + self.0[0][2] * z + self.0[0][3],
            self.0[1][0] * x + self.0[1][1] * y + self.0[1][2] * z + self.0[1][3],
            self.0[2][0] * x + self.0[2][1] * y + self.0[2][2] * z + self.0[2][3],
        ]
    }
}

fn rotation_x(angle: f64) -> Mat4 {
    let (sin, cos) = angle.sin_cos();
    Mat4([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, cos, -sin, 0.0],
        [0.0, sin, cos, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

fn rotation_y(angle: f64) -> Mat4 {
    let (sin, cos) = angle.sin_cos();
    Mat4([
        [cos, 0.0, sin, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [-sin, 0.0, cos, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

fn rotation_z(angle: f64) -> Mat4 {
    let (sin, cos) = angle.sin_cos();
    Mat4([
        [cos, -sin, 0.0, 0.0],
        [sin, cos, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

fn euler_zyx(rotation: [f64; 3]) -> Mat4 {
    let [x, y, z] = rotation.map(f64::to_radians);
    rotation_z(z).mul(rotation_y(y)).mul(rotation_x(x))
}

fn euler_xyz(rotation: [f64; 3]) -> Mat4 {
    let [x, y, z] = rotation.map(f64::to_radians);
    rotation_x(x).mul(rotation_y(y)).mul(rotation_z(z))
}

fn pivot_matrix(origin: [f64; 3], rotation: [f64; 3]) -> Mat4 {
    Mat4::translation(origin[0], origin[1], origin[2])
        .mul(euler_zyx(rotation))
        .mul(Mat4::translation(-origin[0], -origin[1], -origin[2]))
}

fn vector3(value: Option<&Value>) -> [f64; 3] {
    let Some(Value::Array(items)) = value else {
        return [0.0; 3];
    };
    [
        items.first().and_then(Value::as_f64).unwrap_or(0.0),
        items.get(1).and_then(Value::as_f64).unwrap_or(0.0),
        items.get(2).and_then(Value::as_f64).unwrap_or(0.0),
    ]
}

fn is_visible(node: &Value) -> bool {
    node.get("export").and_then(Value::as_bool) != Some(false)
        && node.get("visibility").and_then(Value::as_bool) != Some(false)
}

fn node_name(node: &Value) -> String {
    node.get("name")
        .and_then(Value::as_str)
        .or_else(|| node.get("uuid").and_then(Value::as_str))
        .unwrap_or("element")
        .to_owned()
}

#[derive(Clone)]
struct Group {
    uuid: Option<String>,
    name: String,
    origin: [f64; 3],
    rotation: [f64; 3],
    visible: bool,
    children: Vec<Value>,
}

impl Group {
    fn from_value(value: &Value, fallback: Option<&Group>) -> Self {
        let uuid = value
            .get("uuid")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| fallback.and_then(|group| group.uuid.clone()));
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| fallback.map(|group| group.name.clone()))
            .or_else(|| uuid.clone())
            .unwrap_or_else(|| "group".to_owned());
        let origin = value
            .get("origin")
            .map(|origin| vector3(Some(origin)))
            .or_else(|| fallback.map(|group| group.origin))
            .unwrap_or([0.0; 3]);
        let rotation = value
            .get("rotation")
            .map(|rotation| vector3(Some(rotation)))
            .or_else(|| fallback.map(|group| group.rotation))
            .unwrap_or([0.0; 3]);
        let visible = is_visible(value) && fallback.is_none_or(|group| group.visible);
        let children = value
            .get("children")
            .and_then(Value::as_array)
            .cloned()
            .or_else(|| fallback.map(|group| group.children.clone()))
            .unwrap_or_default();
        Self {
            uuid,
            name,
            origin,
            rotation,
            visible,
            children,
        }
    }
}

#[derive(Clone)]
struct Element {
    uuid: Option<String>,
    name: String,
    origin: [f64; 3],
    rotation: [f64; 3],
    visible: bool,
    cube: Option<Cube>,
    mesh: Option<Mesh>,
}

#[derive(Clone)]
struct Cube {
    from: [f64; 3],
    to: [f64; 3],
    inflate: f64,
    faces: Option<Value>,
}

#[derive(Clone)]
struct Mesh {
    vertices: HashMap<String, [f64; 3]>,
    faces: Vec<(String, Vec<String>)>,
}

fn parse_element(value: &Value) -> Option<Element> {
    let uuid = value.get("uuid").and_then(Value::as_str).map(str::to_owned);
    let origin = vector3(value.get("origin"));
    let rotation = vector3(value.get("rotation"));
    let visible = is_visible(value);
    let name = node_name(value);
    if let (Some(Value::Array(from)), Some(Value::Array(to))) = (value.get("from"), value.get("to"))
    {
        let from = vector3(Some(&Value::Array(from.clone())));
        let to = vector3(Some(&Value::Array(to.clone())));
        let inflate = value.get("inflate").and_then(Value::as_f64).unwrap_or(0.0);
        let faces = value.get("faces").cloned();
        return Some(Element {
            uuid,
            name,
            origin,
            rotation,
            visible,
            cube: Some(Cube {
                from,
                to,
                inflate,
                faces,
            }),
            mesh: None,
        });
    }
    if let Some(Value::Object(vertices_value)) = value.get("vertices") {
        let mut vertices = HashMap::new();
        for (id, vertex) in vertices_value {
            if let Value::Array(items) = vertex {
                if items.len() >= 3 {
                    vertices.insert(
                        id.clone(),
                        [
                            items[0].as_f64().unwrap_or(0.0),
                            items[1].as_f64().unwrap_or(0.0),
                            items[2].as_f64().unwrap_or(0.0),
                        ],
                    );
                }
            }
        }
        let mut faces = Vec::new();
        if let Some(Value::Object(faces_value)) = value.get("faces") {
            for (face_name, face) in faces_value {
                if face.is_null() {
                    continue;
                }
                let Some(face) = face.as_object() else {
                    continue;
                };
                let Some(vertices_value) = face.get("vertices") else {
                    continue;
                };
                let ids: Vec<String> = match vertices_value {
                    Value::Array(items) => items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect(),
                    Value::Object(map) => {
                        let mut keys: Vec<String> = map.keys().cloned().collect();
                        if keys.iter().all(|key| key.parse::<u64>().is_ok()) {
                            keys.sort_by_key(|key| key.parse::<u64>().unwrap_or(0));
                        }
                        keys
                    }
                    _ => Vec::new(),
                };
                if ids.len() >= 3 {
                    faces.push((face_name.clone(), ids));
                }
            }
        }
        return Some(Element {
            uuid,
            name,
            origin,
            rotation,
            visible,
            cube: None,
            mesh: Some(Mesh { vertices, faces }),
        });
    }
    None
}

struct ObjWriter {
    mesh: ModelMesh,
}

impl ObjWriter {
    fn new() -> Self {
        Self {
            mesh: ModelMesh::default(),
        }
    }

    fn begin_object(&mut self, _name: &str) {}

    fn push_vertex(&mut self, point: [f64; 3]) {
        self.mesh
            .positions
            .push([point[0] as f32, point[1] as f32, point[2] as f32]);
    }

    fn push_triangle(&mut self, a: usize, b: usize, c: usize) {
        self.mesh.indices.push([a as u32, b as u32, c as u32]);
    }
}

fn cube_face_vertices(min: [f64; 3], max: [f64; 3], face: &str) -> [[f64; 3]; 4] {
    let [min_x, min_y, min_z] = min;
    let [max_x, max_y, max_z] = max;
    match face {
        "east" => [
            [max_x, min_y, min_z],
            [max_x, max_y, min_z],
            [max_x, max_y, max_z],
            [max_x, min_y, max_z],
        ],
        "west" => [
            [min_x, min_y, max_z],
            [min_x, max_y, max_z],
            [min_x, max_y, min_z],
            [min_x, min_y, min_z],
        ],
        "up" => [
            [min_x, max_y, min_z],
            [min_x, max_y, max_z],
            [max_x, max_y, max_z],
            [max_x, max_y, min_z],
        ],
        "down" => [
            [min_x, min_y, max_z],
            [min_x, min_y, min_z],
            [max_x, min_y, min_z],
            [max_x, min_y, max_z],
        ],
        "south" => [
            [min_x, min_y, max_z],
            [max_x, min_y, max_z],
            [max_x, max_y, max_z],
            [min_x, max_y, max_z],
        ],
        "north" => [
            [max_x, min_y, min_z],
            [min_x, min_y, min_z],
            [min_x, max_y, min_z],
            [max_x, max_y, min_z],
        ],
        _ => unreachable!("only the six cube faces are listed"),
    }
}

fn cube_face_enabled(faces: Option<&Value>, face: &str) -> bool {
    let Some(Value::Object(map)) = faces else {
        return true;
    };
    match map.get(face) {
        None => true,
        Some(Value::Null) => false,
        Some(Value::Object(face)) => {
            if face.get("enabled").and_then(Value::as_bool) == Some(false) {
                return false;
            }
            !matches!(face.get("texture"), Some(Value::Null))
        }
        Some(_) => true,
    }
}

fn write_cube(writer: &mut ObjWriter, cube: &Cube, world: Mat4) {
    let min = [
        cube.from[0].min(cube.to[0]) - cube.inflate,
        cube.from[1].min(cube.to[1]) - cube.inflate,
        cube.from[2].min(cube.to[2]) - cube.inflate,
    ];
    let max = [
        cube.from[0].max(cube.to[0]) + cube.inflate,
        cube.from[1].max(cube.to[1]) + cube.inflate,
        cube.from[2].max(cube.to[2]) + cube.inflate,
    ];
    for face in ["east", "west", "up", "down", "south", "north"] {
        if !cube_face_enabled(cube.faces.as_ref(), face) {
            continue;
        }
        let base = writer.mesh.positions.len();
        for vertex in cube_face_vertices(min, max, face) {
            writer.push_vertex(world.transform(vertex));
        }
        writer.push_triangle(base, base + 1, base + 2);
        writer.push_triangle(base, base + 2, base + 3);
    }
}

fn write_mesh(writer: &mut ObjWriter, mesh: &Mesh, world: Mat4) -> Result<(), ConvertError> {
    for (_, ids) in &mesh.faces {
        let base = writer.mesh.positions.len();
        let mut count: usize = 0;
        for id in ids {
            let vertex = mesh
                .vertices
                .get(id)
                .ok_or_else(|| bbmodel_error(format!("Mesh vertex \"{id}\" is invalid.")))?;
            writer.push_vertex(world.transform(*vertex));
            count += 1;
        }
        for index in 1..count.saturating_sub(1) {
            writer.push_triangle(base, base + index, base + index + 1);
        }
    }
    Ok(())
}

struct Scene {
    groups: HashMap<String, Group>,
    elements: HashMap<String, Element>,
    attached_groups: HashSet<String>,
    attached_elements: HashSet<String>,
    writer: ObjWriter,
}

impl Scene {
    fn attach_entry(&mut self, entry: &Value, parent: Mat4) -> Result<(), ConvertError> {
        match entry {
            Value::String(uuid) => {
                if let Some(group) = self.groups.get(uuid).cloned() {
                    self.attach_group(&group, parent)?;
                } else if let Some(element) = self.elements.get(uuid).cloned() {
                    self.attach_element(&element, parent)?;
                }
            }
            Value::Object(_) => {
                if entry.get("children").and_then(Value::as_array).is_some() {
                    let uuid = entry.get("uuid").and_then(Value::as_str);
                    let fallback = uuid.and_then(|uuid| self.groups.get(uuid));
                    let group = Group::from_value(entry, fallback);
                    self.attach_group(&group, parent)?;
                } else if let Some(uuid) = entry.get("uuid").and_then(Value::as_str) {
                    if let Some(element) = self.elements.get(uuid).cloned() {
                        self.attach_element(&element, parent)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn attach_group(&mut self, group: &Group, parent: Mat4) -> Result<(), ConvertError> {
        if let Some(uuid) = &group.uuid {
            self.attached_groups.insert(uuid.clone());
        }
        if !group.visible {
            return Ok(());
        }
        let world = parent.mul(pivot_matrix(group.origin, group.rotation));
        for child in &group.children {
            self.attach_entry(child, world)?;
        }
        Ok(())
    }

    fn attach_element(&mut self, element: &Element, parent: Mat4) -> Result<(), ConvertError> {
        if let Some(uuid) = &element.uuid {
            self.attached_elements.insert(uuid.clone());
        }
        if !element.visible {
            return Ok(());
        }
        if let Some(cube) = &element.cube {
            let world = parent.mul(pivot_matrix(element.origin, element.rotation));
            self.writer.begin_object(&element.name);
            write_cube(&mut self.writer, cube, world);
        } else if let Some(mesh) = &element.mesh {
            let world = parent
                .mul(Mat4::translation(
                    element.origin[0],
                    element.origin[1],
                    element.origin[2],
                ))
                .mul(euler_xyz(element.rotation));
            self.writer.begin_object(&element.name);
            write_mesh(&mut self.writer, mesh, world)?;
        }
        Ok(())
    }
}

pub(crate) fn bbmodel_to_obj(input: &[u8]) -> Result<String, ConvertError> {
    let text = String::from_utf8_lossy(input);
    let model: Value = serde_json::from_str(&text)
        .map_err(|error| bbmodel_error(format!("Not a Blockbench model: {error}")))?;
    let Some(object) = model.as_object() else {
        return Err(bbmodel_error("Not a Blockbench model."));
    };
    for key in ["elements", "groups", "outliner"] {
        if let Some(value) = object.get(key) {
            if !value.is_array() {
                return Err(bbmodel_error("Not a Blockbench model."));
            }
        }
    }

    let mut groups = HashMap::new();
    if let Some(Value::Array(items)) = object.get("groups") {
        for item in items {
            let group = Group::from_value(item, None);
            if let Some(uuid) = &group.uuid {
                groups.insert(uuid.clone(), group);
            }
        }
    }
    let mut elements = HashMap::new();
    if let Some(Value::Array(items)) = object.get("elements") {
        for item in items {
            if let Some(element) = parse_element(item) {
                if let Some(uuid) = &element.uuid {
                    elements.insert(uuid.clone(), element);
                }
            }
        }
    }

    let mut scene = Scene {
        groups,
        elements,
        attached_groups: HashSet::new(),
        attached_elements: HashSet::new(),
        writer: ObjWriter::new(),
    };

    if let Some(Value::Array(outliner)) = object.get("outliner") {
        for entry in outliner {
            scene.attach_entry(entry, Mat4::identity())?;
        }
    }
    let remaining_groups: Vec<Group> = scene
        .groups
        .values()
        .filter(|group| {
            group
                .uuid
                .as_ref()
                .is_none_or(|uuid| !scene.attached_groups.contains(uuid))
        })
        .cloned()
        .collect();
    for group in remaining_groups {
        scene.attach_group(&group, Mat4::identity())?;
    }
    let remaining_elements: Vec<Element> = scene
        .elements
        .values()
        .filter(|element| {
            element
                .uuid
                .as_ref()
                .is_none_or(|uuid| !scene.attached_elements.contains(uuid))
        })
        .cloned()
        .collect();
    for element in remaining_elements {
        scene.attach_element(&element, Mat4::identity())?;
    }

    if scene.writer.mesh.positions.is_empty() {
        return Err(bbmodel_error(
            "No supported geometry found in .bbmodel file.",
        ));
    }
    Ok(String::from_utf8_lossy(&write_obj(&scene.writer.mesh)).into_owned())
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "bbmodel" && target == OutputFormat::Obj {
        let obj = bbmodel_to_obj(input)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: obj.into_bytes(),
        }]));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_a_cube_to_obj() {
        let model = r#"{
            "elements": [{
                "uuid": "cube-1",
                "name": "body",
                "from": [0, 0, 0],
                "to": [2, 4, 6],
                "faces": {}
            }]
        }"#;
        let obj = bbmodel_to_obj(model.as_bytes()).unwrap();
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("v ")).count(),
            24
        );
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("f ")).count(),
            12
        );
        assert!(obj.contains("v 2 0 0"));
        assert!(obj.contains("v 0 4 6"));
    }

    #[test]
    fn skips_disabled_faces_and_hidden_elements() {
        let model = r#"{
            "elements": [
                {
                    "uuid": "cube-1",
                    "from": [0, 0, 0],
                    "to": [1, 1, 1],
                    "faces": {
                        "east": {"enabled": false},
                        "west": null,
                        "up": {"texture": null}
                    }
                },
                {
                    "uuid": "hidden",
                    "from": [0, 0, 0],
                    "to": [1, 1, 1],
                    "visibility": false
                }
            ]
        }"#;
        let obj = bbmodel_to_obj(model.as_bytes()).unwrap();
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("v ")).count(),
            12
        );
        assert_eq!(obj.lines().filter(|line| line.starts_with("f ")).count(), 6);
    }

    #[test]
    fn converts_a_mesh_and_applies_group_rotation() {
        let model = r#"{
            "groups": [{"uuid": "g", "name": "root", "origin": [0, 0, 0], "rotation": [0, 0, 90]}],
            "outliner": ["g"],
            "elements": [{
                "uuid": "m",
                "name": "tri",
                "vertices": {"a": [1, 0, 0], "b": [0, 1, 0], "c": [0, 0, 1]},
                "faces": {"north": {"vertices": ["a", "b", "c"]}}
            }]
        }"#;
        let obj = bbmodel_to_obj(model.as_bytes()).unwrap();
        assert_eq!(obj.lines().filter(|line| line.starts_with("v ")).count(), 3);
        assert_eq!(obj.lines().filter(|line| line.starts_with("f ")).count(), 1);
        assert!(obj.contains("v 0 1 0"));
    }

    #[test]
    fn rejects_non_blockbench_json() {
        assert!(bbmodel_to_obj(b"{\"elements\": 1}").is_err());
        assert!(bbmodel_to_obj(b"[]").is_err());
        assert!(bbmodel_to_obj(b"{\"elements\": []}").is_err());
    }
}

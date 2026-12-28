// SPDX-License-Identifier: GPL-2.0-or-later

//! Autodesk FBX scenes, both the ASCII and the binary container. The reader
//! extracts mesh geometry, model transforms and the connection graph, then
//! assembles the scene in the internal Y-up frame.

use super::mesh::{
    euler_order, euler_xyz, identity, mul, rotation_x, rotation_z, scaling, translation, Mat4,
    Mesh, Vec3,
};
use crate::error::ConvertError;
use flate2::read::ZlibDecoder;
use std::collections::HashMap;
use std::io::Read;

#[derive(Clone, Debug)]
enum FbxProp {
    Int(i64),
    Float(f64),
    String(String),
    IntArray(Vec<i64>),
    FloatArray(Vec<f64>),
    DoubleArray(Vec<f64>),
    BoolArray,
    Raw,
}

#[derive(Clone, Debug, Default)]
struct FbxNode {
    name: String,
    props: Vec<FbxProp>,
    children: Vec<FbxNode>,
}

impl FbxNode {
    fn child(&self, name: &str) -> Option<&FbxNode> {
        self.children.iter().find(|child| child.name == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a FbxNode> {
        self.children.iter().filter(move |child| child.name == name)
    }

    fn prop_int(&self, index: usize) -> Option<i64> {
        match self.props.get(index)? {
            FbxProp::Int(value) => Some(*value),
            FbxProp::Float(value) => Some(*value as i64),
            _ => None,
        }
    }

    fn prop_float(&self, index: usize) -> Option<f64> {
        match self.props.get(index)? {
            FbxProp::Int(value) => Some(*value as f64),
            FbxProp::Float(value) => Some(*value),
            _ => None,
        }
    }

    fn prop_str(&self, index: usize) -> Option<&str> {
        match self.props.get(index)? {
            FbxProp::String(value) => Some(value),
            _ => None,
        }
    }

    fn numeric_props(&self) -> Vec<f64> {
        self.props
            .iter()
            .filter_map(|prop| match prop {
                FbxProp::Int(value) => Some(*value as f64),
                FbxProp::Float(value) => Some(*value),
                _ => None,
            })
            .collect()
    }

    fn array(&self) -> Vec<f64> {
        for prop in &self.props {
            match prop {
                FbxProp::FloatArray(values) | FbxProp::DoubleArray(values) => {
                    return values.clone();
                }
                FbxProp::IntArray(values) => {
                    return values.iter().map(|value| *value as f64).collect();
                }
                _ => {}
            }
        }
        self.child("a")
            .map(FbxNode::numeric_props)
            .unwrap_or_default()
    }

    fn int_array(&self) -> Vec<i64> {
        for prop in &self.props {
            match prop {
                FbxProp::IntArray(values) => return values.clone(),
                FbxProp::FloatArray(values) | FbxProp::DoubleArray(values) => {
                    return values.iter().map(|value| *value as i64).collect();
                }
                _ => {}
            }
        }
        self.child("a")
            .map(|node| {
                node.props
                    .iter()
                    .filter_map(|prop| match prop {
                        FbxProp::Int(value) => Some(*value),
                        FbxProp::Float(value) => Some(*value as i64),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

struct Geometry {
    positions: Vec<Vec3>,
    indices: Vec<[u32; 3]>,
}

#[derive(Default)]
struct Model {
    translation: Vec3,
    rotation: Vec3,
    scaling: Vec3,
    pre_rotation: Vec3,
    rotation_order: i32,
}

impl Model {
    fn local(&self) -> Mat4 {
        let translation = translation(self.translation);
        let pre_rotation = euler_xyz(self.pre_rotation);
        let rotation = euler_order(self.rotation, self.rotation_order);
        let scaling = scaling(self.scaling);
        mul(&mul(&mul(&translation, &pre_rotation), &rotation), &scaling)
    }
}

pub(crate) fn read(input: &[u8]) -> Result<Mesh, ConvertError> {
    let nodes = if input.starts_with(b"Kaydara FBX Binary") {
        parse_binary(input)?
    } else {
        parse_ascii(input)?
    };

    let mut up_axis = 1_i64;
    if let Some(settings) = nodes.iter().find(|node| node.name == "GlobalSettings") {
        if let Some(axis) = settings.child("UpAxis").and_then(|node| node.prop_int(0)) {
            up_axis = axis;
        }
        if let Some(properties) = settings.child("Properties70") {
            for property in properties.children_named("P") {
                if property.prop_str(0) == Some("UpAxis") {
                    if let Some(axis) = property.prop_int(4) {
                        up_axis = axis;
                    }
                }
            }
        }
    }

    let mut geometries: HashMap<i64, Geometry> = HashMap::new();
    let mut models: HashMap<i64, Model> = HashMap::new();
    if let Some(objects) = nodes.iter().find(|node| node.name == "Objects") {
        for node in &objects.children {
            match node.name.as_str() {
                "Geometry" => {
                    let Some(id) = node.prop_int(0) else {
                        continue;
                    };
                    let kind = node.prop_str(2).unwrap_or("Mesh");
                    if !kind.is_empty() && !kind.eq_ignore_ascii_case("Mesh") {
                        continue;
                    }
                    if let Some(geometry) = parse_geometry(node)? {
                        geometries.insert(id, geometry);
                    }
                }
                "Model" => {
                    let Some(id) = node.prop_int(0) else {
                        continue;
                    };
                    models.insert(id, parse_model(node));
                }
                _ => {}
            }
        }
    }

    let mut geometry_model: HashMap<i64, i64> = HashMap::new();
    let mut model_parent: HashMap<i64, i64> = HashMap::new();
    if let Some(connections) = nodes.iter().find(|node| node.name == "Connections") {
        for connection in connections.children_named("C") {
            if connection.prop_str(0) != Some("OO") {
                continue;
            }
            let (Some(child), Some(parent)) = (connection.prop_int(1), connection.prop_int(2))
            else {
                continue;
            };
            if geometries.contains_key(&child) && models.contains_key(&parent) {
                geometry_model.insert(child, parent);
            } else if models.contains_key(&child) {
                model_parent.insert(child, parent);
            }
        }
    }

    let mut mesh = Mesh::default();
    let mut world_cache: HashMap<i64, Mat4> = HashMap::new();
    for (id, geometry) in &geometries {
        let world = geometry_model
            .get(id)
            .map(|model_id| model_world(*model_id, &models, &model_parent, &mut world_cache, 0))
            .unwrap_or_else(identity);
        let part = Mesh {
            positions: geometry.positions.clone(),
            indices: geometry.indices.clone(),
            ..Mesh::default()
        };
        mesh.append(&part, &world);
    }

    let up = match up_axis {
        2 => rotation_x(-90.0),
        3 => rotation_z(90.0),
        _ => identity(),
    };
    mesh.transform(&up);
    Ok(mesh)
}

fn model_world(
    id: i64,
    models: &HashMap<i64, Model>,
    parents: &HashMap<i64, i64>,
    cache: &mut HashMap<i64, Mat4>,
    depth: usize,
) -> Mat4 {
    if let Some(world) = cache.get(&id) {
        return *world;
    }
    if depth > 64 {
        return identity();
    }
    let local = models.get(&id).map(Model::local).unwrap_or_else(identity);
    let world = match parents.get(&id).copied() {
        Some(parent) if parent != 0 && models.contains_key(&parent) => mul(
            &model_world(parent, models, parents, cache, depth + 1),
            &local,
        ),
        _ => local,
    };
    cache.insert(id, world);
    world
}

fn parse_geometry(node: &FbxNode) -> Result<Option<Geometry>, ConvertError> {
    let vertices = node
        .child("Vertices")
        .map(FbxNode::array)
        .unwrap_or_default();
    let positions: Vec<Vec3> = vertices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|chunk| [chunk[0] as f32, chunk[1] as f32, chunk[2] as f32])
        .collect();
    if positions.is_empty() {
        return Ok(None);
    }
    let polygon_indices = node
        .child("PolygonVertexIndex")
        .map(FbxNode::int_array)
        .unwrap_or_default();
    let mut indices = Vec::new();
    let mut polygon = Vec::new();
    for raw in polygon_indices {
        let (index, closes) = if raw < 0 {
            (-raw - 1, true)
        } else {
            (raw, false)
        };
        if index < 0 || index as usize >= positions.len() {
            return Err(ConvertError::Model(
                "the FBX contains a face that references a missing vertex".to_owned(),
            ));
        }
        polygon.push(index as u32);
        if closes {
            if polygon.len() >= 3 {
                for corner in 1..polygon.len() - 1 {
                    indices.push([polygon[0], polygon[corner], polygon[corner + 1]]);
                }
            }
            polygon.clear();
        }
    }
    Ok(Some(Geometry { positions, indices }))
}

fn parse_model(node: &FbxNode) -> Model {
    let mut model = Model {
        translation: [0.0; 3],
        rotation: [0.0; 3],
        scaling: [1.0; 3],
        pre_rotation: [0.0; 3],
        rotation_order: 0,
    };
    let Some(properties) = node.child("Properties70") else {
        return model;
    };
    for property in properties.children_named("P") {
        let Some(name) = property.prop_str(0) else {
            continue;
        };
        let vector = || -> Vec3 {
            [
                property.prop_float(4).unwrap_or(0.0) as f32,
                property.prop_float(5).unwrap_or(0.0) as f32,
                property.prop_float(6).unwrap_or(0.0) as f32,
            ]
        };
        match name {
            "Lcl Translation" => model.translation = vector(),
            "Lcl Rotation" => model.rotation = vector(),
            "Lcl Scaling" => {
                model.scaling = [
                    property.prop_float(4).unwrap_or(1.0) as f32,
                    property.prop_float(5).unwrap_or(1.0) as f32,
                    property.prop_float(6).unwrap_or(1.0) as f32,
                ];
            }
            "PreRotation" => model.pre_rotation = vector(),
            "RotationOrder" => {
                model.rotation_order = property.prop_int(4).unwrap_or(0) as i32;
            }
            _ => {}
        }
    }
    model
}

fn parse_ascii(input: &[u8]) -> Result<Vec<FbxNode>, ConvertError> {
    let mut parser = AsciiParser {
        bytes: input,
        position: 0,
    };
    parser.parse_nodes()
}

struct AsciiParser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl AsciiParser<'_> {
    fn parse_nodes(&mut self) -> Result<Vec<FbxNode>, ConvertError> {
        let mut nodes = Vec::new();
        loop {
            self.skip_whitespace();
            if self.position >= self.bytes.len() {
                break;
            }
            if self.bytes[self.position] == b'}' {
                self.position += 1;
                continue;
            }
            nodes.push(self.parse_node()?);
        }
        Ok(nodes)
    }

    fn skip_inline(&mut self) {
        while self.position < self.bytes.len() {
            match self.bytes[self.position] {
                b' ' | b'\t' => self.position += 1,
                b';' => {
                    while self.position < self.bytes.len() && self.bytes[self.position] != b'\n' {
                        self.position += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn skip_whitespace(&mut self) {
        while self.position < self.bytes.len() {
            match self.bytes[self.position] {
                b' ' | b'\t' | b'\r' | b'\n' => self.position += 1,
                b';' => {
                    while self.position < self.bytes.len() && self.bytes[self.position] != b'\n' {
                        self.position += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn parse_node(&mut self) -> Result<FbxNode, ConvertError> {
        self.skip_whitespace();
        let start = self.position;
        while self.position < self.bytes.len()
            && self.bytes[self.position] != b':'
            && self.bytes[self.position] != b'\n'
            && self.bytes[self.position] != b'{'
        {
            self.position += 1;
        }
        if self.position >= self.bytes.len() || self.bytes[self.position] != b':' {
            return Err(ConvertError::Model(
                "could not parse the ASCII FBX node name".to_owned(),
            ));
        }
        let name = String::from_utf8_lossy(&self.bytes[start..self.position])
            .trim()
            .to_owned();
        self.position += 1;
        let mut node = FbxNode {
            name,
            props: Vec::new(),
            children: Vec::new(),
        };
        loop {
            self.skip_inline();
            if self.position >= self.bytes.len() {
                break;
            }
            match self.bytes[self.position] {
                b'\r' | b'\n' => {
                    self.skip_whitespace();
                    if self.position < self.bytes.len() && self.bytes[self.position] == b'{' {
                        self.position += 1;
                        self.parse_children(&mut node.children)?;
                    }
                    return Ok(node);
                }
                b'{' => {
                    self.position += 1;
                    self.parse_children(&mut node.children)?;
                    return Ok(node);
                }
                b'}' => break,
                b',' => {
                    self.position += 1;
                    self.skip_whitespace();
                }
                b'"' => {
                    node.props.push(FbxProp::String(self.parse_string()?));
                }
                b'*' => {
                    self.position += 1;
                    let token = self.read_token();
                    if let Ok(value) = token.parse::<i64>() {
                        node.props.push(FbxProp::Int(value));
                    }
                }
                _ => {
                    let token = self.read_token();
                    if token.is_empty() {
                        self.position += 1;
                        continue;
                    }
                    if let Ok(value) = token.parse::<i64>() {
                        node.props.push(FbxProp::Int(value));
                    } else if let Ok(value) = token.parse::<f64>() {
                        node.props.push(FbxProp::Float(value));
                    } else {
                        node.props.push(FbxProp::String(token));
                    }
                }
            }
        }
        Ok(node)
    }

    fn parse_children(&mut self, children: &mut Vec<FbxNode>) -> Result<(), ConvertError> {
        loop {
            self.skip_whitespace();
            if self.position >= self.bytes.len() {
                break;
            }
            if self.bytes[self.position] == b'}' {
                self.position += 1;
                break;
            }
            children.push(self.parse_node()?);
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, ConvertError> {
        self.position += 1;
        let mut bytes = Vec::new();
        while self.position < self.bytes.len() {
            let byte = self.bytes[self.position];
            self.position += 1;
            if byte == b'"' {
                return Ok(String::from_utf8_lossy(&bytes).into_owned());
            }
            if byte == b'\\' && self.position < self.bytes.len() {
                let escaped = self.bytes[self.position];
                self.position += 1;
                bytes.push(match escaped {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    other => other,
                });
            } else {
                bytes.push(byte);
            }
        }
        Err(ConvertError::Model(
            "the ASCII FBX has an unterminated string".to_owned(),
        ))
    }

    fn read_token(&mut self) -> String {
        let start = self.position;
        while self.position < self.bytes.len() {
            match self.bytes[self.position] {
                b',' | b'{' | b'}' | b'\r' | b'\n' | b' ' | b'\t' => break,
                _ => self.position += 1,
            }
        }
        String::from_utf8_lossy(&self.bytes[start..self.position]).into_owned()
    }
}

fn parse_binary(input: &[u8]) -> Result<Vec<FbxNode>, ConvertError> {
    if input.len() < 27 {
        return Err(ConvertError::Model(
            "the binary FBX header is truncated".to_owned(),
        ));
    }
    let version = u32::from_le_bytes([input[23], input[24], input[25], input[26]]);
    let mut parser = BinaryParser {
        bytes: input,
        position: 27,
        version,
    };
    let mut nodes = Vec::new();
    while parser.position < parser.bytes.len() {
        match parser.parse_node()? {
            Some(node) => nodes.push(node),
            None => break,
        }
    }
    Ok(nodes)
}

struct BinaryParser<'a> {
    bytes: &'a [u8],
    position: usize,
    version: u32,
}

impl BinaryParser<'_> {
    fn read_bytes(&mut self, length: usize) -> Result<&[u8], ConvertError> {
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| ConvertError::Model("the binary FBX is truncated".to_owned()))?;
        let bytes = &self.bytes[self.position..end];
        self.position = end;
        Ok(bytes)
    }

    fn read_u8(&mut self) -> Result<u8, ConvertError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, ConvertError> {
        let bytes = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, ConvertError> {
        let bytes = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, ConvertError> {
        let bytes = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn read_i16(&mut self) -> Result<i16, ConvertError> {
        Ok(self.read_u16()? as i16)
    }

    fn read_i32(&mut self) -> Result<i32, ConvertError> {
        Ok(self.read_u32()? as i32)
    }

    fn read_i64(&mut self) -> Result<i64, ConvertError> {
        Ok(self.read_u64()? as i64)
    }

    fn read_f32(&mut self) -> Result<f32, ConvertError> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    fn read_f64(&mut self) -> Result<f64, ConvertError> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    fn parse_node(&mut self) -> Result<Option<FbxNode>, ConvertError> {
        if self.position + 13 > self.bytes.len() {
            return Ok(None);
        }
        let (end_offset, num_props, prop_length) = if self.version >= 7500 {
            (
                self.read_u64()? as usize,
                self.read_u64()? as usize,
                self.read_u64()? as usize,
            )
        } else {
            (
                self.read_u32()? as usize,
                self.read_u32()? as usize,
                self.read_u32()? as usize,
            )
        };
        let name_length = self.read_u8()? as usize;
        if end_offset == 0 {
            return Ok(None);
        }
        let name = String::from_utf8_lossy(self.read_bytes(name_length)?).into_owned();
        let props_end = self
            .position
            .checked_add(prop_length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| {
                ConvertError::Model("the binary FBX property list is truncated".to_owned())
            })?;
        let mut props = Vec::with_capacity(num_props.min(1024));
        for _ in 0..num_props {
            props.push(self.parse_property()?);
        }
        self.position = props_end;
        let mut children = Vec::new();
        while self.position < end_offset && self.position < self.bytes.len() {
            match self.parse_node()? {
                Some(child) => children.push(child),
                None => break,
            }
        }
        if self.position < end_offset && end_offset <= self.bytes.len() {
            self.position = end_offset;
        }
        Ok(Some(FbxNode {
            name,
            props,
            children,
        }))
    }

    fn parse_property(&mut self) -> Result<FbxProp, ConvertError> {
        let kind = self.read_u8()?;
        match kind {
            b'Y' => Ok(FbxProp::Int(self.read_i16()? as i64)),
            b'C' => Ok(FbxProp::Int(self.read_u8()? as i64)),
            b'I' => Ok(FbxProp::Int(self.read_i32()? as i64)),
            b'F' => Ok(FbxProp::Float(self.read_f32()? as f64)),
            b'D' => Ok(FbxProp::Float(self.read_f64()?)),
            b'L' => Ok(FbxProp::Int(self.read_i64()?)),
            b'S' => {
                let length = self.read_u32()? as usize;
                let bytes = self.read_bytes(length)?;
                Ok(FbxProp::String(String::from_utf8_lossy(bytes).into_owned()))
            }
            b'R' => {
                let length = self.read_u32()? as usize;
                self.read_bytes(length)?;
                Ok(FbxProp::Raw)
            }
            b'f' | b'd' | b'l' | b'i' | b'b' => {
                let count = self.read_u32()? as usize;
                let encoding = self.read_u32()?;
                let compressed_length = self.read_u32()? as usize;
                let stored = self.read_bytes(compressed_length)?;
                let element_size = match kind {
                    b'f' => 4,
                    b'd' | b'l' => 8,
                    b'i' => 4,
                    b'b' => 1,
                    _ => unreachable!(),
                };
                let expected = count
                    .checked_mul(element_size)
                    .filter(|length| *length <= 512 * 1024 * 1024)
                    .ok_or_else(|| {
                        ConvertError::Model("the binary FBX array is too large".to_owned())
                    })?;
                let data = if encoding == 1 {
                    let mut decoder = ZlibDecoder::new(stored);
                    let mut decompressed = Vec::with_capacity(expected);
                    decoder.read_to_end(&mut decompressed).map_err(|error| {
                        ConvertError::Model(format!(
                            "could not decompress the binary FBX array: {error}"
                        ))
                    })?;
                    decompressed
                } else {
                    stored.to_vec()
                };
                if data.len() < expected {
                    return Err(ConvertError::Model(
                        "the binary FBX array is truncated".to_owned(),
                    ));
                }
                match kind {
                    b'f' => Ok(FbxProp::FloatArray(
                        data[..expected]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|chunk| f32::from_le_bytes(*chunk) as f64)
                            .collect(),
                    )),
                    b'd' => Ok(FbxProp::DoubleArray(
                        data[..expected]
                            .as_chunks::<8>()
                            .0
                            .iter()
                            .map(|chunk| f64::from_le_bytes(*chunk))
                            .collect(),
                    )),
                    b'l' => Ok(FbxProp::IntArray(
                        data[..expected]
                            .as_chunks::<8>()
                            .0
                            .iter()
                            .map(|chunk| i64::from_le_bytes(*chunk))
                            .collect(),
                    )),
                    b'i' => Ok(FbxProp::IntArray(
                        data[..expected]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|chunk| i32::from_le_bytes(*chunk) as i64)
                            .collect(),
                    )),
                    b'b' => Ok(FbxProp::BoolArray),
                    _ => unreachable!(),
                }
            }
            other => Err(ConvertError::Model(format!(
                "the binary FBX uses an unknown property type {other:#x}"
            ))),
        }
    }
}

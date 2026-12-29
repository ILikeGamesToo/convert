// SPDX-License-Identifier: GPL-2.0-or-later

//! Celaria map formats: editable maps (`.ecmap`), finalized maps (`.cmap`)
//! and Wavefront OBJ export of an editable map's blocks.
//!
//! The binary layout is the one `celaria-formats` reads and writes, which the
//! website's `celariaMap` handler uses. ECMAP is parsed and serialized, CMAP is
//! parsed and converted to ECMAP, and an ECMAP's blocks become OBJ geometry.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::models::{write_obj, Mesh as ModelMesh};
use crate::options::ConversionOptions;
use crate::shared::output_name;

const ECMAP_MAGIC: &[u8; 11] = b"celaria_edi";
const CMAP_MAGIC: &[u8; 11] = b"celaria_map";

const BLOCK_PLAIN: u8 = 0;
const BLOCK_GOAL: u8 = 1;
const BLOCK_CHECKPOINT: u8 = 5;

fn celaria_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "celaria",
        message: message.into(),
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], ConvertError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| celaria_error("the map file overflows"))?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| celaria_error("the map file is truncated"))?;
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, ConvertError> {
        Ok(self.take(1)?[0])
    }

    fn i8(&mut self) -> Result<i8, ConvertError> {
        Ok(self.u8()? as i8)
    }

    fn u32(&mut self) -> Result<u32, ConvertError> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn i32(&mut self) -> Result<i32, ConvertError> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn f32(&mut self) -> Result<f32, ConvertError> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn f64(&mut self) -> Result<f64, ConvertError> {
        Ok(f64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn vector3_f64(&mut self) -> Result<[f64; 3], ConvertError> {
        Ok([self.f64()?, self.f64()?, self.f64()?])
    }

    fn vector3_scaled_i32(&mut self) -> Result<[f64; 3], ConvertError> {
        Ok([
            f64::from(self.i32()?) / 10.0,
            f64::from(self.i32()?) / 10.0,
            f64::from(self.u32()?) / 10.0,
        ])
    }

    fn vector3_scaled_u32(&mut self) -> Result<[f64; 3], ConvertError> {
        Ok([
            f64::from(self.u32()?) / 10.0,
            f64::from(self.u32()?) / 10.0,
            f64::from(self.u32()?) / 10.0,
        ])
    }

    fn string(&mut self) -> Result<String, ConvertError> {
        let length = self.u8()? as usize;
        let bytes = self.take(length)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

#[derive(Clone)]
struct Instance {
    id: u8,
    block_type: u8,
    hologram_type: u8,
    position: [f64; 3],
    scale: [f64; 3],
    rotation: f32,
}

struct Map {
    version: u8,
    name: String,
    sun_horizontal: f32,
    sun_vertical: f32,
    camera_from: [f64; 3],
    camera_to: [f64; 3],
    instances: Vec<Instance>,
    checkpoint_order: Vec<usize>,
    medal_times: Vec<[u32; 4]>,
}

impl Map {
    fn new() -> Self {
        Self {
            version: 2,
            name: String::new(),
            sun_horizontal: 45.0,
            sun_vertical: 55.0,
            camera_from: [0.0; 3],
            camera_to: [0.0; 3],
            instances: Vec::new(),
            checkpoint_order: Vec::new(),
            medal_times: Vec::new(),
        }
    }

    fn parse(input: &[u8], editable: bool) -> Result<Self, ConvertError> {
        let mut reader = Reader::new(input);
        let magic = reader.take(11)?;
        let expected = if editable { ECMAP_MAGIC } else { CMAP_MAGIC };
        if magic != expected {
            return Err(celaria_error("Magic mismatch."));
        }
        let mut map = Self::new();
        map.version = reader.u8()?;
        map.name = reader.string()?;
        if editable {
            reader.u8()?;
            reader.u8()?;
        } else {
            if map.version == 0 {
                reader.u8()?;
            }
            reader.u8()?; // mode
            let checkpoint_count = reader.i8()?;
            if checkpoint_count < 0 {
                return Err(celaria_error("the checkpoint count is negative"));
            }
            for _ in 0..checkpoint_count {
                map.medal_times
                    .push([reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?]);
            }
        }
        map.sun_horizontal = reader.f32()?;
        map.sun_vertical = reader.f32()?;
        map.camera_from = reader.vector3_f64()?;
        map.camera_to = reader.vector3_f64()?;
        let instance_count = reader.u32()? as usize;
        let mut checkpoints: Vec<(u32, usize)> = Vec::new();
        for _ in 0..instance_count {
            let id = reader.u8()?;
            let instance = match id {
                0 => {
                    let block_type = reader.u8()?;
                    if map.version == 0 {
                        reader.u8()?;
                    }
                    let (position, scale) = if map.version <= 1 {
                        (reader.vector3_scaled_i32()?, reader.vector3_scaled_u32()?)
                    } else {
                        (reader.vector3_f64()?, reader.vector3_f64()?)
                    };
                    let rotation = reader.f32()?;
                    let priority = if block_type == BLOCK_CHECKPOINT {
                        Some(u32::from(reader.u8()?))
                    } else if block_type == BLOCK_GOAL {
                        Some(u32::MAX)
                    } else {
                        None
                    };
                    if let Some(priority) = priority {
                        checkpoints.push((priority, map.instances.len()));
                    }
                    Instance {
                        id,
                        block_type,
                        hologram_type: 0,
                        position,
                        scale,
                        rotation,
                    }
                }
                1 => {
                    let position = if map.version <= 1 {
                        [
                            f64::from(reader.i32()?) / 10.0,
                            f64::from(reader.i32()?) / 10.0,
                            if map.version == 0 {
                                f64::from(reader.i32()?) / 10.0
                            } else {
                                f64::from(reader.u32()?) / 10.0
                            },
                        ]
                    } else {
                        reader.vector3_f64()?
                    };
                    Instance {
                        id,
                        block_type: 0,
                        hologram_type: 0,
                        position,
                        scale: [0.0; 3],
                        rotation: 0.0,
                    }
                }
                2 => {
                    reader.u8()?;
                    let position = if map.version <= 1 {
                        [
                            f64::from(reader.i32()?) / 10.0,
                            f64::from(reader.i32()?) / 10.0,
                            if map.version == 0 {
                                f64::from(reader.i32()?) / 10.0
                            } else {
                                f64::from(reader.u32()?) / 10.0
                            },
                        ]
                    } else {
                        reader.vector3_f64()?
                    };
                    let rotation = reader.f32()?;
                    Instance {
                        id,
                        block_type: 0,
                        hologram_type: 0,
                        position,
                        scale: [0.0; 3],
                        rotation,
                    }
                }
                3 | 4 => {
                    reader.u8()?;
                    let (position, scale) = if editable && map.version == 3 {
                        let position = reader.vector3_scaled_i32()?;
                        let scale = if id == 3 {
                            [
                                f64::from(reader.u32()?) / 10.0,
                                0.0,
                                f64::from(reader.u32()?) / 10.0,
                            ]
                        } else {
                            [
                                f64::from(reader.u32()?) / 10.0,
                                f64::from(reader.u32()?) / 10.0,
                                0.0,
                            ]
                        };
                        (position, scale)
                    } else {
                        let position = reader.vector3_f64()?;
                        let scale = if id == 3 {
                            [reader.f64()?, 0.0, reader.f64()?]
                        } else {
                            [reader.f64()?, reader.f64()?, 0.0]
                        };
                        (position, scale)
                    };
                    let rotation = reader.f32()?;
                    Instance {
                        id,
                        block_type: 0,
                        hologram_type: 0,
                        position,
                        scale,
                        rotation,
                    }
                }
                128 => {
                    let hologram_type = reader.u8()?;
                    let (position, scale) = if map.version <= 1 {
                        (
                            [
                                f64::from(reader.i32()?),
                                f64::from(reader.i32()?),
                                f64::from(reader.u32()?),
                            ],
                            [
                                f64::from(reader.u32()?),
                                f64::from(reader.u32()?),
                                f64::from(reader.u32()?),
                            ],
                        )
                    } else {
                        (reader.vector3_f64()?, reader.vector3_f64()?)
                    };
                    let rotation = reader.f32()?;
                    Instance {
                        id,
                        block_type: 0,
                        hologram_type,
                        position,
                        scale,
                        rotation,
                    }
                }
                other => {
                    return Err(celaria_error(format!("Unknown instance type {other}.")));
                }
            };
            map.instances.push(instance);
        }
        checkpoints.sort_by_key(|(priority, _)| *priority);
        map.checkpoint_order = checkpoints.iter().map(|(_, index)| *index).collect();
        if !editable && checkpoints.len() > map.medal_times.len() {
            return Err(celaria_error(
                "Missing Block#medalTimes on checkpoint/goal.",
            ));
        }
        Ok(map)
    }

    fn suitable_version(&self) -> u8 {
        if self
            .instances
            .iter()
            .any(|instance| instance.id == 3 || instance.id == 4)
        {
            4
        } else {
            2
        }
    }

    fn serialize_editable(&self, version: u8) -> Result<Vec<u8>, ConvertError> {
        let mut output = Vec::new();
        output.extend_from_slice(ECMAP_MAGIC);
        output.push(version);
        let name = self.name.as_bytes();
        if name.len() > 255 {
            return Err(celaria_error("New name is longer than 255 bytes."));
        }
        output.push(name.len() as u8);
        output.extend_from_slice(name);
        output.push(0);
        output.push(1);
        output.extend_from_slice(&self.sun_horizontal.to_le_bytes());
        output.extend_from_slice(&self.sun_vertical.to_le_bytes());
        for value in self.camera_from {
            output.extend_from_slice(&value.to_le_bytes());
        }
        for value in self.camera_to {
            output.extend_from_slice(&value.to_le_bytes());
        }
        output.extend_from_slice(&(self.instances.len() as u32).to_le_bytes());
        let checkpoint_set: std::collections::HashSet<usize> =
            self.checkpoint_order.iter().copied().collect();
        for (index, instance) in self.instances.iter().enumerate() {
            if instance.id == 0 && checkpoint_set.contains(&index) {
                continue;
            }
            write_instance(&mut output, instance, version, false, 0)?;
        }
        for (order, index) in self.checkpoint_order.iter().enumerate() {
            let instance = &self.instances[*index];
            let is_last = order + 1 == self.checkpoint_order.len();
            let block_type = if is_last {
                BLOCK_GOAL
            } else {
                BLOCK_CHECKPOINT
            };
            let mut checkpoint = instance.clone();
            checkpoint.block_type = block_type;
            write_instance(&mut output, &checkpoint, version, true, order as u8)?;
        }
        Ok(output)
    }
}

fn write_instance(
    output: &mut Vec<u8>,
    instance: &Instance,
    version: u8,
    checkpoint: bool,
    checkpoint_id: u8,
) -> Result<(), ConvertError> {
    output.push(instance.id);
    match instance.id {
        0 => {
            let block_type = if checkpoint {
                instance.block_type
            } else if instance.block_type == BLOCK_CHECKPOINT || instance.block_type == BLOCK_GOAL {
                BLOCK_PLAIN
            } else {
                instance.block_type
            };
            output.push(block_type);
            if version == 0 {
                output.push(0);
            }
            if version <= 1 {
                output.extend_from_slice(&((instance.position[0] * 10.0) as i32).to_le_bytes());
                output.extend_from_slice(&((instance.position[1] * 10.0) as i32).to_le_bytes());
                output.extend_from_slice(&((instance.position[2] * 10.0) as u32).to_le_bytes());
                output.extend_from_slice(&((instance.scale[0] * 10.0) as u32).to_le_bytes());
                output.extend_from_slice(&((instance.scale[1] * 10.0) as u32).to_le_bytes());
                output.extend_from_slice(&((instance.scale[2] * 10.0) as u32).to_le_bytes());
            } else {
                for value in instance.position {
                    output.extend_from_slice(&value.to_le_bytes());
                }
                for value in instance.scale {
                    output.extend_from_slice(&value.to_le_bytes());
                }
            }
            output.extend_from_slice(&instance.rotation.to_le_bytes());
            if block_type == BLOCK_CHECKPOINT {
                output.push(checkpoint_id);
            }
        }
        1 => {
            if version <= 1 {
                output.extend_from_slice(&((instance.position[0] * 10.0) as i32).to_le_bytes());
                output.extend_from_slice(&((instance.position[1] * 10.0) as i32).to_le_bytes());
                if version == 0 {
                    output.extend_from_slice(&((instance.position[2] * 10.0) as i32).to_le_bytes());
                } else {
                    output.extend_from_slice(&((instance.position[2] * 10.0) as u32).to_le_bytes());
                }
            } else {
                for value in instance.position {
                    output.extend_from_slice(&value.to_le_bytes());
                }
            }
        }
        2 => {
            output.push(0);
            if version <= 1 {
                output.extend_from_slice(&((instance.position[0] * 10.0) as i32).to_le_bytes());
                output.extend_from_slice(&((instance.position[1] * 10.0) as i32).to_le_bytes());
                if version == 0 {
                    output.extend_from_slice(&((instance.position[2] * 10.0) as i32).to_le_bytes());
                } else {
                    output.extend_from_slice(&((instance.position[2] * 10.0) as u32).to_le_bytes());
                }
            } else {
                for value in instance.position {
                    output.extend_from_slice(&value.to_le_bytes());
                }
            }
            output.extend_from_slice(&instance.rotation.to_le_bytes());
        }
        3 | 4 => {
            output.push(0);
            if version == 3 {
                output.extend_from_slice(&((instance.position[0] * 10.0) as i32).to_le_bytes());
                output.extend_from_slice(&((instance.position[1] * 10.0) as i32).to_le_bytes());
                output.extend_from_slice(&((instance.position[2] * 10.0) as u32).to_le_bytes());
                output.extend_from_slice(&((instance.scale[0] * 10.0) as u32).to_le_bytes());
                if instance.id == 3 {
                    output.extend_from_slice(&((instance.scale[2] * 10.0) as u32).to_le_bytes());
                } else {
                    output.extend_from_slice(&((instance.scale[1] * 10.0) as u32).to_le_bytes());
                }
            } else {
                for value in instance.position {
                    output.extend_from_slice(&value.to_le_bytes());
                }
                output.extend_from_slice(&instance.scale[0].to_le_bytes());
                if instance.id == 3 {
                    output.extend_from_slice(&instance.scale[2].to_le_bytes());
                } else {
                    output.extend_from_slice(&instance.scale[1].to_le_bytes());
                }
            }
            output.extend_from_slice(&instance.rotation.to_le_bytes());
        }
        128 => {
            output.push(instance.hologram_type);
            if version <= 1 {
                output.extend_from_slice(&(instance.position[0] as i32).to_le_bytes());
                output.extend_from_slice(&(instance.position[1] as i32).to_le_bytes());
                output.extend_from_slice(&(instance.position[2] as u32).to_le_bytes());
                output.extend_from_slice(&(instance.scale[0] as u32).to_le_bytes());
                output.extend_from_slice(&(instance.scale[1] as u32).to_le_bytes());
                output.extend_from_slice(&(instance.scale[2] as u32).to_le_bytes());
            } else {
                for value in instance.position {
                    output.extend_from_slice(&value.to_le_bytes());
                }
                for value in instance.scale {
                    output.extend_from_slice(&value.to_le_bytes());
                }
            }
            output.extend_from_slice(&instance.rotation.to_le_bytes());
        }
        other => {
            return Err(celaria_error(format!(
                "Instance type {other} unsupported on version {version}."
            )));
        }
    }
    Ok(())
}

const DIRECTIONS: [[[f64; 3]; 6]; 6] = [
    [
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
    ],
    [
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 1.0],
    ],
    [
        [1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
    ],
    [
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
        [0.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
    ],
    [
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 1.0, 1.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 1.0],
    ],
    [
        [1.0, 0.0, 1.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [1.0, 1.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 0.0],
    ],
];

fn map_to_obj(map: &Map) -> String {
    let mut mesh = ModelMesh::default();
    for instance in &map.instances {
        if instance.id != 0 {
            continue;
        }
        let radians = -f64::from(instance.rotation) / 57.295_779_5;
        let (sin, cos) = radians.sin_cos();
        for face in &DIRECTIONS {
            for triangle in face.chunks(3) {
                let base = mesh.positions.len() as u32;
                for vertex in triangle {
                    let scaled = [
                        (vertex[0] - 0.5) * instance.scale[0],
                        (vertex[1] - 0.5) * instance.scale[1],
                        (vertex[2] - 0.5) * instance.scale[2],
                    ];
                    let rotated = [
                        scaled[0] * cos - scaled[1] * sin,
                        scaled[0] * sin + scaled[1] * cos,
                        scaled[2],
                    ];
                    mesh.positions.push([
                        (rotated[0] + instance.position[0]) as f32,
                        (rotated[1] + instance.position[1]) as f32,
                        (rotated[2] + instance.position[2]) as f32,
                    ]);
                }
                mesh.indices.push([base, base + 1, base + 2]);
            }
        }
    }
    String::from_utf8_lossy(&write_obj(&mesh)).into_owned()
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "ecmap" && target == OutputFormat::Ecmap {
        let map = Map::parse(input, true)?;
        let version = map.suitable_version();
        let bytes = map.serialize_editable(version)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "cmap" && target == OutputFormat::Ecmap {
        let map = Map::parse(input, false)?;
        let version = map.suitable_version();
        let bytes = map.serialize_editable(version)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "ecmap" && target == OutputFormat::Obj {
        let map = Map::parse(input, true)?;
        let obj = map_to_obj(&map);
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

    fn sample_map() -> Map {
        let mut map = Map::new();
        map.name = "test".to_owned();
        map.instances.push(Instance {
            id: 0,
            block_type: BLOCK_PLAIN,
            hologram_type: 0,
            position: [1.0, 2.0, 3.0],
            scale: [2.0, 2.0, 2.0],
            rotation: 0.0,
        });
        map.instances.push(Instance {
            id: 0,
            block_type: BLOCK_CHECKPOINT,
            hologram_type: 0,
            position: [4.0, 5.0, 6.0],
            scale: [1.0, 1.0, 1.0],
            rotation: 45.0,
        });
        map.instances.push(Instance {
            id: 1,
            block_type: 0,
            hologram_type: 0,
            position: [7.0, 8.0, 9.0],
            scale: [0.0; 3],
            rotation: 0.0,
        });
        map.checkpoint_order = vec![1];
        map
    }

    #[test]
    fn ecmap_round_trips() {
        let map = sample_map();
        let bytes = map.serialize_editable(2).unwrap();
        let parsed = Map::parse(&bytes, true).unwrap();
        assert_eq!(parsed.name, "test");
        assert_eq!(parsed.instances.len(), 3);
        assert_eq!(parsed.instances[0].position, [1.0, 2.0, 3.0]);
        assert_eq!(parsed.instances[2].block_type, BLOCK_GOAL);
        assert_eq!(parsed.checkpoint_order, vec![2]);
        let again = parsed.serialize_editable(2).unwrap();
        assert_eq!(bytes, again);
    }

    #[test]
    fn ecmap_exports_obj_geometry() {
        let map = sample_map();
        let bytes = map.serialize_editable(2).unwrap();
        let obj = map_to_obj(&Map::parse(&bytes, true).unwrap());
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("v ")).count(),
            72
        );
        assert_eq!(
            obj.lines().filter(|line| line.starts_with("f ")).count(),
            24
        );
    }

    #[test]
    fn cmap_converts_to_ecmap() {
        let mut cmap = Vec::new();
        cmap.extend_from_slice(CMAP_MAGIC);
        cmap.push(2);
        cmap.push(4);
        cmap.extend_from_slice(b"test");
        cmap.push(1); // mode
        cmap.push(1); // checkpoint count
        for value in [100u32, 200, 300, 400] {
            cmap.extend_from_slice(&value.to_le_bytes());
        }
        cmap.extend_from_slice(&45.0f32.to_le_bytes());
        cmap.extend_from_slice(&55.0f32.to_le_bytes());
        for value in [0.0f64; 6] {
            cmap.extend_from_slice(&value.to_le_bytes());
        }
        cmap.extend_from_slice(&1u32.to_le_bytes());
        cmap.push(0); // block
        cmap.push(BLOCK_CHECKPOINT);
        for value in [1.0f64, 2.0, 3.0, 1.0, 1.0, 1.0] {
            cmap.extend_from_slice(&value.to_le_bytes());
        }
        cmap.extend_from_slice(&0.0f32.to_le_bytes());
        cmap.push(0); // priority
        let files = try_convert(
            "map.cmap",
            &cmap,
            "cmap",
            OutputFormat::Ecmap,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        let parsed = Map::parse(&files[0].bytes, true).unwrap();
        assert_eq!(parsed.name, "test");
        assert_eq!(parsed.instances.len(), 1);
        assert_eq!(parsed.instances[0].block_type, BLOCK_GOAL);
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Minecraft NBT, SNBT, schematic and map conversions.
//!
//! NBT is read and written with `fastnbt`; SNBT has a small parser and
//! writer here. The schematic conversions follow the website's `mcSchematic`
//! handler (Litematica to Sponge Schematic V2 and back), and the map
//! conversions follow `mcMap` (colour IDs to RGBA and back).

use crate::archive::{gunzip_bytes, gzip_bytes};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;
use fastnbt::{ByteArray, IntArray, LongArray, SerOpts, Value};
use std::collections::HashMap;

const NBT_ERROR: &str = "could not read or write the Minecraft NBT data";

fn nbt_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Nbt(message.into())
}

fn decompress_if_gzip(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    if input.starts_with(&[0x1f, 0x8b]) {
        gunzip_bytes(input)
    } else {
        Ok(input.to_vec())
    }
}

pub(crate) fn parse_nbt(input: &[u8]) -> Result<Value, ConvertError> {
    let bytes = decompress_if_gzip(input)?;
    fastnbt::from_bytes::<Value>(&bytes).map_err(|error| nbt_error(format!("{NBT_ERROR}: {error}")))
}

fn write_nbt(value: &Value, root_name: &str) -> Result<Vec<u8>, ConvertError> {
    fastnbt::to_bytes_with_opts(value, SerOpts::new().root_name(root_name))
        .map_err(|error| nbt_error(format!("{NBT_ERROR}: {error}")))
}

fn gzip_nbt(value: &Value, root_name: &str) -> Result<Vec<u8>, ConvertError> {
    let bytes = write_nbt(value, root_name)?;
    gzip_bytes(&bytes, None)
}

fn compound(value: &Value) -> Option<&HashMap<String, Value>> {
    match value {
        Value::Compound(map) => Some(map),
        _ => None,
    }
}

fn get_int(value: &Value) -> Option<i64> {
    match value {
        Value::Byte(v) => Some(i64::from(*v)),
        Value::Short(v) => Some(i64::from(*v)),
        Value::Int(v) => Some(i64::from(*v)),
        Value::Long(v) => Some(*v),
        _ => None,
    }
}

fn get_string(value: &Value) -> Option<&str> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn value_to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Byte(v) => serde_json::json!(*v),
        Value::Short(v) => serde_json::json!(*v),
        Value::Int(v) => serde_json::json!(*v),
        Value::Long(v) => serde_json::Value::String(v.to_string()),
        Value::Float(v) => serde_json::Number::from_f64(f64::from(*v))
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Value::Double(v) => serde_json::Number::from_f64(*v)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Value::String(text) => serde_json::Value::String(text.clone()),
        Value::ByteArray(array) => {
            serde_json::Value::Array(array.iter().map(|v| serde_json::json!(*v)).collect())
        }
        Value::IntArray(array) => {
            serde_json::Value::Array(array.iter().map(|v| serde_json::json!(*v)).collect())
        }
        Value::LongArray(array) => serde_json::Value::Array(
            array
                .iter()
                .map(|v| serde_json::Value::String(v.to_string()))
                .collect(),
        ),
        Value::List(list) => serde_json::Value::Array(list.iter().map(value_to_json).collect()),
        Value::Compound(map) => {
            let mut object = serde_json::Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                object.insert(key.clone(), value_to_json(&map[key]));
            }
            serde_json::Value::Object(object)
        }
    }
}

fn json_to_value(json: &serde_json::Value) -> Value {
    match json {
        serde_json::Value::Null => Value::String(String::new()),
        serde_json::Value::Bool(value) => Value::Byte(i8::from(*value)),
        serde_json::Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                if i32::try_from(value).is_ok() {
                    Value::Int(value as i32)
                } else {
                    Value::Long(value)
                }
            } else if let Some(value) = number.as_f64() {
                Value::Double(value)
            } else {
                Value::String(number.to_string())
            }
        }
        serde_json::Value::String(text) => Value::String(text.clone()),
        serde_json::Value::Array(items) => {
            let values: Vec<Value> = items.iter().map(json_to_value).collect();
            let homogeneous = values
                .first()
                .map(|first| {
                    values
                        .iter()
                        .all(|value| std::mem::discriminant(value) == std::mem::discriminant(first))
                })
                .unwrap_or(true);
            if homogeneous {
                Value::List(values)
            } else {
                Value::List(
                    values
                        .iter()
                        .map(|value| Value::String(snbt_value(value)))
                        .collect(),
                )
            }
        }
        serde_json::Value::Object(map) => {
            let mut compound = HashMap::new();
            for (key, value) in map {
                compound.insert(key.clone(), json_to_value(value));
            }
            Value::Compound(compound)
        }
    }
}

fn snbt_value(value: &Value) -> String {
    match value {
        Value::Byte(v) => format!("{v}b"),
        Value::Short(v) => format!("{v}s"),
        Value::Int(v) => format!("{v}"),
        Value::Long(v) => format!("{v}L"),
        Value::Float(v) => format!("{v}f"),
        Value::Double(v) => format!("{v}d"),
        Value::String(text) => snbt_quote(text),
        Value::ByteArray(array) => {
            let items: Vec<String> = array.iter().map(|v| format!("{v}b")).collect();
            format!("[B;{}]", items.join(","))
        }
        Value::IntArray(array) => {
            let items: Vec<String> = array.iter().map(|v| v.to_string()).collect();
            format!("[I;{}]", items.join(","))
        }
        Value::LongArray(array) => {
            let items: Vec<String> = array.iter().map(|v| format!("{v}L")).collect();
            format!("[L;{}]", items.join(","))
        }
        Value::List(list) => {
            let items: Vec<String> = list.iter().map(snbt_value).collect();
            format!("[{}]", items.join(","))
        }
        Value::Compound(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let items: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}:{}", snbt_key(key), snbt_value(&map[key])))
                .collect();
            format!("{{{}}}", items.join(","))
        }
    }
}

fn snbt_key(key: &str) -> String {
    if key.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | '+')
    }) && !key.is_empty()
    {
        key.to_owned()
    } else {
        snbt_quote(key)
    }
}

fn snbt_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

struct SnbtParser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> SnbtParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            position: 0,
        }
    }

    fn skip_whitespace(&mut self) {
        while self
            .bytes
            .get(self.position)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn parse_value(&mut self) -> Result<Value, ConvertError> {
        self.skip_whitespace();
        match self.peek() {
            Some(b'{') => self.parse_compound(),
            Some(b'[') => self.parse_list_or_array(),
            Some(b'"') | Some(b'\'') => self.parse_quoted_string().map(Value::String),
            Some(_) => self.parse_bare(),
            None => Err(nbt_error("unexpected end of SNBT input")),
        }
    }

    fn parse_compound(&mut self) -> Result<Value, ConvertError> {
        self.position += 1;
        let mut map = HashMap::new();
        loop {
            self.skip_whitespace();
            match self.peek() {
                Some(b'}') => {
                    self.position += 1;
                    return Ok(Value::Compound(map));
                }
                None => return Err(nbt_error("unterminated SNBT compound")),
                _ => {}
            }
            let key = match self.peek() {
                Some(b'"') | Some(b'\'') => self.parse_quoted_string()?,
                _ => {
                    let start = self.position;
                    while let Some(byte) = self.peek() {
                        if byte == b':' || byte.is_ascii_whitespace() {
                            break;
                        }
                        self.position += 1;
                    }
                    String::from_utf8_lossy(&self.bytes[start..self.position]).into_owned()
                }
            };
            self.skip_whitespace();
            if self.peek() != Some(b':') {
                return Err(nbt_error("expected ':' in SNBT compound"));
            }
            self.position += 1;
            let value = self.parse_value()?;
            map.insert(key, value);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b'}') => {
                    self.position += 1;
                    return Ok(Value::Compound(map));
                }
                _ => return Err(nbt_error("expected ',' or '}' in SNBT compound")),
            }
        }
    }

    fn parse_list_or_array(&mut self) -> Result<Value, ConvertError> {
        self.position += 1;
        self.skip_whitespace();
        let array_kind = match (self.peek(), self.bytes.get(self.position + 1)) {
            (Some(b'B'), Some(b';')) => Some(b'B'),
            (Some(b'I'), Some(b';')) => Some(b'I'),
            (Some(b'L'), Some(b';')) => Some(b'L'),
            _ => None,
        };
        if let Some(kind) = array_kind {
            self.position += 2;
            let mut items = Vec::new();
            loop {
                self.skip_whitespace();
                if self.peek() == Some(b']') {
                    self.position += 1;
                    break;
                }
                let value = self.parse_value()?;
                items.push(value);
                self.skip_whitespace();
                match self.peek() {
                    Some(b',') => self.position += 1,
                    Some(b']') => {
                        self.position += 1;
                        break;
                    }
                    _ => return Err(nbt_error("expected ',' or ']' in SNBT array")),
                }
            }
            return match kind {
                b'B' => Ok(Value::ByteArray(ByteArray::new(
                    items
                        .iter()
                        .map(|value| get_int(value).unwrap_or(0) as i8)
                        .collect(),
                ))),
                b'I' => Ok(Value::IntArray(IntArray::new(
                    items
                        .iter()
                        .map(|value| get_int(value).unwrap_or(0) as i32)
                        .collect(),
                ))),
                _ => Ok(Value::LongArray(LongArray::new(
                    items
                        .iter()
                        .map(|value| get_int(value).unwrap_or(0))
                        .collect(),
                ))),
            };
        }
        let mut items = Vec::new();
        loop {
            self.skip_whitespace();
            if self.peek() == Some(b']') {
                self.position += 1;
                return Ok(Value::List(items));
            }
            if self.peek().is_none() {
                return Err(nbt_error("unterminated SNBT list"));
            }
            items.push(self.parse_value()?);
            self.skip_whitespace();
            match self.peek() {
                Some(b',') => self.position += 1,
                Some(b']') => {
                    self.position += 1;
                    return Ok(Value::List(items));
                }
                _ => return Err(nbt_error("expected ',' or ']' in SNBT list")),
            }
        }
    }

    fn parse_quoted_string(&mut self) -> Result<String, ConvertError> {
        let quote = self.peek().unwrap_or(b'"');
        self.position += 1;
        let mut out = String::new();
        while let Some(byte) = self.peek() {
            self.position += 1;
            if byte == quote {
                return Ok(out);
            }
            if byte == b'\\' {
                let escaped = self
                    .peek()
                    .ok_or_else(|| nbt_error("unterminated SNBT escape"))?;
                self.position += 1;
                out.push(match escaped {
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    other => other as char,
                });
            } else {
                out.push(byte as char);
            }
        }
        Err(nbt_error("unterminated SNBT string"))
    }

    fn parse_bare(&mut self) -> Result<Value, ConvertError> {
        let start = self.position;
        while let Some(byte) = self.peek() {
            if byte.is_ascii_whitespace() || matches!(byte, b',' | b']' | b'}' | b':') {
                break;
            }
            self.position += 1;
        }
        let token = String::from_utf8_lossy(&self.bytes[start..self.position]).into_owned();
        if token.eq_ignore_ascii_case("true") {
            return Ok(Value::Byte(1));
        }
        if token.eq_ignore_ascii_case("false") {
            return Ok(Value::Byte(0));
        }
        let (number, suffix) = match token.chars().last() {
            Some(character @ ('b' | 'B' | 's' | 'S' | 'l' | 'L' | 'f' | 'F' | 'd' | 'D')) => (
                &token[..token.len() - 1],
                Some(character.to_ascii_lowercase()),
            ),
            _ => (token.as_str(), None),
        };
        if let Ok(value) = number.parse::<i64>() {
            return Ok(match suffix {
                Some('b') => Value::Byte(value as i8),
                Some('s') => Value::Short(value as i16),
                Some('l') => Value::Long(value),
                Some('f') => Value::Float(value as f32),
                Some('d') => Value::Double(value as f64),
                _ if i32::try_from(value).is_ok() => Value::Int(value as i32),
                _ => Value::Long(value),
            });
        }
        if let Ok(value) = number.parse::<f64>() {
            return Ok(match suffix {
                Some('f') => Value::Float(value as f32),
                _ => Value::Double(value),
            });
        }
        Ok(Value::String(token))
    }
}

fn parse_snbt(text: &str) -> Result<Value, ConvertError> {
    let mut parser = SnbtParser::new(text);
    let value = parser.parse_value()?;
    parser.skip_whitespace();
    if parser.position != parser.bytes.len() {
        return Err(nbt_error("trailing characters after SNBT value"));
    }
    Ok(value)
}

fn litematic_to_schem(root: &Value) -> Result<Value, ConvertError> {
    let root_map = compound(root).ok_or_else(|| nbt_error("litematic root is not a compound"))?;
    let regions = root_map
        .get("Regions")
        .and_then(compound)
        .ok_or_else(|| nbt_error("invalid litematic file: missing Regions tag"))?;
    let mut region_names: Vec<&String> = regions.keys().collect();
    region_names.sort();
    let region_name = region_names
        .first()
        .ok_or_else(|| nbt_error("invalid litematic file: no regions defined"))?;
    let region =
        compound(&regions[*region_name]).ok_or_else(|| nbt_error("invalid litematic region"))?;
    let size = region
        .get("Size")
        .and_then(compound)
        .ok_or_else(|| nbt_error("invalid litematic region: missing Size"))?;
    let width = get_int(size.get("x").unwrap_or(&Value::Int(0)))
        .unwrap_or(0)
        .abs();
    let height = get_int(size.get("y").unwrap_or(&Value::Int(0)))
        .unwrap_or(0)
        .abs();
    let length = get_int(size.get("z").unwrap_or(&Value::Int(0)))
        .unwrap_or(0)
        .abs();
    let total_blocks = (width * height * length) as usize;
    let palette = match region.get("BlockStatePalette") {
        Some(Value::List(list)) => list.clone(),
        _ => Vec::new(),
    };
    let mut schem_palette = HashMap::new();
    for (index, entry) in palette.iter().enumerate() {
        let entry_map =
            compound(entry).ok_or_else(|| nbt_error("invalid litematic palette entry"))?;
        let mut name = entry_map
            .get("Name")
            .and_then(get_string)
            .unwrap_or("minecraft:air")
            .to_owned();
        if let Some(properties) = entry_map.get("Properties").and_then(compound) {
            let mut keys: Vec<&String> = properties.keys().collect();
            keys.sort();
            let props: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{key}={}",
                        properties.get(key).and_then(get_string).unwrap_or_default()
                    )
                })
                .collect();
            if !props.is_empty() {
                name.push_str(&format!("[{}]", props.join(",")));
            }
        }
        schem_palette.insert(name, Value::Int(index as i32));
    }
    let bits_per_block = palette_bits(palette.len());
    let block_states: Vec<i64> = match region.get("BlockStates") {
        Some(Value::LongArray(array)) => array.to_vec(),
        _ => Vec::new(),
    };
    let mut block_data = vec![0u32; total_blocks];
    if !block_states.is_empty() {
        let mask = (1u64 << bits_per_block) - 1;
        let mut block_index = 0usize;
        'outer: for _y in 0..height {
            for _z in 0..length {
                for _x in 0..width {
                    if block_index >= total_blocks {
                        break 'outer;
                    }
                    let bit_index = block_index as u64 * bits_per_block as u64;
                    let long_index = (bit_index / 64) as usize;
                    let bit_offset = bit_index % 64;
                    let mut value = if long_index < block_states.len() {
                        (block_states[long_index] as u64 >> bit_offset) & mask
                    } else {
                        0
                    };
                    if bit_offset + bits_per_block as u64 > 64
                        && long_index + 1 < block_states.len()
                    {
                        let remaining = bit_offset + bits_per_block as u64 - 64;
                        let next_mask = (1u64 << remaining) - 1;
                        let next_value = block_states[long_index + 1] as u64 & next_mask;
                        value |= next_value << (64 - bit_offset);
                    }
                    block_data[block_index] = value as u32;
                    block_index += 1;
                }
            }
        }
    }
    let mut varints = Vec::new();
    for value in block_data {
        let mut value = value;
        while value & !0x7f != 0 {
            varints.push(((value & 0x7f) | 0x80) as i8);
            value >>= 7;
        }
        varints.push(value as i8);
    }
    let metadata = root_map.get("Metadata").and_then(compound);
    let name = metadata
        .and_then(|map| map.get("Name"))
        .and_then(get_string)
        .unwrap_or("Converted Litematic");
    let author = metadata
        .and_then(|map| map.get("Author"))
        .and_then(get_string)
        .unwrap_or("Unknown");
    let mut metadata_out = HashMap::new();
    metadata_out.insert("Name".to_owned(), Value::String(name.to_owned()));
    metadata_out.insert("Author".to_owned(), Value::String(author.to_owned()));
    metadata_out.insert("Date".to_owned(), Value::Long(now_millis()));
    metadata_out.insert("RequiredMods".to_owned(), Value::List(Vec::new()));
    let data_version = root_map
        .get("MinecraftDataVersion")
        .and_then(get_int)
        .unwrap_or(2566) as i32;
    let mut result = HashMap::new();
    result.insert("Version".to_owned(), Value::Int(2));
    result.insert("DataVersion".to_owned(), Value::Int(data_version));
    result.insert("Metadata".to_owned(), Value::Compound(metadata_out));
    result.insert("Width".to_owned(), Value::Short(width as i16));
    result.insert("Height".to_owned(), Value::Short(height as i16));
    result.insert("Length".to_owned(), Value::Short(length as i16));
    result.insert("PaletteMax".to_owned(), Value::Int(palette.len() as i32));
    result.insert("Palette".to_owned(), Value::Compound(schem_palette));
    result.insert(
        "BlockData".to_owned(),
        Value::ByteArray(ByteArray::new(varints)),
    );
    result.insert(
        "BlockEntities".to_owned(),
        region
            .get("TileEntities")
            .cloned()
            .unwrap_or_else(|| Value::List(Vec::new())),
    );
    result.insert(
        "Entities".to_owned(),
        region
            .get("Entities")
            .cloned()
            .unwrap_or_else(|| Value::List(Vec::new())),
    );
    Ok(Value::Compound(result))
}

fn palette_bits(palette_size: usize) -> u32 {
    if palette_size <= 1 {
        return 2;
    }
    let mut bits = 2u32;
    while (1usize << bits) < palette_size {
        bits += 1;
    }
    bits
}

fn schem_to_litematic(root: &Value) -> Result<Value, ConvertError> {
    let root_map = compound(root).ok_or_else(|| nbt_error("schematic root is not a compound"))?;
    let width = root_map.get("Width").and_then(get_int).unwrap_or(0);
    let height = root_map.get("Height").and_then(get_int).unwrap_or(0);
    let length = root_map.get("Length").and_then(get_int).unwrap_or(0);
    if width <= 0 || height <= 0 || length <= 0 {
        return Err(nbt_error(
            "invalid schematic file: missing required size or block data tags",
        ));
    }
    let palette = root_map
        .get("Palette")
        .and_then(compound)
        .ok_or_else(|| nbt_error("invalid schematic file: missing Palette"))?;
    let block_data = match root_map.get("BlockData") {
        Some(Value::ByteArray(array)) => array.to_vec(),
        _ => return Err(nbt_error("invalid schematic file: missing BlockData")),
    };
    let max_id = palette.values().filter_map(get_int).max().unwrap_or(-1);
    let palette_size = (max_id + 1).max(0) as usize;
    let mut inverted: Vec<Option<String>> = vec![None; palette_size];
    for (name, id) in palette {
        if let Some(id) = get_int(id) {
            if id >= 0 && (id as usize) < inverted.len() {
                inverted[id as usize] = Some(name.clone());
            }
        }
    }
    let mut lite_palette = Vec::with_capacity(palette_size);
    for entry in inverted {
        let Some(raw_name) = entry else {
            let mut map = HashMap::new();
            map.insert("Name".to_owned(), Value::String("minecraft:air".to_owned()));
            lite_palette.push(Value::Compound(map));
            continue;
        };
        let mut map = HashMap::new();
        if let Some(bracket) = raw_name.find('[') {
            let name = &raw_name[..bracket];
            let props_string = raw_name
                .get(bracket + 1..raw_name.len().saturating_sub(1))
                .unwrap_or("");
            let mut props = HashMap::new();
            for pair in props_string.split(',') {
                if let Some((key, value)) = pair.split_once('=') {
                    props.insert(key.to_owned(), Value::String(value.to_owned()));
                }
            }
            map.insert("Name".to_owned(), Value::String(name.to_owned()));
            if !props.is_empty() {
                map.insert("Properties".to_owned(), Value::Compound(props));
            }
        } else {
            map.insert("Name".to_owned(), Value::String(raw_name));
        }
        lite_palette.push(Value::Compound(map));
    }
    let total_blocks = (width * height * length) as usize;
    let mut block_ids = vec![0u32; total_blocks];
    let bytes: Vec<u8> = block_data.iter().map(|value| *value as u8).collect();
    let mut byte_index = 0usize;
    for block_id in &mut block_ids {
        let mut value = 0u32;
        let mut varint_length = 0u32;
        loop {
            let current = *bytes
                .get(byte_index)
                .ok_or_else(|| nbt_error("schematic BlockData is truncated"))?;
            byte_index += 1;
            value |= u32::from(current & 127) << (varint_length * 7);
            varint_length += 1;
            if varint_length > 5 {
                return Err(nbt_error("schematic BlockData VarInt is too big"));
            }
            if current & 128 != 128 {
                break;
            }
        }
        *block_id = value;
    }
    let bits_per_block = palette_bits(palette_size);
    let longs_count = (total_blocks * bits_per_block as usize).div_ceil(64);
    let mut longs = vec![0i64; longs_count];
    for (block_index, block_id) in block_ids.iter().enumerate() {
        let block_id = u64::from(*block_id);
        let bit_index = block_index as u64 * u64::from(bits_per_block);
        let long_index = (bit_index / 64) as usize;
        let bit_offset = bit_index % 64;
        if long_index < longs.len() {
            longs[long_index] |= (block_id << bit_offset) as i64;
        }
        if bit_offset + u64::from(bits_per_block) > 64 && long_index + 1 < longs.len() {
            longs[long_index + 1] |= (block_id >> (64 - bit_offset)) as i64;
        }
    }
    let metadata = root_map.get("Metadata").and_then(compound);
    let author = metadata
        .and_then(|map| map.get("Author"))
        .and_then(get_string)
        .unwrap_or("Converted");
    let name = metadata
        .and_then(|map| map.get("Name"))
        .and_then(get_string)
        .unwrap_or("Converted Schematic");
    let now = now_millis();
    let mut lite_metadata = HashMap::new();
    lite_metadata.insert("Author".to_owned(), Value::String(author.to_owned()));
    lite_metadata.insert("Name".to_owned(), Value::String(name.to_owned()));
    lite_metadata.insert("Description".to_owned(), Value::String(String::new()));
    lite_metadata.insert("RegionCount".to_owned(), Value::Int(1));
    lite_metadata.insert("TimeCreated".to_owned(), Value::Long(now));
    lite_metadata.insert("TimeModified".to_owned(), Value::Long(now));
    lite_metadata.insert("TotalBlocks".to_owned(), Value::Int(total_blocks as i32));
    lite_metadata.insert("TotalVolume".to_owned(), Value::Int(total_blocks as i32));
    let mut position = HashMap::new();
    position.insert("x".to_owned(), Value::Int(0));
    position.insert("y".to_owned(), Value::Int(0));
    position.insert("z".to_owned(), Value::Int(0));
    let mut size = HashMap::new();
    size.insert("x".to_owned(), Value::Int(width as i32));
    size.insert("y".to_owned(), Value::Int(height as i32));
    size.insert("z".to_owned(), Value::Int(length as i32));
    let mut region = HashMap::new();
    region.insert("Position".to_owned(), Value::Compound(position));
    region.insert("Size".to_owned(), Value::Compound(size));
    region.insert("BlockStatePalette".to_owned(), Value::List(lite_palette));
    region.insert(
        "BlockStates".to_owned(),
        Value::LongArray(LongArray::new(longs)),
    );
    region.insert(
        "TileEntities".to_owned(),
        root_map
            .get("BlockEntities")
            .cloned()
            .unwrap_or_else(|| Value::List(Vec::new())),
    );
    region.insert(
        "Entities".to_owned(),
        root_map
            .get("Entities")
            .cloned()
            .unwrap_or_else(|| Value::List(Vec::new())),
    );
    region.insert("PendingBlockTicks".to_owned(), Value::List(Vec::new()));
    region.insert("PendingFluidTicks".to_owned(), Value::List(Vec::new()));
    let mut regions = HashMap::new();
    regions.insert("Converted".to_owned(), Value::Compound(region));
    let data_version = root_map
        .get("DataVersion")
        .and_then(get_int)
        .unwrap_or(2566) as i32;
    let mut result = HashMap::new();
    result.insert("MinecraftDataVersion".to_owned(), Value::Int(data_version));
    result.insert("Version".to_owned(), Value::Int(6));
    result.insert("Metadata".to_owned(), Value::Compound(lite_metadata));
    result.insert("Regions".to_owned(), Value::Compound(regions));
    Ok(Value::Compound(result))
}

fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

const BASE_COLOURS: [[u8; 4]; 62] = [
    [0, 0, 0, 0],
    [127, 178, 56, 255],
    [247, 233, 163, 255],
    [199, 199, 199, 255],
    [255, 0, 0, 255],
    [160, 160, 255, 255],
    [167, 167, 167, 255],
    [0, 124, 0, 255],
    [255, 255, 255, 255],
    [164, 168, 184, 255],
    [151, 109, 77, 255],
    [112, 112, 112, 255],
    [64, 64, 255, 255],
    [143, 119, 72, 255],
    [255, 252, 245, 255],
    [216, 127, 51, 255],
    [178, 76, 216, 255],
    [102, 153, 216, 255],
    [229, 229, 51, 255],
    [127, 204, 25, 255],
    [242, 127, 165, 255],
    [76, 76, 76, 255],
    [153, 153, 153, 255],
    [76, 127, 153, 255],
    [127, 63, 178, 255],
    [51, 76, 178, 255],
    [102, 76, 51, 255],
    [102, 127, 51, 255],
    [153, 51, 51, 255],
    [25, 25, 25, 255],
    [250, 238, 77, 255],
    [92, 219, 213, 255],
    [74, 128, 255, 255],
    [0, 217, 58, 255],
    [129, 86, 49, 255],
    [112, 2, 0, 255],
    [209, 177, 161, 255],
    [159, 82, 36, 255],
    [149, 87, 108, 255],
    [112, 108, 138, 255],
    [186, 133, 36, 255],
    [103, 117, 53, 255],
    [160, 77, 78, 255],
    [57, 41, 35, 255],
    [135, 107, 98, 255],
    [87, 92, 92, 255],
    [122, 73, 88, 255],
    [76, 62, 92, 255],
    [76, 50, 35, 255],
    [76, 82, 42, 255],
    [142, 60, 46, 255],
    [37, 22, 16, 255],
    [189, 48, 49, 255],
    [148, 63, 97, 255],
    [92, 25, 29, 255],
    [22, 126, 134, 255],
    [58, 142, 140, 255],
    [86, 44, 62, 255],
    [20, 180, 133, 255],
    [100, 100, 100, 255],
    [216, 175, 147, 255],
    [127, 167, 150, 255],
];

fn color_id_to_rgb(id: u8) -> Option<[u8; 3]> {
    let base_id = usize::from(id / 4);
    let shade_id = id % 4;
    let base = *BASE_COLOURS.get(base_id)?;
    let shade_mul = match shade_id {
        0 => 180u32,
        1 => 220,
        2 => 255,
        _ => 135,
    };
    Some([
        (u32::from(base[0]) * shade_mul / 255) as u8,
        (u32::from(base[1]) * shade_mul / 255) as u8,
        (u32::from(base[2]) * shade_mul / 255) as u8,
    ])
}

fn map_shades() -> Vec<[u8; 3]> {
    let mut shades = Vec::with_capacity(256);
    for base in BASE_COLOURS {
        for mul in [180u32, 220, 255, 135] {
            shades.push([
                (u32::from(base[0]) * mul / 255) as u8,
                (u32::from(base[1]) * mul / 255) as u8,
                (u32::from(base[2]) * mul / 255) as u8,
            ]);
        }
    }
    shades
}

fn rgba_to_colour_ids(pixels: &[u8]) -> Vec<u8> {
    let shades = map_shades();
    let opaque = &shades[4..];
    let mut ids = Vec::with_capacity(pixels.len() / 4);
    for pixel in pixels.as_chunks::<4>().0 {
        if pixel[3] < 128 {
            ids.push(0);
            continue;
        }
        let mut best_index = 0usize;
        let mut best_distance = f64::INFINITY;
        for (index, shade) in opaque.iter().enumerate() {
            let distance = (f64::from(shade[0]) - f64::from(pixel[0])).powi(2)
                + (f64::from(shade[1]) - f64::from(pixel[1])).powi(2)
                + (f64::from(shade[2]) - f64::from(pixel[2])).powi(2);
            if distance < best_distance {
                best_distance = distance;
                best_index = index;
            }
        }
        ids.push((best_index + 4) as u8);
    }
    ids
}

fn map_to_image(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let value = parse_nbt(input)?;
    let root = compound(&value).ok_or_else(|| nbt_error("map root is not a compound"))?;
    let data = root
        .get("data")
        .and_then(compound)
        .ok_or_else(|| nbt_error("map file has no data compound"))?;
    let width = data
        .get("width")
        .and_then(get_int)
        .unwrap_or(128)
        .clamp(1, 1024) as u32;
    let height = data
        .get("height")
        .and_then(get_int)
        .unwrap_or(128)
        .clamp(1, 1024) as u32;
    let colors: Vec<u8> = match data.get("colors") {
        Some(Value::ByteArray(array)) => array.iter().map(|value| *value as u8).collect(),
        _ => Vec::new(),
    };
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for index in 0..(width * height) as usize {
        let id = colors.get(index).copied().unwrap_or(0);
        let rgb = color_id_to_rgb(id).unwrap_or([255, 0, 255]);
        let alpha = if id < 4 { 0 } else { 255 };
        rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
    }
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| nbt_error("map pixel buffer has the wrong size"))?;
    Ok(image::DynamicImage::ImageRgba8(image))
}

fn image_to_map(image: &image::DynamicImage) -> Result<Vec<u8>, ConvertError> {
    let resized = image::imageops::resize(
        &image.to_rgba8(),
        128,
        128,
        image::imageops::FilterType::Triangle,
    );
    let ids = rgba_to_colour_ids(resized.as_raw());
    let mut data = HashMap::new();
    data.insert("scale".to_owned(), Value::Int(0));
    data.insert(
        "dimension".to_owned(),
        Value::String("minecraft:overworld".to_owned()),
    );
    data.insert("trackingPosition".to_owned(), Value::Int(0));
    data.insert("unlimitedTracking".to_owned(), Value::Int(0));
    data.insert("locked".to_owned(), Value::Int(1));
    data.insert("xCenter".to_owned(), Value::Int(0));
    data.insert("width".to_owned(), Value::Int(128));
    data.insert("height".to_owned(), Value::Int(128));
    data.insert("zCenter".to_owned(), Value::Int(0));
    data.insert(
        "colors".to_owned(),
        Value::ByteArray(ByteArray::new(
            ids.into_iter().map(|value| value as i8).collect(),
        )),
    );
    let mut root = HashMap::new();
    root.insert("data".to_owned(), Value::Compound(data));
    root.insert("DataVersion".to_owned(), Value::Int(4671));
    gzip_nbt(&Value::Compound(root), "")
}

fn output(input_name: &str, target: OutputFormat, bytes: Vec<u8>) -> Vec<ConvertedFile> {
    vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    let is_nbt_input = matches!(
        extension,
        "nbt" | "snbt" | "schematic" | "schem" | "litematic" | "dat"
    );
    let is_nbt_target = matches!(
        target,
        OutputFormat::Nbt
            | OutputFormat::Snbt
            | OutputFormat::Schematic
            | OutputFormat::Schem
            | OutputFormat::Litematic
            | OutputFormat::Mcmap
    );
    if !is_nbt_input && !is_nbt_target {
        return Ok(None);
    }
    if extension == "dat" {
        if target == OutputFormat::Mcmap {
            return Ok(Some(output(input_name, target, input.to_vec())));
        }
        if target.is_image_target() {
            let image = map_to_image(input)?;
            let bytes = crate::images::encode_image(image, target, ConversionOptions::default())?;
            return Ok(Some(output(input_name, target, bytes)));
        }
        return Ok(None);
    }
    if target == OutputFormat::Mcmap {
        if extension == "png" || crate::shared::is_image_input_extension(extension) {
            let image = crate::images::load_image_with_extension(
                input,
                Some(extension),
                ConversionOptions::default(),
            )?;
            let bytes = image_to_map(&image)?;
            return Ok(Some(output(input_name, target, bytes)));
        }
        return Ok(None);
    }
    if extension == "snbt" && target == OutputFormat::Snbt {
        return Ok(Some(output(input_name, target, input.to_vec())));
    }
    if extension == "nbt" && target == OutputFormat::Nbt {
        return Ok(Some(output(input_name, target, input.to_vec())));
    }
    let value = if extension == "snbt" {
        parse_snbt(&String::from_utf8_lossy(input))?
    } else if extension == "json" {
        let json: serde_json::Value = serde_json::from_slice(input)?;
        json_to_value(&json)
    } else {
        parse_nbt(input)?
    };
    match target {
        OutputFormat::Json => {
            let json = value_to_json(&value);
            let bytes = serde_json::to_vec_pretty(&json)?;
            Ok(Some(output(input_name, target, bytes)))
        }
        OutputFormat::Snbt => {
            let text = snbt_value(&value);
            Ok(Some(output(input_name, target, text.into_bytes())))
        }
        OutputFormat::Nbt => {
            let bytes = write_nbt(&value, "")?;
            Ok(Some(output(input_name, target, bytes)))
        }
        OutputFormat::Schematic | OutputFormat::Schem => {
            if extension == "litematic" {
                let schem = litematic_to_schem(&value)?;
                let bytes = gzip_nbt(&schem, "Schematic")?;
                Ok(Some(output(input_name, target, bytes)))
            } else if extension == "nbt" {
                let bytes = gzip_bytes(input, None)?;
                Ok(Some(output(input_name, target, bytes)))
            } else {
                let bytes = gzip_nbt(&value, "Schematic")?;
                Ok(Some(output(input_name, target, bytes)))
            }
        }
        OutputFormat::Litematic => {
            if extension == "litematic" {
                let bytes = gzip_nbt(&value, "Litematic")?;
                Ok(Some(output(input_name, target, bytes)))
            } else if extension == "nbt" {
                let bytes = gzip_bytes(input, None)?;
                Ok(Some(output(input_name, target, bytes)))
            } else {
                let litematic = schem_to_litematic(&value)?;
                let bytes = gzip_nbt(&litematic, "Litematic")?;
                Ok(Some(output(input_name, target, bytes)))
            }
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_nbt() -> Vec<u8> {
        let mut map = HashMap::new();
        map.insert("name".to_owned(), Value::String("stone".to_owned()));
        map.insert("count".to_owned(), Value::Int(42));
        map.insert(
            "bytes".to_owned(),
            Value::ByteArray(ByteArray::new(vec![1, 2, 3])),
        );
        write_nbt(&Value::Compound(map), "").unwrap()
    }

    #[test]
    fn nbt_round_trips_through_json_and_snbt() {
        let bytes = sample_nbt();
        let value = parse_nbt(&bytes).unwrap();
        let json = value_to_json(&value);
        assert_eq!(json["name"], "stone");
        assert_eq!(json["count"], 42);
        let snbt = snbt_value(&value);
        let parsed = parse_snbt(&snbt).unwrap();
        assert_eq!(parsed, value);
    }

    #[test]
    fn converts_nbt_to_json() {
        let files = try_convert("sample.nbt", &sample_nbt(), "nbt", OutputFormat::Json)
            .unwrap()
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&files[0].bytes).unwrap();
        assert_eq!(json["count"], 42);
    }

    #[test]
    fn converts_schematic_to_litematic_and_back() {
        let mut palette = HashMap::new();
        palette.insert("minecraft:stone".to_owned(), Value::Int(0));
        palette.insert("minecraft:air".to_owned(), Value::Int(1));
        let mut root = HashMap::new();
        root.insert("Width".to_owned(), Value::Short(2));
        root.insert("Height".to_owned(), Value::Short(1));
        root.insert("Length".to_owned(), Value::Short(1));
        root.insert("Palette".to_owned(), Value::Compound(palette));
        root.insert(
            "BlockData".to_owned(),
            Value::ByteArray(ByteArray::new(vec![0, 1])),
        );
        let schem = gzip_nbt(&Value::Compound(root), "Schematic").unwrap();
        let litematic = try_convert("a.schem", &schem, "schem", OutputFormat::Litematic)
            .unwrap()
            .unwrap();
        let value = parse_nbt(&litematic[0].bytes).unwrap();
        assert!(compound(&value).unwrap().contains_key("Regions"));
        let back = try_convert(
            "a.litematic",
            &litematic[0].bytes,
            "litematic",
            OutputFormat::Schem,
        )
        .unwrap()
        .unwrap();
        let value = parse_nbt(&back[0].bytes).unwrap();
        assert_eq!(compound(&value).unwrap()["Width"], Value::Short(2));
    }

    #[test]
    fn converts_map_to_png_and_back() {
        let mut data = HashMap::new();
        data.insert("width".to_owned(), Value::Int(2));
        data.insert("height".to_owned(), Value::Int(2));
        data.insert(
            "colors".to_owned(),
            Value::ByteArray(ByteArray::new(vec![4, 5, 6, 7])),
        );
        let mut root = HashMap::new();
        root.insert("data".to_owned(), Value::Compound(data));
        let map = gzip_nbt(&Value::Compound(root), "").unwrap();
        let png = try_convert("map_0.dat", &map, "dat", OutputFormat::Png)
            .unwrap()
            .unwrap();
        let image = image::load_from_memory(&png[0].bytes).unwrap();
        assert_eq!((image.width(), image.height()), (2, 2));
        let back = try_convert("map.png", &png[0].bytes, "png", OutputFormat::Mcmap)
            .unwrap()
            .unwrap();
        let value = parse_nbt(&back[0].bytes).unwrap();
        assert!(compound(&value).unwrap().contains_key("data"));
    }
}

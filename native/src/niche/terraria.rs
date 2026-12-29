// SPDX-License-Identifier: GPL-2.0-or-later

//! Terraria world (`.wld`) to PNG map.
//!
//! The website's `terrariaWld` handler reads the header and tile sections with
//! `terraria-world-file-ts` and paints one pixel per tile with the tile, wall
//! and liquid colour tables from PR #244. This module parses the same sections
//! directly and paints the same map.

use super::terraria_tables::{tile_color, wall_color};
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;

const BG_SKY: [u8; 3] = [91, 172, 255];
const BG_UNDERGROUND: [u8; 3] = [73, 58, 50];
const BG_CAVERN: [u8; 3] = [52, 40, 32];
const BG_HELL: [u8; 3] = [47, 18, 5];

const MOD_TILE_COLORS: [[u8; 3]; 8] = [
    [160, 120, 120],
    [120, 160, 120],
    [120, 120, 160],
    [160, 160, 100],
    [100, 160, 160],
    [160, 100, 160],
    [140, 140, 120],
    [120, 140, 140],
];

fn terraria_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "wld",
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
            .ok_or_else(|| terraria_error("the world file overflows"))?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| terraria_error("the world file is truncated"))?;
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, ConvertError> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Result<i16, ConvertError> {
        Ok(i16::from_le_bytes(
            self.take(2)?.try_into().expect("two bytes"),
        ))
    }

    fn u16(&mut self) -> Result<u16, ConvertError> {
        Ok(u16::from_le_bytes(
            self.take(2)?.try_into().expect("two bytes"),
        ))
    }

    fn i32(&mut self) -> Result<i32, ConvertError> {
        Ok(i32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn f64(&mut self) -> Result<f64, ConvertError> {
        Ok(f64::from_le_bytes(
            self.take(8)?.try_into().expect("eight bytes"),
        ))
    }

    fn string(&mut self) -> Result<String, ConvertError> {
        let mut length = 0usize;
        let mut shift = 0u32;
        loop {
            let byte = self.u8()?;
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > 28 {
                return Err(terraria_error("the string length is invalid"));
            }
        }
        let bytes = self.take(length)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn bits(&mut self, length: usize) -> Result<Vec<bool>, ConvertError> {
        let byte_count = length.div_ceil(8);
        let bytes = self.take(byte_count)?;
        let mut bits = Vec::with_capacity(length);
        for index in 0..length {
            bits.push(bytes[index / 8] & (1 << (index % 8)) != 0);
        }
        Ok(bits)
    }

    fn jump_to(&mut self, position: usize) -> Result<(), ConvertError> {
        if position > self.bytes.len() {
            return Err(terraria_error("the world pointer is outside the file"));
        }
        self.position = position;
        Ok(())
    }
}

struct WorldProperties {
    version: i32,
    pointers: Vec<i32>,
    importants: Vec<bool>,
    width: usize,
    height: usize,
}

fn parse_world_properties(input: &[u8]) -> Result<WorldProperties, ConvertError> {
    let mut reader = Reader::new(input);
    let version = reader.i32()?;
    let magic = reader.take(7)?;
    let file_type = reader.u8()?;
    reader.take(12)?;
    let pointer_count = reader.i16()?;
    if pointer_count < 0 {
        return Err(terraria_error("the pointer count is negative"));
    }
    let mut pointers = vec![0i32];
    for _ in 0..pointer_count {
        pointers.push(reader.i32()?);
    }
    let important_count = reader.i16()?;
    if important_count < 0 {
        return Err(terraria_error("the important tile count is negative"));
    }
    let importants = reader.bits(important_count as usize)?;
    let _map_name = reader.string()?;
    let _seed = reader.string()?;
    reader.take(24)?;
    let _world_id = reader.i32()?;
    reader.take(16)?;
    let height = reader.i32()?;
    let width = reader.i32()?;
    if magic != b"relogic" || file_type != 2 {
        return Err(terraria_error("Wrong file type"));
    }
    if version < 194 {
        return Err(terraria_error("Map file is too old"));
    }
    if ![8400, 6400, 4200].contains(&width) || ![2400, 1800, 1200].contains(&height) {
        return Err(terraria_error("Invalid file"));
    }
    Ok(WorldProperties {
        version,
        pointers,
        importants,
        width: width as usize,
        height: height as usize,
    })
}

struct Header {
    max_tiles_x: usize,
    max_tiles_y: usize,
    world_surface: f64,
    rock_layer: f64,
}

fn parse_header(input: &[u8], world: &WorldProperties) -> Result<Header, ConvertError> {
    let pointer = *world
        .pointers
        .get(1)
        .ok_or_else(|| terraria_error("the header pointer is missing"))?;
    if pointer < 0 {
        return Err(terraria_error("the header pointer is negative"));
    }
    let mut reader = Reader::new(input);
    reader.jump_to(pointer as usize)?;
    let _map_name = reader.string()?;
    let _seed = reader.string()?;
    reader.take(8)?;
    reader.take(16)?;
    let _world_id = reader.i32()?;
    let _left = reader.i32()?;
    let _right = reader.i32()?;
    let _top = reader.i32()?;
    let _bottom = reader.i32()?;
    let max_tiles_y = reader.i32()?;
    let max_tiles_x = reader.i32()?;
    if world.version >= 225 {
        let _game_mode = reader.i32()?;
        let _drunk = reader.u8()?;
        if world.version >= 227 {
            reader.u8()?;
        }
        if world.version >= 238 {
            reader.u8()?;
        }
        if world.version >= 239 {
            reader.u8()?;
        }
        if world.version >= 241 {
            reader.u8()?;
        }
        if world.version >= 249 {
            reader.u8()?;
        }
        if world.version >= 266 {
            reader.u8()?;
        }
        if world.version >= 267 {
            reader.u8()?;
        }
        if world.version >= 302 {
            reader.u8()?;
        }
    } else {
        reader.u8()?;
    }
    reader.take(8)?;
    if world.version >= 284 {
        reader.take(8)?;
    }
    reader.u8()?;
    reader.take(12)?;
    reader.take(16)?;
    reader.take(12)?;
    reader.take(16)?;
    reader.take(12)?;
    let _spawn_x = reader.i32()?;
    let _spawn_y = reader.i32()?;
    let world_surface = reader.f64()?;
    let rock_layer = reader.f64()?;
    if max_tiles_x <= 0 || max_tiles_y <= 0 {
        return Err(terraria_error("the world header has no tile grid"));
    }
    Ok(Header {
        max_tiles_x: max_tiles_x as usize,
        max_tiles_y: max_tiles_y as usize,
        world_surface,
        rock_layer,
    })
}

struct Tile {
    has_block: bool,
    block_id: u16,
    wall_id: u16,
    liquid_type: u8,
}

fn parse_tile(
    reader: &mut Reader<'_>,
    world: &WorldProperties,
) -> Result<(Tile, i32), ConvertError> {
    let flags1 = reader.u8()?;
    let mut flags2 = 0u8;
    let mut flags3 = 0u8;
    let mut flags4 = 0u8;
    if flags1 & 1 != 0 {
        flags2 = reader.u8()?;
        if flags2 & 1 != 0 {
            flags3 = reader.u8()?;
            if flags3 & 1 != 0 {
                flags4 = reader.u8()?;
            }
        }
    }
    let mut tile = Tile {
        has_block: false,
        block_id: 0,
        wall_id: 0,
        liquid_type: 0,
    };
    if flags1 & 62 != 0 {
        if flags1 & 2 != 0 {
            tile.has_block = true;
            tile.block_id = if flags1 & 32 != 0 {
                reader.u16()?
            } else {
                u16::from(reader.u8()?)
            };
            if world
                .importants
                .get(tile.block_id as usize)
                .copied()
                .unwrap_or(false)
            {
                let _frame_x = reader.i16()?;
                let _frame_y = reader.i16()?;
            }
            if flags3 & 8 != 0 {
                reader.u8()?;
            }
        }
        if flags1 & 4 != 0 {
            tile.wall_id = u16::from(reader.u8()?);
            if flags3 & 16 != 0 {
                reader.u8()?;
            }
        }
        let liquid_type = (flags1 & 24) >> 3;
        if liquid_type != 0 {
            let _liquid_amount = reader.u8()?;
            tile.liquid_type = if flags3 & 128 != 0 { 4 } else { liquid_type };
        }
    }
    if flags2 != 0 && flags3 != 0 {
        if flags3 & 64 != 0 {
            reader.u8()?;
            tile.wall_id += 256;
        }
        let _ = flags4;
    }
    let rle = match flags1 & 192 {
        64 => i32::from(reader.u8()?),
        128 => i32::from(reader.i16()?),
        _ => 0,
    };
    Ok((tile, rle))
}

fn tile_color_for(tile: &Tile, y: usize, header: &Header) -> [u8; 3] {
    if tile.has_block {
        if tile.block_id > 419 {
            MOD_TILE_COLORS[tile.block_id as usize % MOD_TILE_COLORS.len()]
        } else {
            tile_color(tile.block_id).unwrap_or([255, 0, 255])
        }
    } else if tile.liquid_type != 0 {
        match tile.liquid_type {
            1 => [9, 61, 191],
            2 => [200, 60, 10],
            3 => [180, 140, 20],
            4 => [180, 120, 220],
            _ => [9, 61, 191],
        }
    } else if tile.wall_id != 0 {
        wall_color(tile.wall_id).unwrap_or([60, 60, 60])
    } else {
        let surface = header.world_surface.floor() as i64;
        let rock_layer = header.rock_layer.floor() as i64;
        let hell_layer = header.max_tiles_y as i64 - 200;
        let y = y as i64;
        if y < surface {
            BG_SKY
        } else if y < rock_layer {
            BG_UNDERGROUND
        } else if y < hell_layer {
            BG_CAVERN
        } else {
            BG_HELL
        }
    }
}

pub(crate) fn render_map(input: &[u8]) -> Result<image::DynamicImage, ConvertError> {
    let world = parse_world_properties(input)?;
    let header = parse_header(input, &world)?;
    let width = header.max_tiles_x;
    let height = header.max_tiles_y;
    if width != world.width || height != world.height {
        return Err(terraria_error("the world header and file header disagree"));
    }
    let pointer = *world
        .pointers
        .get(2)
        .ok_or_else(|| terraria_error("the tile pointer is missing"))?;
    if pointer < 0 {
        return Err(terraria_error("the tile pointer is negative"));
    }
    let mut reader = Reader::new(input);
    reader.jump_to(pointer as usize)?;
    let mut rgba = vec![0u8; width * height * 4];
    for x in 0..width {
        let mut y = 0usize;
        while y < height {
            let (tile, rle) = parse_tile(&mut reader, &world)?;
            let color = tile_color_for(&tile, y, &header);
            let index = (y * width + x) * 4;
            rgba[index..index + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            let mut remaining = rle.max(0) as usize;
            while remaining > 0 && y + 1 < height {
                y += 1;
                let color = tile_color_for(&tile, y, &header);
                let index = (y * width + x) * 4;
                rgba[index..index + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
                remaining -= 1;
            }
            y += 1;
        }
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or_else(|| terraria_error("could not build the world image"))?;
    Ok(image::DynamicImage::ImageRgba8(image))
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "wld" && target.is_image_target() {
        let image = render_map(input)?;
        let bytes = crate::images::encode_image(image, target, options)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_string(output: &mut Vec<u8>, text: &str) {
        let bytes = text.as_bytes();
        let mut length = bytes.len();
        loop {
            let mut byte = (length & 0x7f) as u8;
            length >>= 7;
            if length != 0 {
                byte |= 0x80;
            }
            output.push(byte);
            if length == 0 {
                break;
            }
        }
        output.extend_from_slice(bytes);
    }

    fn minimal_world() -> Vec<u8> {
        let width = 4200usize;
        let height = 1200usize;
        let version = 279i32;
        let mut file_header = Vec::new();
        file_header.extend_from_slice(&version.to_le_bytes());
        file_header.extend_from_slice(b"relogic");
        file_header.push(2);
        file_header.extend_from_slice(&[0u8; 12]);
        file_header.extend_from_slice(&2i16.to_le_bytes());
        file_header.extend_from_slice(&0i32.to_le_bytes());
        file_header.extend_from_slice(&0i32.to_le_bytes());
        file_header.extend_from_slice(&0i16.to_le_bytes());
        write_string(&mut file_header, "test");
        write_string(&mut file_header, "seed");
        file_header.extend_from_slice(&[0u8; 24]);
        file_header.extend_from_slice(&1i32.to_le_bytes());
        file_header.extend_from_slice(&[0u8; 16]);
        file_header.extend_from_slice(&(height as i32).to_le_bytes());
        file_header.extend_from_slice(&(width as i32).to_le_bytes());

        let mut header = Vec::new();
        write_string(&mut header, "test");
        write_string(&mut header, "seed");
        header.extend_from_slice(&[0u8; 8]);
        header.extend_from_slice(&[0u8; 16]);
        header.extend_from_slice(&1i32.to_le_bytes());
        for _ in 0..4 {
            header.extend_from_slice(&0i32.to_le_bytes());
        }
        header.extend_from_slice(&(height as i32).to_le_bytes());
        header.extend_from_slice(&(width as i32).to_le_bytes());
        header.extend_from_slice(&0i32.to_le_bytes()); // game mode
        header.push(0); // drunk
        header.push(0); // get good
        header.push(0); // tenth anniversary
        header.push(0); // dont starve
        header.push(0); // not the bees
        header.push(0); // remix
        header.push(0); // no traps
        header.push(0); // zenith
        header.extend_from_slice(&[0u8; 8]); // creation time
        header.push(0); // moon type
        header.extend_from_slice(&[0u8; 12]); // treeX
        header.extend_from_slice(&[0u8; 16]); // treeStyle
        header.extend_from_slice(&[0u8; 12]); // caveBackX
        header.extend_from_slice(&[0u8; 16]); // caveBackStyle
        header.extend_from_slice(&[0u8; 12]); // back styles
        header.extend_from_slice(&0i32.to_le_bytes()); // spawn x
        header.extend_from_slice(&0i32.to_le_bytes()); // spawn y
        header.extend_from_slice(&(100.0f64).to_le_bytes()); // world surface
        header.extend_from_slice(&(400.0f64).to_le_bytes()); // rock layer

        let mut tiles = Vec::new();
        for x in 0..width {
            let block = if x == 0 { 1u8 } else { 0u8 };
            if block != 0 {
                tiles.push(2 | 128); // block id 1, RLE 2 bytes
                tiles.push(1);
                tiles.extend_from_slice(&((height - 1) as i16).to_le_bytes());
            } else {
                tiles.push(128);
                tiles.extend_from_slice(&((height - 1) as i16).to_le_bytes());
            }
        }

        let header_pointer = file_header.len() as i32;
        let tiles_pointer = (file_header.len() + header.len()) as i32;
        let mut output = file_header;
        output[0..4].copy_from_slice(&version.to_le_bytes());
        // Patch the pointer table (two i32 values after the count).
        let pointer_offset = 4 + 7 + 1 + 12 + 2;
        output[pointer_offset..pointer_offset + 4].copy_from_slice(&header_pointer.to_le_bytes());
        output[pointer_offset + 4..pointer_offset + 8]
            .copy_from_slice(&tiles_pointer.to_le_bytes());
        output.extend_from_slice(&header);
        output.extend_from_slice(&tiles);
        output
    }

    #[test]
    fn renders_a_minimal_world() {
        let world = minimal_world();
        let image = render_map(&world).unwrap();
        assert_eq!(image.width(), 4200);
        assert_eq!(image.height(), 1200);
        let rgba = image.to_rgba8();
        assert_eq!(rgba.get_pixel(0, 0).0, [128, 128, 128, 255]);
        assert_eq!(
            rgba.get_pixel(1, 0).0,
            [BG_SKY[0], BG_SKY[1], BG_SKY[2], 255]
        );
        assert_eq!(
            rgba.get_pixel(1, 1199).0,
            [BG_HELL[0], BG_HELL[1], BG_HELL[2], 255]
        );
    }

    #[test]
    fn rejects_invalid_worlds() {
        assert!(render_map(b"not a world").is_err());
        let mut world = minimal_world();
        world[4..11].copy_from_slice(b"badmagc");
        assert!(render_map(&world).is_err());
    }
}

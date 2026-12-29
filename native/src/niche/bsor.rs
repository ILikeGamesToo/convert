// SPDX-License-Identifier: GPL-2.0-or-later

//! Beat Saber Open Replay (`.bsor`) parsing and frame rendering.
//!
//! The website parses the replay and renders it with Three.js at 30 frames per
//! second. The native app uses the same replay layout and a small software
//! rasteriser so the conversion stays offline and dependency-free.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use image::{Rgba, RgbaImage};

fn bsor_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "bsor",
        message: message.into(),
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Quat {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}

impl Quat {
    fn rotate(self, vector: Vec3) -> Vec3 {
        let q = self;
        let ix = q.w * vector.x + q.y * vector.z - q.z * vector.y;
        let iy = q.w * vector.y + q.z * vector.x - q.x * vector.z;
        let iz = q.w * vector.z + q.x * vector.y - q.y * vector.x;
        let iw = -q.x * vector.x - q.y * vector.y - q.z * vector.z;
        Vec3 {
            x: ix * q.w + iw * -q.x + iy * -q.z - iz * -q.y,
            y: iy * q.w + iw * -q.y + iz * -q.x - ix * -q.z,
            z: iz * q.w + iw * -q.z + ix * -q.y - iy * -q.x,
        }
    }

    fn multiply(self, other: Quat) -> Quat {
        Quat {
            x: self.w * other.x + self.x * other.w + self.y * other.z - self.z * other.y,
            y: self.w * other.y - self.x * other.z + self.y * other.w + self.z * other.x,
            z: self.w * other.z + self.x * other.y - self.y * other.x + self.z * other.w,
            w: self.w * other.w - self.x * other.x - self.y * other.y - self.z * other.z,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Hand {
    position: Vec3,
    rotation: Quat,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    time: f32,
    left_hand: Hand,
    right_hand: Hand,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CutType {
    Good,
    Bad,
    Miss,
    Bomb,
}

#[derive(Clone, Copy, Debug)]
struct Note {
    line_index: i32,
    line_layer: i32,
    color: i32,
    cut_direction: i32,
    time: f32,
    spawn_time: f32,
    cut_type: CutType,
}

struct Replay {
    frames: Vec<Frame>,
    notes: Vec<Note>,
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], ConvertError> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| bsor_error("Unexpected EOF"))?;
        let slice = self
            .data
            .get(self.position..end)
            .ok_or_else(|| bsor_error("Unexpected EOF"))?;
        self.position = end;
        Ok(slice)
    }

    fn byte(&mut self) -> Result<u8, ConvertError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, ConvertError> {
        Ok(self.byte()? != 0)
    }

    fn int(&mut self) -> Result<i32, ConvertError> {
        let bytes = self.take(4)?;
        Ok(i32::from_le_bytes(bytes.try_into().expect("four bytes")))
    }

    fn long(&mut self) -> Result<i64, ConvertError> {
        let bytes = self.take(8)?;
        Ok(i64::from_le_bytes(bytes.try_into().expect("eight bytes")))
    }

    fn float(&mut self) -> Result<f32, ConvertError> {
        let bytes = self.take(4)?;
        Ok(f32::from_le_bytes(bytes.try_into().expect("four bytes")))
    }

    fn string(&mut self) -> Result<String, ConvertError> {
        let length = self.int()?;
        if length < 0 {
            return Err(bsor_error("Unexpected EOF"));
        }
        let bytes = self.take(length as usize)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn vector(&mut self) -> Result<Vec3, ConvertError> {
        Ok(Vec3 {
            x: self.float()?,
            y: self.float()?,
            z: self.float()?,
        })
    }

    fn quaternion(&mut self) -> Result<Quat, ConvertError> {
        Ok(Quat {
            x: self.float()?,
            y: self.float()?,
            z: self.float()?,
            w: self.float()?,
        })
    }

    fn hand(&mut self) -> Result<Hand, ConvertError> {
        Ok(Hand {
            position: self.vector()?,
            rotation: self.quaternion()?,
        })
    }
}

fn parse_replay(input: &[u8]) -> Result<Replay, ConvertError> {
    let mut reader = Reader::new(input);
    if reader.int()? != 0x442d3d69 {
        return Err(bsor_error("Invalid magic number"));
    }
    if reader.byte()? != 1 {
        return Err(bsor_error("Unknown BSOR version"));
    }
    if reader.byte()? != 0 {
        return Err(bsor_error("Expected info structure start"));
    }
    let _mod_version = reader.string()?;
    let _game_version = reader.string()?;
    let _timestamp = reader.string()?;
    let _player_id = reader.string()?;
    let _player_name = reader.string()?;
    let _player_platform = reader.string()?;
    let _tracking_system = reader.string()?;
    let _hmd = reader.string()?;
    let _controller = reader.string()?;
    let _map_hash = reader.string()?;
    let _song_name = reader.string()?;
    let _mapper = reader.string()?;
    let _difficulty = reader.string()?;
    let _score = reader.int()?;
    let _mode = reader.string()?;
    let _environment = reader.string()?;
    let _modifiers = reader.string()?;
    let _jump_distance = reader.float()?;
    let _left_handed = reader.bool()?;
    let _height = reader.float()?;
    let _time_start = reader.float()?;
    let _time_fail = reader.float()?;
    let _time_speed = reader.float()?;

    if reader.byte()? != 1 {
        return Err(bsor_error("Expected frame array start"));
    }
    let frame_count = reader.int()?;
    if frame_count < 0 {
        return Err(bsor_error("Invalid frame count"));
    }
    let mut frames = Vec::with_capacity(frame_count as usize);
    for _ in 0..frame_count {
        let time = reader.float()?;
        let _fps = reader.int()?;
        let _head = reader.hand()?;
        let left_hand = reader.hand()?;
        let right_hand = reader.hand()?;
        frames.push(Frame {
            time,
            left_hand,
            right_hand,
        });
    }

    if reader.byte()? != 2 {
        return Err(bsor_error("Expected note array start"));
    }
    let note_count = reader.int()?;
    if note_count < 0 {
        return Err(bsor_error("Invalid note count"));
    }
    let mut notes = Vec::with_capacity(note_count as usize);
    for _ in 0..note_count {
        let mut id = reader.int()?;
        let mut color_digit = (id / 10) % 10;
        if color_digit == 9 {
            id += 10;
            color_digit = -1;
        }
        let line_index = (id / 1000) % 10;
        let line_layer = (id / 100) % 10;
        let cut_direction = id % 10;
        let time = reader.float()?;
        let spawn_time = reader.float()?;
        let cut_type = match reader.int()? {
            0 => CutType::Good,
            1 => CutType::Bad,
            2 => CutType::Miss,
            3 => CutType::Bomb,
            other => return Err(bsor_error(format!("Unknown cut type {other}"))),
        };
        if matches!(cut_type, CutType::Good | CutType::Bad) {
            reader.take(4)?;
            let _saber_speed = reader.float()?;
            let _saber_dir = reader.vector()?;
            let _saber_type = reader.int()?;
            let _time_deviation = reader.float()?;
            let _dir_deviation = reader.float()?;
            let _point = reader.vector()?;
            let _normal = reader.vector()?;
            let _distance_to_center = reader.float()?;
            let _angle = reader.float()?;
            let _before_cut_rating = reader.float()?;
            let _after_cut_rating = reader.float()?;
        }
        notes.push(Note {
            line_index,
            line_layer,
            color: color_digit,
            cut_direction,
            time,
            spawn_time,
            cut_type,
        });
    }

    if reader.byte()? != 3 {
        return Err(bsor_error("Expected wall array start"));
    }
    let wall_count = reader.int()?;
    if wall_count < 0 {
        return Err(bsor_error("Invalid wall count"));
    }
    for _ in 0..wall_count {
        let _id = reader.int()?;
        let _energy = reader.float()?;
        let _time = reader.float()?;
        let _spawn_time = reader.float()?;
    }

    if reader.byte()? != 4 {
        return Err(bsor_error("Expected height array start"));
    }
    let height_count = reader.int()?;
    if height_count < 0 {
        return Err(bsor_error("Invalid height count"));
    }
    for _ in 0..height_count {
        let _height = reader.float()?;
        let _time = reader.float()?;
    }

    if reader.byte()? != 5 {
        return Err(bsor_error("Expected pause array start"));
    }
    let pause_count = reader.int()?;
    if pause_count < 0 {
        return Err(bsor_error("Invalid pause count"));
    }
    for _ in 0..pause_count {
        let _duration = reader.long()?;
        let _time = reader.float()?;
    }

    Ok(Replay { frames, notes })
}

const TIME_SCALE: f32 = 20.0;
const REACTION_TIME: f32 = 1.0;
const NOTE_SCALE: f32 = 0.8;

fn project(point: Vec3, width: u32, height: u32) -> Option<(f32, f32, f32)> {
    let depth = 2.0 - point.z;
    if depth <= 0.1 {
        return None;
    }
    let focal = (height as f32 / 2.0) / (75.0_f32.to_radians() / 2.0).tan();
    let x = width as f32 / 2.0 + (point.x / depth) * focal;
    let y = height as f32 / 2.0 - ((point.y - 1.5) / depth) * focal;
    Some((x, y, depth))
}

fn fill_rect(image: &mut RgbaImage, left: i32, top: i32, right: i32, bottom: i32, color: Rgba<u8>) {
    let width = image.width() as i32;
    let height = image.height() as i32;
    let left = left.max(0);
    let top = top.max(0);
    let right = right.min(width);
    let bottom = bottom.min(height);
    for y in top..bottom {
        for x in left..right {
            image.put_pixel(x as u32, y as u32, color);
        }
    }
}

fn fill_circle(image: &mut RgbaImage, center_x: f32, center_y: f32, radius: f32, color: Rgba<u8>) {
    let radius = radius.max(0.5);
    let left = (center_x - radius).floor() as i32;
    let right = (center_x + radius).ceil() as i32;
    let top = (center_y - radius).floor() as i32;
    let bottom = (center_y + radius).ceil() as i32;
    let width = image.width() as i32;
    let height = image.height() as i32;
    let radius_squared = radius * radius;
    for y in top.max(0)..bottom.min(height) {
        for x in left.max(0)..right.min(width) {
            let dx = x as f32 + 0.5 - center_x;
            let dy = y as f32 + 0.5 - center_y;
            if dx * dx + dy * dy <= radius_squared {
                image.put_pixel(x as u32, y as u32, color);
            }
        }
    }
}

fn draw_line(
    image: &mut RgbaImage,
    from: (f32, f32),
    to: (f32, f32),
    thickness: f32,
    color: Rgba<u8>,
) {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let length = (dx * dx + dy * dy).sqrt();
    let steps = (length * 2.0).ceil().max(1.0) as usize;
    let radius = (thickness / 2.0).max(0.5);
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let x = from.0 + dx * t;
        let y = from.1 + dy * t;
        fill_circle(image, x, y, radius, color);
    }
}

struct RenderState {
    frame_index: usize,
    note_index: usize,
    active_notes: Vec<Note>,
    left_hand: Hand,
    right_hand: Hand,
}

fn render_frame(
    replay: &Replay,
    time: f32,
    state: &mut RenderState,
    width: u32,
    height: u32,
) -> RgbaImage {
    while state.frame_index < replay.frames.len() && replay.frames[state.frame_index].time <= time {
        let frame = replay.frames[state.frame_index];
        state.left_hand = frame.left_hand;
        state.right_hand = frame.right_hand;
        state.frame_index += 1;
    }
    while state.note_index < replay.notes.len()
        && replay.notes[state.note_index].time <= time + REACTION_TIME
    {
        state.active_notes.push(replay.notes[state.note_index]);
        state.note_index += 1;
    }
    state.active_notes.retain(|note| {
        if note.cut_type != CutType::Miss {
            time < note.time
        } else {
            note.spawn_time < time - REACTION_TIME
        }
    });

    let mut image = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 255]));
    let red = Rgba([255, 0, 0, 255]);
    let blue = Rgba([0, 128, 255, 255]);
    let gray = Rgba([128, 128, 128, 255]);
    let white = Rgba([255, 255, 255, 255]);

    for note in state.active_notes.iter() {
        let position = Vec3 {
            x: note.line_index as f32 - 1.5,
            y: note.line_layer as f32,
            z: TIME_SCALE * (time - note.spawn_time),
        };
        let Some((screen_x, screen_y, depth)) = project(position, width, height) else {
            continue;
        };
        let size =
            NOTE_SCALE * ((height as f32 / 2.0) / (75.0_f32.to_radians() / 2.0).tan()) / depth;
        if note.cut_type == CutType::Bomb {
            fill_circle(&mut image, screen_x, screen_y, size / 2.0, gray);
            continue;
        }
        let color = if note.color == 0 { red } else { blue };
        let half = size / 2.0;
        fill_rect(
            &mut image,
            (screen_x - half) as i32,
            (screen_y - half) as i32,
            (screen_x + half) as i32,
            (screen_y + half) as i32,
            color,
        );
        if note.cut_direction == 8 {
            fill_circle(&mut image, screen_x, screen_y, size * 0.125, white);
        } else {
            let arrow = size * 0.25;
            fill_rect(
                &mut image,
                (screen_x - arrow / 2.0) as i32,
                (screen_y - arrow / 2.0) as i32,
                (screen_x + arrow / 2.0) as i32,
                (screen_y + arrow / 2.0) as i32,
                white,
            );
        }
    }

    let rotation_x = Quat {
        x: (std::f32::consts::FRAC_PI_4).sin(),
        y: 0.0,
        z: 0.0,
        w: (std::f32::consts::FRAC_PI_4).cos(),
    };
    for (hand, color) in [(state.left_hand, red), (state.right_hand, blue)] {
        let tip_local = Vec3 {
            x: 0.0,
            y: 1.25,
            z: 0.0,
        };
        let tip = hand.rotation.multiply(rotation_x).rotate(tip_local);
        let start = hand.position;
        let end = Vec3 {
            x: start.x + tip.x,
            y: start.y + tip.y,
            z: start.z + tip.z,
        };
        let Some((start_x, start_y, _)) = project(start, width, height) else {
            continue;
        };
        let Some((end_x, end_y, _)) = project(end, width, height) else {
            continue;
        };
        draw_line(&mut image, (start_x, start_y), (end_x, end_y), 4.0, color);
    }

    image
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension != "bsor" || !matches!(target, OutputFormat::Png | OutputFormat::Jpeg) {
        return Ok(None);
    }
    let mut replay = parse_replay(input)?;
    replay.frames.sort_by(|a, b| a.time.total_cmp(&b.time));
    replay.notes.sort_by(|a, b| a.time.total_cmp(&b.time));
    let width = 640;
    let height = 480;
    let stem = std::path::Path::new(input_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("replay");
    let mut state = RenderState {
        frame_index: 0,
        note_index: 0,
        active_notes: Vec::new(),
        left_hand: Hand::default(),
        right_hand: Hand::default(),
    };
    let mut time = 0.0f32;
    let mut outputs = Vec::new();
    let mut output_index = 0usize;
    loop {
        time += 1.0 / 30.0;
        let image = render_frame(&replay, time, &mut state, width, height);
        let bytes =
            crate::images::encode_image(image::DynamicImage::ImageRgba8(image), target, options)?;
        outputs.push(ConvertedFile {
            name: std::path::PathBuf::from(format!("{stem}_{output_index}.{}", target.extension())),
            bytes,
        });
        output_index += 1;
        if state.frame_index >= replay.frames.len() {
            break;
        }
        if output_index >= 10_000 {
            return Err(bsor_error("The replay is too long to render"));
        }
    }
    Ok(Some(outputs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_string(output: &mut Vec<u8>, text: &str) {
        output.extend_from_slice(&(text.len() as i32).to_le_bytes());
        output.extend_from_slice(text.as_bytes());
    }

    fn write_hand(output: &mut Vec<u8>, x: f32, y: f32, z: f32) {
        for value in [x, y, z, 0.0, 0.0, 0.0, 1.0] {
            output.extend_from_slice(&value.to_le_bytes());
        }
    }

    fn sample_replay() -> Vec<u8> {
        let mut output = Vec::new();
        output.extend_from_slice(&0x442d3d69u32.to_le_bytes());
        output.push(1);
        output.push(0);
        for text in [
            "1.0",
            "1.0",
            "0",
            "player",
            "Player",
            "steam",
            "OpenXR",
            "HMD",
            "Controller",
            "hash",
            "Song",
            "Mapper",
            "Expert",
        ] {
            write_string(&mut output, text);
        }
        output.extend_from_slice(&0i32.to_le_bytes());
        for text in ["Standard", "Environment", ""] {
            write_string(&mut output, text);
        }
        output.extend_from_slice(&0.0f32.to_le_bytes());
        output.push(0);
        output.extend_from_slice(&1.5f32.to_le_bytes());
        for value in [0.0f32, 0.0, 1.0] {
            output.extend_from_slice(&value.to_le_bytes());
        }
        output.push(1);
        output.extend_from_slice(&2i32.to_le_bytes());
        for time in [0.0f32, 1.0] {
            output.extend_from_slice(&time.to_le_bytes());
            output.extend_from_slice(&90i32.to_le_bytes());
            write_hand(&mut output, 0.0, 1.0, 0.0);
            write_hand(&mut output, -0.5, 1.0, 0.0);
            write_hand(&mut output, 0.5, 1.0, 0.0);
        }
        output.push(2);
        output.extend_from_slice(&1i32.to_le_bytes());
        output.extend_from_slice(&1000i32.to_le_bytes());
        output.extend_from_slice(&0.5f32.to_le_bytes());
        output.extend_from_slice(&0.0f32.to_le_bytes());
        output.extend_from_slice(&2i32.to_le_bytes());
        output.push(3);
        output.extend_from_slice(&0i32.to_le_bytes());
        output.push(4);
        output.extend_from_slice(&0i32.to_le_bytes());
        output.push(5);
        output.extend_from_slice(&0i32.to_le_bytes());
        output
    }

    #[test]
    fn parses_and_renders_a_replay() {
        let replay = parse_replay(&sample_replay()).unwrap();
        assert_eq!(replay.frames.len(), 2);
        assert_eq!(replay.notes.len(), 1);
        let files = try_convert(
            "sample.bsor",
            &sample_replay(),
            "bsor",
            OutputFormat::Png,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert!(!files.is_empty());
        assert_eq!(files[0].name, std::path::PathBuf::from("sample_0.png"));
        assert!(files[0].bytes.starts_with(b"\x89PNG"));
    }

    #[test]
    fn rejects_invalid_magic() {
        assert!(parse_replay(b"not a replay").is_err());
    }
}

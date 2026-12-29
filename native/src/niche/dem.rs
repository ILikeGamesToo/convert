// SPDX-License-Identifier: GPL-2.0-or-later

//! Portal 2 / Source engine demo (`.dem`) structural reader.
//!
//! The website plays these files through `sppd` and renders each tick with a
//! three.js scene. The native app does not carry a 3D engine, so this reader
//! parses the `PBDEMS2` container: the header, every demo message framing, the
//! camera records in the packet/signon messages, console commands and user
//! command input. It exposes that structure as JSON or text and plots the
//! camera's top-down path as SVG or a raster image. Entity state, network
//! messages, string tables and datatables are kept as raw byte counts rather
//! than decoded, so full 3D scene playback is not implemented.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::output_name;
use serde_json::{json, Value};

const HEADER_LEN: usize = 1072;
const CAMERA_LIMIT: usize = 200_000;
const CONSOLE_LIMIT: usize = 10_000;
const USERCMD_LIMIT: usize = 10_000;

const SUPPORTED_TARGETS: &[OutputFormat] = &[
    OutputFormat::Json,
    OutputFormat::Text,
    OutputFormat::Svg,
    OutputFormat::Svgz,
    OutputFormat::Png,
    OutputFormat::Jpeg,
    OutputFormat::Webp,
    OutputFormat::Gif,
    OutputFormat::Bmp,
    OutputFormat::Tiff,
];

pub(crate) fn supports_target(target: OutputFormat) -> bool {
    SUPPORTED_TARGETS.contains(&target)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension != "dem" || !supports_target(target) {
        return Ok(None);
    }
    let summary = parse(input)?;
    let bytes = match target {
        OutputFormat::Json => serde_json::to_vec_pretty(&summary_json(&summary))?,
        OutputFormat::Text => summary_text(&summary).into_bytes(),
        OutputFormat::Svg => render_svg(&summary).into_bytes(),
        OutputFormat::Svgz => {
            let svg = render_svg(&summary);
            crate::archive::gzip_bytes(svg.as_bytes(), options.archive_compression)?
        }
        _ => {
            let svg = render_svg(&summary);
            let image = crate::images::rasterize_svg(svg.as_bytes())?;
            crate::images::encode_image(image, target, options)?
        }
    };
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

struct Header {
    stamp: String,
    demo_protocol: i32,
    network_protocol: i32,
    server_name: String,
    client_name: String,
    map_name: String,
    game_directory: String,
    playback_time: f32,
    playback_ticks: i32,
    playback_frames: i32,
    sign_on_length: i32,
}

#[derive(Clone, Copy)]
struct CameraSample {
    tick: i32,
    origin: [f32; 3],
    angles: [f32; 3],
}

struct UserCommand {
    tick: i32,
    tick_count: i32,
    view_angles: [f32; 3],
    movement: [f32; 3],
    buttons: u32,
}

struct DemoSummary {
    header: Header,
    counts: [u64; 10],
    first_tick: Option<i32>,
    last_tick: Option<i32>,
    console_commands: Vec<(i32, String)>,
    camera: Vec<CameraSample>,
    user_commands: Vec<UserCommand>,
    truncated_camera: bool,
    truncated_console: bool,
    truncated_user_commands: bool,
    stopped: bool,
}

fn dem_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "Source demo",
        message: message.into(),
    }
}

fn trimmed_string(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_owned()
}

fn take<'a>(input: &'a [u8], cursor: &mut usize, length: usize) -> Result<&'a [u8], ConvertError> {
    let end = cursor
        .checked_add(length)
        .ok_or_else(|| dem_error("message length overflow"))?;
    let slice = input
        .get(*cursor..end)
        .ok_or_else(|| dem_error(format!("truncated demo data at byte {}", *cursor)))?;
    *cursor = end;
    Ok(slice)
}

fn read_i32(input: &[u8], cursor: &mut usize) -> Result<i32, ConvertError> {
    let bytes = take(input, cursor, 4)?;
    Ok(i32::from_le_bytes(bytes.try_into().expect("four bytes")))
}

fn read_u32(input: &[u8], cursor: &mut usize) -> Result<u32, ConvertError> {
    let bytes = take(input, cursor, 4)?;
    Ok(u32::from_le_bytes(bytes.try_into().expect("four bytes")))
}

fn read_f32(input: &[u8], cursor: &mut usize) -> Result<f32, ConvertError> {
    let bytes = take(input, cursor, 4)?;
    Ok(f32::from_le_bytes(bytes.try_into().expect("four bytes")))
}

fn parse(input: &[u8]) -> Result<DemoSummary, ConvertError> {
    if input.len() < HEADER_LEN {
        return Err(dem_error(format!(
            "the file is {} bytes, shorter than the {HEADER_LEN}-byte demo header",
            input.len()
        )));
    }
    let mut cursor = 0;
    let stamp = trimmed_string(take(input, &mut cursor, 8)?);
    if !(stamp.starts_with("PBDEMS") || stamp.starts_with("HL2DEMO")) {
        return Err(dem_error(format!(
            "unrecognised demo header stamp {stamp:?}"
        )));
    }
    let demo_protocol = read_i32(input, &mut cursor)?;
    let network_protocol = read_i32(input, &mut cursor)?;
    let server_name = trimmed_string(take(input, &mut cursor, 260)?);
    let client_name = trimmed_string(take(input, &mut cursor, 260)?);
    let map_name = trimmed_string(take(input, &mut cursor, 260)?);
    let game_directory = trimmed_string(take(input, &mut cursor, 260)?);
    let playback_time = read_f32(input, &mut cursor)?;
    let playback_ticks = read_i32(input, &mut cursor)?;
    let playback_frames = read_i32(input, &mut cursor)?;
    let sign_on_length = read_i32(input, &mut cursor)?;

    let header = Header {
        stamp,
        demo_protocol,
        network_protocol,
        server_name,
        client_name,
        map_name,
        game_directory,
        playback_time,
        playback_ticks,
        playback_frames,
        sign_on_length,
    };

    let mut summary = DemoSummary {
        header,
        counts: [0; 10],
        first_tick: None,
        last_tick: None,
        console_commands: Vec::new(),
        camera: Vec::new(),
        user_commands: Vec::new(),
        truncated_camera: false,
        truncated_console: false,
        truncated_user_commands: false,
        stopped: false,
    };

    while cursor < input.len() {
        let message_offset = cursor;
        if input.len() - cursor < 6 {
            return Err(dem_error(format!(
                "truncated message header at byte {message_offset}"
            )));
        }
        let kind = input[cursor];
        cursor += 1;
        let tick = read_i32(input, &mut cursor)?;
        let _slot = input[cursor];
        cursor += 1;
        if kind == 0 || kind as usize >= summary.counts.len() {
            return Err(dem_error(format!(
                "unknown demo message type {kind} at byte {message_offset}"
            )));
        }
        summary.counts[kind as usize] += 1;
        if summary.first_tick.is_none() {
            summary.first_tick = Some(tick);
        }
        summary.last_tick = Some(tick);

        match kind {
            1 | 2 => {
                let info = take(input, &mut cursor, 152)?;
                let (origin, angles) = parse_cmd_info(&info[..76]);
                if summary.camera.len() < CAMERA_LIMIT {
                    summary.camera.push(CameraSample {
                        tick,
                        origin,
                        angles,
                    });
                } else {
                    summary.truncated_camera = true;
                }
                let _in_sequence = read_u32(input, &mut cursor)?;
                let _out_sequence = read_u32(input, &mut cursor)?;
                let data_length = read_u32(input, &mut cursor)? as usize;
                let _data = take(input, &mut cursor, data_length)?;
            }
            3 => {}
            4 => {
                let length = read_u32(input, &mut cursor)? as usize;
                let bytes = take(input, &mut cursor, length)?;
                let end = bytes
                    .iter()
                    .position(|&byte| byte == 0)
                    .unwrap_or(bytes.len());
                let command = String::from_utf8_lossy(&bytes[..end]).trim_end().to_owned();
                if summary.console_commands.len() < CONSOLE_LIMIT {
                    summary.console_commands.push((tick, command));
                } else {
                    summary.truncated_console = true;
                }
            }
            5 => {
                let _command_number = read_u32(input, &mut cursor)?;
                let data_length = read_i32(input, &mut cursor)?;
                if data_length < 0 {
                    return Err(dem_error(format!(
                        "negative user command length at byte {message_offset}"
                    )));
                }
                let data = take(input, &mut cursor, data_length as usize)?;
                if let Some(command) = parse_user_command(data) {
                    if summary.user_commands.len() < USERCMD_LIMIT {
                        summary.user_commands.push(UserCommand { tick, ..command });
                    } else {
                        summary.truncated_user_commands = true;
                    }
                }
            }
            6 => {
                let length = read_u32(input, &mut cursor)? as usize;
                let _data = take(input, &mut cursor, length)?;
            }
            7 => {
                summary.stopped = true;
                break;
            }
            8 => {
                let _callback = read_i32(input, &mut cursor)?;
                let length = read_u32(input, &mut cursor)? as usize;
                let _data = take(input, &mut cursor, length)?;
            }
            9 => {
                let length = read_u32(input, &mut cursor)? as usize;
                let _data = take(input, &mut cursor, length)?;
            }
            _ => unreachable!("message kind range checked above"),
        }
    }
    Ok(summary)
}

fn parse_cmd_info(bytes: &[u8]) -> ([f32; 3], [f32; 3]) {
    let float = |offset: usize| {
        f32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("four bytes"))
    };
    let origin = [float(4), float(8), float(12)];
    let angles = [float(16), float(20), float(24)];
    (origin, angles)
}

struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit: 0 }
    }

    fn bit(&mut self) -> Option<u64> {
        if self.bit >= self.bytes.len() * 8 {
            return None;
        }
        let value = (self.bytes[self.bit / 8] >> (self.bit % 8)) & 1;
        self.bit += 1;
        Some(u64::from(value))
    }

    fn bits(&mut self, count: u32) -> Option<u64> {
        let mut value = 0u64;
        for index in 0..count {
            value |= self.bit()? << index;
        }
        Some(value)
    }

    fn signed(&mut self, count: u32) -> Option<i64> {
        let value = self.bits(count)?;
        if count < 64 && (value & (1u64 << (count - 1))) != 0 {
            Some(value as i64 - (1i64 << count))
        } else {
            Some(value as i64)
        }
    }

    fn float(&mut self) -> Option<f32> {
        Some(f32::from_bits(self.bits(32)? as u32))
    }
}

fn parse_user_command(data: &[u8]) -> Option<UserCommand> {
    let mut reader = BitReader::new(data);
    if reader.bit()? != 0 {
        reader.bits(32)?;
    }
    let tick_count = if reader.bit()? != 0 {
        reader.bits(32)? as i32
    } else {
        0
    };
    let mut view_angles = [0f32; 3];
    for angle in &mut view_angles {
        if reader.bit()? != 0 {
            *angle = reader.float()?;
        }
    }
    let mut movement = [0f32; 3];
    for axis in &mut movement {
        if reader.bit()? != 0 {
            *axis = reader.float()?;
        }
    }
    let buttons = if reader.bit()? != 0 {
        reader.bits(32)? as u32
    } else {
        0
    };
    if reader.bit()? != 0 {
        reader.bits(8)?;
    }
    if reader.bit()? != 0 {
        reader.bits(11)?;
        if reader.bit()? != 0 {
            reader.bits(6)?;
        }
    }
    if reader.bit()? != 0 {
        reader.signed(16)?;
    }
    if reader.bit()? != 0 {
        reader.signed(16)?;
    }
    if reader.bit()? != 0 {
        reader.bits(16)?;
    }
    if reader.bit()? != 0 {
        reader.bits(16)?;
    }
    if reader.bit()? != 0 {
        reader.bits(16)?;
    }
    if reader.bit()? != 0 {
        reader.bits(8)?;
    }
    Some(UserCommand {
        tick: 0,
        tick_count,
        view_angles,
        movement,
        buttons,
    })
}

fn float_value(value: f32) -> Value {
    if value.is_finite() {
        json!(value)
    } else {
        Value::Null
    }
}

fn vec3(values: [f32; 3]) -> Value {
    Value::Array(values.iter().map(|value| float_value(*value)).collect())
}

fn summary_json(summary: &DemoSummary) -> Value {
    let header = &summary.header;
    json!({
        "format": "Source engine demo",
        "header": {
            "stamp": header.stamp,
            "demo_protocol": header.demo_protocol,
            "network_protocol": header.network_protocol,
            "server_name": header.server_name,
            "client_name": header.client_name,
            "map_name": header.map_name,
            "game_directory": header.game_directory,
            "playback_time": float_value(header.playback_time),
            "playback_ticks": header.playback_ticks,
            "playback_frames": header.playback_frames,
            "sign_on_length": header.sign_on_length,
        },
        "message_counts": {
            "signon": summary.counts[1],
            "packet": summary.counts[2],
            "synctick": summary.counts[3],
            "console_command": summary.counts[4],
            "user_command": summary.counts[5],
            "datatables": summary.counts[6],
            "stop": summary.counts[7],
            "custom_data": summary.counts[8],
            "stringtables": summary.counts[9],
        },
        "ticks": {
            "first": summary.first_tick,
            "last": summary.last_tick,
        },
        "stopped": summary.stopped,
        "console_commands": summary
            .console_commands
            .iter()
            .map(|(tick, command)| json!({ "tick": tick, "command": command }))
            .collect::<Vec<_>>(),
        "camera": summary
            .camera
            .iter()
            .map(|sample| {
                json!({
                    "tick": sample.tick,
                    "origin": vec3(sample.origin),
                    "angles": vec3(sample.angles),
                })
            })
            .collect::<Vec<_>>(),
        "user_commands": summary
            .user_commands
            .iter()
            .map(|command| {
                json!({
                    "tick": command.tick,
                    "tick_count": command.tick_count,
                    "view_angles": vec3(command.view_angles),
                    "movement": vec3(command.movement),
                    "buttons": command.buttons,
                })
            })
            .collect::<Vec<_>>(),
        "truncated": {
            "camera": summary.truncated_camera,
            "console_commands": summary.truncated_console,
            "user_commands": summary.truncated_user_commands,
        },
    })
}

fn summary_text(summary: &DemoSummary) -> String {
    let header = &summary.header;
    let mut out = String::new();
    out.push_str("Source engine demo\n");
    out.push_str(&format!("stamp: {}\n", header.stamp));
    out.push_str(&format!(
        "protocols: demo {}, network {}\n",
        header.demo_protocol, header.network_protocol
    ));
    out.push_str(&format!("server: {}\n", header.server_name));
    out.push_str(&format!("client: {}\n", header.client_name));
    out.push_str(&format!("map: {}\n", header.map_name));
    out.push_str(&format!("game directory: {}\n", header.game_directory));
    out.push_str(&format!("playback time: {:.3} s\n", header.playback_time));
    out.push_str(&format!("playback ticks: {}\n", header.playback_ticks));
    out.push_str(&format!("playback frames: {}\n", header.playback_frames));
    out.push_str(&format!(
        "sign-on length: {} bytes\n",
        header.sign_on_length
    ));
    out.push_str(&format!(
        "ticks: {}..={}\n",
        summary
            .first_tick
            .map(|tick| tick.to_string())
            .unwrap_or_else(|| "?".to_owned()),
        summary
            .last_tick
            .map(|tick| tick.to_string())
            .unwrap_or_else(|| "?".to_owned()),
    ));
    out.push_str(&format!(
        "messages: signon {}, packet {}, synctick {}, console_command {}, user_command {}, datatables {}, stop {}, custom_data {}, stringtables {}\n",
        summary.counts[1],
        summary.counts[2],
        summary.counts[3],
        summary.counts[4],
        summary.counts[5],
        summary.counts[6],
        summary.counts[7],
        summary.counts[8],
        summary.counts[9],
    ));
    out.push_str(&format!("camera samples: {}\n", summary.camera.len()));
    out.push_str(&format!("user commands: {}\n", summary.user_commands.len()));
    out.push_str("console commands:\n");
    for (tick, command) in &summary.console_commands {
        out.push_str(&format!("  {tick}: {command}\n"));
    }
    out
}

fn render_svg(summary: &DemoSummary) -> String {
    const WIDTH: f32 = 960.0;
    const HEIGHT: f32 = 540.0;
    const LEFT: f32 = 48.0;
    const RIGHT: f32 = 48.0;
    const TOP: f32 = 88.0;
    const BOTTOM: f32 = 48.0;

    let map_name = if summary.header.map_name.is_empty() {
        "Source demo"
    } else {
        summary.header.map_name.as_str()
    };
    let title = crate::markup::escape_xml(&format!("{map_name} — camera path"));
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{WIDTH}\" height=\"{HEIGHT}\" viewBox=\"0 0 {WIDTH} {HEIGHT}\">\n"
    ));
    out.push_str("<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>\n");
    out.push_str(&format!(
        "<text x=\"24\" y=\"34\" font-family=\"DejaVu Sans, Arial, Helvetica, sans-serif\" font-size=\"20\" fill=\"#222222\">{title}</text>\n"
    ));

    let points: Vec<(f32, f32, i32)> = summary
        .camera
        .iter()
        .filter(|sample| sample.origin[0].is_finite() && sample.origin[1].is_finite())
        .map(|sample| (sample.origin[0], sample.origin[1], sample.tick))
        .collect();

    if points.len() < 2 {
        out.push_str(&format!(
            "<text x=\"{}\" y=\"{}\" text-anchor=\"middle\" font-family=\"DejaVu Sans, Arial, Helvetica, sans-serif\" font-size=\"16\" fill=\"#555555\">No camera path in this demo</text>\n",
            WIDTH / 2.0,
            HEIGHT / 2.0
        ));
        out.push_str("</svg>\n");
        return out;
    }

    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for sample in &summary.camera {
        if !sample.origin.iter().all(|value| value.is_finite()) {
            continue;
        }
        min_x = min_x.min(sample.origin[0]);
        max_x = max_x.max(sample.origin[0]);
        min_y = min_y.min(sample.origin[1]);
        max_y = max_y.max(sample.origin[1]);
        min_z = min_z.min(sample.origin[2]);
        max_z = max_z.max(sample.origin[2]);
    }
    let span_x = (max_x - min_x).max(1.0);
    let span_y = (max_y - min_y).max(1.0);
    let plot_width = WIDTH - LEFT - RIGHT;
    let plot_height = HEIGHT - TOP - BOTTOM;
    let scale = (plot_width / span_x).min(plot_height / span_y);
    let offset_x = LEFT + (plot_width - span_x * scale) / 2.0;
    let offset_y = TOP + (plot_height - span_y * scale) / 2.0;
    let project = |x: f32, y: f32| -> (f32, f32) {
        (
            offset_x + (x - min_x) * scale,
            offset_y + (max_y - y) * scale,
        )
    };

    let subtitle = format!(
        "{} camera samples, ticks {}..={}, height {:.0}..{:.0}",
        points.len(),
        points.first().map(|point| point.2).unwrap_or(0),
        points.last().map(|point| point.2).unwrap_or(0),
        min_z,
        max_z,
    );
    out.push_str(&format!(
        "<text x=\"24\" y=\"58\" font-family=\"DejaVu Sans, Arial, Helvetica, sans-serif\" font-size=\"12\" fill=\"#555555\">{}</text>\n",
        crate::markup::escape_xml(&subtitle)
    ));
    out.push_str(&format!(
        "<rect x=\"{LEFT}\" y=\"{TOP}\" width=\"{plot_width}\" height=\"{plot_height}\" fill=\"none\" stroke=\"#dddddd\"/>\n"
    ));

    let step = (points.len() / 2000).max(1);
    let mut sampled: Vec<(f32, f32)> = points
        .iter()
        .step_by(step)
        .map(|(x, y, _)| project(*x, *y))
        .collect();
    let last = points.last().map(|(x, y, _)| project(*x, *y));
    if let Some(last) = last {
        if sampled
            .last()
            .is_none_or(|point| (point.0 - last.0).abs() > 0.01 || (point.1 - last.1).abs() > 0.01)
        {
            sampled.push(last);
        }
    }

    let mut path = String::new();
    for (index, (x, y)) in sampled.iter().enumerate() {
        if index == 0 {
            path.push_str(&format!("M {x:.2} {y:.2}"));
        } else {
            path.push_str(&format!(" L {x:.2} {y:.2}"));
        }
    }
    out.push_str(&format!(
        "<path d=\"{path}\" fill=\"none\" stroke=\"#333333\" stroke-width=\"2\" stroke-linejoin=\"round\"/>\n"
    ));
    if let Some((x, y)) = sampled.first() {
        out.push_str(&format!(
            "<circle cx=\"{x:.2}\" cy=\"{y:.2}\" r=\"5\" fill=\"#2e7d32\"/>\n"
        ));
    }
    if let Some((x, y)) = sampled.last() {
        out.push_str(&format!(
            "<circle cx=\"{x:.2}\" cy=\"{y:.2}\" r=\"5\" fill=\"#c62828\"/>\n"
        ));
    }
    out.push_str("</svg>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;

    fn push_cmd_info(bytes: &mut Vec<u8>, origin: [f32; 3], angles: [f32; 3]) {
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for value in origin {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for value in angles {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for _ in 0..12 {
            bytes.extend_from_slice(&0f32.to_le_bytes());
        }
    }

    fn push_packet(
        bytes: &mut Vec<u8>,
        kind: u8,
        tick: i32,
        origin: [f32; 3],
        angles: [f32; 3],
        data: &[u8],
    ) {
        bytes.push(kind);
        bytes.extend_from_slice(&tick.to_le_bytes());
        bytes.push(0);
        push_cmd_info(bytes, origin, angles);
        push_cmd_info(bytes, [0.0; 3], [0.0; 3]);
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
        bytes.extend_from_slice(data);
    }

    struct BitWriter {
        bytes: Vec<u8>,
        bit: usize,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                bit: 0,
            }
        }

        fn bit(&mut self, value: bool) {
            if self.bit / 8 >= self.bytes.len() {
                self.bytes.push(0);
            }
            if value {
                self.bytes[self.bit / 8] |= 1 << (self.bit % 8);
            }
            self.bit += 1;
        }

        fn bits(&mut self, value: u64, count: u32) {
            for index in 0..count {
                self.bit(((value >> index) & 1) != 0);
            }
        }

        fn float(&mut self, value: f32) {
            self.bits(u64::from(value.to_bits()), 32);
        }
    }

    fn sample_demo() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PBDEMS2\0");
        bytes.extend_from_slice(&4i32.to_le_bytes());
        bytes.extend_from_slice(&2001i32.to_le_bytes());
        for text in ["127.0.0.1:27015", "tester", "sp_a1_intro1", "portal2"] {
            let mut field = [0u8; 260];
            field[..text.len()].copy_from_slice(text.as_bytes());
            bytes.extend_from_slice(&field);
        }
        bytes.extend_from_slice(&12.5f32.to_le_bytes());
        bytes.extend_from_slice(&100i32.to_le_bytes());
        bytes.extend_from_slice(&50i32.to_le_bytes());
        bytes.extend_from_slice(&0i32.to_le_bytes());

        push_packet(&mut bytes, 1, 0, [0.0, 0.0, 64.0], [0.0, 90.0, 0.0], &[]);
        bytes.push(3);
        bytes.extend_from_slice(&1i32.to_le_bytes());
        bytes.push(0);
        bytes.push(4);
        bytes.extend_from_slice(&2i32.to_le_bytes());
        bytes.push(0);
        let command = b"echo hello\0";
        bytes.extend_from_slice(&(command.len() as u32).to_le_bytes());
        bytes.extend_from_slice(command);

        let mut writer = BitWriter::new();
        writer.bit(false);
        writer.bit(false);
        writer.bit(true);
        writer.float(12.5);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(true);
        writer.bits(0x21, 32);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        writer.bit(false);
        bytes.push(5);
        bytes.extend_from_slice(&3i32.to_le_bytes());
        bytes.push(0);
        bytes.extend_from_slice(&7u32.to_le_bytes());
        bytes.extend_from_slice(&(writer.bytes.len() as i32).to_le_bytes());
        bytes.extend_from_slice(&writer.bytes);

        push_packet(
            &mut bytes,
            2,
            4,
            [100.0, 50.0, 64.0],
            [0.0, 180.0, 0.0],
            &[],
        );
        bytes.push(7);
        bytes.extend_from_slice(&5i32.to_le_bytes());
        bytes.push(0);
        bytes
    }

    #[test]
    fn parses_header_messages_camera_and_usercmd() {
        let summary = parse(&sample_demo()).unwrap();
        assert_eq!(summary.header.stamp, "PBDEMS2");
        assert_eq!(summary.header.map_name, "sp_a1_intro1");
        assert_eq!(summary.header.playback_ticks, 100);
        assert_eq!(summary.counts[1], 1);
        assert_eq!(summary.counts[2], 1);
        assert_eq!(summary.counts[4], 1);
        assert_eq!(summary.counts[5], 1);
        assert!(summary.stopped);
        assert_eq!(summary.camera.len(), 2);
        assert_eq!(summary.camera[1].origin, [100.0, 50.0, 64.0]);
        assert_eq!(summary.console_commands[0].1, "echo hello");
        assert_eq!(summary.user_commands[0].view_angles[0], 12.5);
        assert_eq!(summary.user_commands[0].buttons, 0x21);
    }

    #[test]
    fn converts_demo_to_json_text_svg_and_png() {
        let demo = sample_demo();
        let json = convert_bytes("clip.dem", &demo, OutputFormat::Json).unwrap();
        let value: Value = serde_json::from_slice(&json[0].bytes).unwrap();
        assert_eq!(value["header"]["map_name"], "sp_a1_intro1");
        assert_eq!(value["camera"].as_array().unwrap().len(), 2);
        assert_eq!(value["user_commands"][0]["buttons"], 0x21);

        let text = convert_bytes("clip.dem", &demo, OutputFormat::Text).unwrap();
        let text = String::from_utf8(text[0].bytes.clone()).unwrap();
        assert!(text.contains("map: sp_a1_intro1"), "{text}");
        assert!(text.contains("2: echo hello"), "{text}");

        let svg = convert_bytes("clip.dem", &demo, OutputFormat::Svg).unwrap();
        let svg = String::from_utf8(svg[0].bytes.clone()).unwrap();
        assert!(svg.starts_with("<?xml"), "{svg}");
        assert!(svg.contains("<path d=\"M "), "{svg}");
        assert!(svg.contains("<circle"), "{svg}");

        let png = convert_bytes("clip.dem", &demo, OutputFormat::Png).unwrap();
        assert!(png[0].bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn rejects_non_demo_and_truncated_input() {
        assert!(matches!(
            parse(b"not a demo"),
            Err(ConvertError::Niche { .. })
        ));
        let mut demo = sample_demo();
        demo.truncate(HEADER_LEN + 3);
        assert!(matches!(parse(&demo), Err(ConvertError::Niche { .. })));
    }
}

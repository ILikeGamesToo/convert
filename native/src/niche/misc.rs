// SPDX-License-Identifier: GPL-2.0-or-later

//! Small niche handlers: Doom WAD, Infinite Craft saves, ULTRAKILL CyberGrind
//! patterns, iCalendar images, Windows executables to batch and Bunburrows
//! levels.

use crate::archive::gzip_bytes;
use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::{base64_encode, output_name, safe_file_name};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::path::Path;

fn niche_error(format: &'static str, message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format,
        message: message.into(),
    }
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn stem(name: &str) -> String {
    Path::new(&safe_file_name(name))
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned())
}

// ---- Doom WAD -------------------------------------------------------------

struct WadLump {
    name: String,
    data: Vec<u8>,
}

fn parse_wad(input: &[u8]) -> Result<(String, Vec<WadLump>), ConvertError> {
    if input.len() < 12 {
        return Err(niche_error("wad", "the WAD header is truncated"));
    }
    let magic = String::from_utf8_lossy(&input[0..4]).into_owned();
    if magic != "IWAD" && magic != "PWAD" {
        return Err(niche_error(
            "wad",
            format!("not a valid WAD file (missing IWAD/PWAD header): {magic:?}"),
        ));
    }
    let num_lumps = i32::from_le_bytes(input[4..8].try_into().expect("four bytes"));
    let dir_offset = i32::from_le_bytes(input[8..12].try_into().expect("four bytes"));
    if num_lumps < 0 || dir_offset < 0 {
        return Err(niche_error("wad", "the WAD directory is invalid"));
    }
    let num_lumps = num_lumps as usize;
    let dir_offset = dir_offset as usize;
    let mut lumps = Vec::with_capacity(num_lumps);
    for index in 0..num_lumps {
        let entry = dir_offset
            .checked_add(index * 16)
            .ok_or_else(|| niche_error("wad", "the WAD directory overflows"))?;
        let entry_bytes = input
            .get(entry..entry + 16)
            .ok_or_else(|| niche_error("wad", "the WAD directory is truncated"))?;
        let lump_offset = i32::from_le_bytes(entry_bytes[0..4].try_into().expect("four bytes"));
        let lump_size = i32::from_le_bytes(entry_bytes[4..8].try_into().expect("four bytes"));
        if lump_offset < 0 || lump_size < 0 {
            return Err(niche_error(
                "wad",
                "a WAD lump has a negative offset or size",
            ));
        }
        let name_bytes = &entry_bytes[8..16];
        let name_len = name_bytes
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(name_bytes.len());
        let name = String::from_utf8_lossy(&name_bytes[..name_len]).into_owned();
        let start = lump_offset as usize;
        let end = start
            .checked_add(lump_size as usize)
            .ok_or_else(|| niche_error("wad", "a WAD lump overflows"))?;
        let data = if lump_size > 0 {
            input
                .get(start..end)
                .ok_or_else(|| niche_error("wad", "a WAD lump is truncated"))?
                .to_vec()
        } else {
            Vec::new()
        };
        lumps.push(WadLump { name, data });
    }
    Ok((magic, lumps))
}

fn build_wad(lumps: &[WadLump], wad_type: &str) -> Vec<u8> {
    let header_size = 12usize;
    let data_size: usize = lumps.iter().map(|lump| lump.data.len()).sum();
    let dir_size = lumps.len() * 16;
    let mut output = vec![0u8; header_size + data_size + dir_size];
    let magic = if wad_type == "IWAD" { b"IWAD" } else { b"PWAD" };
    output[0..4].copy_from_slice(magic);
    output[4..8].copy_from_slice(&(lumps.len() as i32).to_le_bytes());
    output[8..12].copy_from_slice(&((header_size + data_size) as i32).to_le_bytes());
    let mut offset = header_size;
    let mut offsets = Vec::with_capacity(lumps.len());
    for lump in lumps {
        offsets.push(offset);
        output[offset..offset + lump.data.len()].copy_from_slice(&lump.data);
        offset += lump.data.len();
    }
    let mut dir_pos = header_size + data_size;
    for (index, lump) in lumps.iter().enumerate() {
        output[dir_pos..dir_pos + 4].copy_from_slice(&(offsets[index] as i32).to_le_bytes());
        output[dir_pos + 4..dir_pos + 8].copy_from_slice(&(lump.data.len() as i32).to_le_bytes());
        let name = lump.name.as_bytes();
        let length = name.len().min(8);
        output[dir_pos + 8..dir_pos + 8 + length].copy_from_slice(&name[..length]);
        dir_pos += 16;
    }
    output
}

// ---- Infinite Craft -------------------------------------------------------

fn text_to_ic(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let text = String::from_utf8_lossy(input);
    let words: Vec<&str> = text
        .split(|character: char| !(character.is_ascii_alphanumeric() || character == '\''))
        .filter(|word| !word.is_empty())
        .collect();
    let emojis = ["💧", "🔥", "🌬️", "🌍", "⚡", "❄️", "🌟", "🌈", "🌊", "🍃"];
    let items: Vec<serde_json::Value> = words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            serde_json::json!({
                "id": index,
                "text": word,
                "emoji": emojis[index % emojis.len()],
            })
        })
        .collect();
    let json = serde_json::json!({
        "name": "Save 1",
        "version": "1.0",
        "created": now_millis(),
        "updated": 0,
        "instances": [],
        "items": items,
    });
    let bytes = serde_json::to_vec_pretty(&json)?;
    gzip_bytes(&bytes, None)
}

// ---- ULTRAKILL CyberGrind -------------------------------------------------

fn image_to_cgp(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let image = image::load_from_memory(input)
        .map_err(|error| niche_error("cgp", format!("could not decode the image: {error}")))?;
    let resized = image::imageops::resize(
        &image.to_rgba8(),
        16,
        16,
        image::imageops::FilterType::Triangle,
    );
    let pixels = resized.as_raw();
    let mut heights = Vec::with_capacity(256);
    let mut reds: Vec<(usize, u8)> = Vec::new();
    let mut greens: Vec<(usize, u8)> = Vec::new();
    let mut blues: Vec<(usize, u8)> = Vec::new();
    for index in 0..256 {
        let r = pixels[index * 4];
        let g = pixels[index * 4 + 1];
        let b = pixels[index * 4 + 2];
        let grayscale = 0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b);
        let height = (grayscale / 255.0 * 10.0).round() as u8;
        heights.push(height);
        reds.push((index, r));
        greens.push((index, g));
        blues.push((index, b));
    }
    reds.sort_by_key(|a| std::cmp::Reverse(a.1));
    reds.truncate(5);
    let mut used: BTreeSet<usize> = reds.iter().map(|(index, _)| *index).collect();
    greens.sort_by_key(|a| std::cmp::Reverse(a.1));
    greens.retain(|(index, _)| !used.contains(index));
    greens.truncate(5);
    for (index, _) in &greens {
        used.insert(*index);
    }
    blues.sort_by_key(|a| std::cmp::Reverse(a.1));
    blues.retain(|(index, _)| !used.contains(index));
    blues.truncate(5);
    let red_set: BTreeSet<usize> = reds.iter().map(|(index, _)| *index).collect();
    let green_set: BTreeSet<usize> = greens.iter().map(|(index, _)| *index).collect();
    let blue_set: BTreeSet<usize> = blues.iter().map(|(index, _)| *index).collect();
    let mut cyber_heights = String::new();
    let mut enemy_thing = String::new();
    for (index, height) in heights.iter().enumerate() {
        if index > 0 && index % 16 == 0 {
            cyber_heights.push('\n');
            enemy_thing.push('\n');
        }
        if *height >= 10 {
            cyber_heights.push_str(&format!("({height})"));
        } else {
            cyber_heights.push_str(&height.to_string());
        }
        enemy_thing.push(if blue_set.contains(&index) {
            'H'
        } else if green_set.contains(&index) {
            'n'
        } else if red_set.contains(&index) {
            'p'
        } else {
            '0'
        });
    }
    Ok(format!("{cyber_heights}\n\n{enemy_thing}").into_bytes())
}

// ---- iCalendar image ------------------------------------------------------

const ICS_COLS: usize = 4;
const ICS_SPACING: i64 = 15;
const ICS_ROWS: usize = 95;
const ICS_WIDTH: usize = 28;
const ICS_SHADES: [(&str, f64); 5] = [
    ("⠀⠀⠀⠀⠀⠀⠀⠀⠀", 57.17),
    ("░░░░░░░░", 53.43),
    ("▒▒▒▒▒▒▒▒", 49.23),
    ("▓▓▓▓▓▓▓▓", 32.48),
    ("████████", 5.88),
];
const ICS_WEEKDAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];

fn linear_table() -> [f64; 256] {
    let mut table = [0.0f64; 256];
    for (index, value) in table.iter_mut().enumerate() {
        let v = index as f64 / 255.0;
        *value = if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        };
    }
    table
}

fn span(i: usize, n: usize, pixels: usize) -> (usize, usize) {
    let start = (i * pixels) / n;
    let end = (((i + 1) * pixels) / n).max(start + 1);
    (start, end.min(pixels))
}

fn cell_lightness(rgba: &[u8], width: usize, height: usize) -> Vec<f64> {
    let linear = linear_table();
    let mut lightness = vec![0.0f64; ICS_ROWS * ICS_WIDTH];
    for row in 0..ICS_ROWS {
        let (y0, y1) = span(row, ICS_ROWS, height);
        for column in 0..ICS_WIDTH {
            let (x0, x1) = span(column, ICS_WIDTH, width);
            let mut sum = 0.0f64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let pixel = (y * width + x) * 4;
                    sum += 0.2126 * linear[usize::from(rgba[pixel])]
                        + 0.7152 * linear[usize::from(rgba[pixel + 1])]
                        + 0.0722 * linear[usize::from(rgba[pixel + 2])];
                }
            }
            let lum = sum / ((y1 - y0) * (x1 - x0)) as f64;
            lightness[row * ICS_WIDTH + column] = if lum > 216.0 / 24389.0 {
                116.0 * lum.cbrt() - 16.0
            } else {
                (24389.0 / 27.0) * lum
            };
        }
    }
    lightness
}

fn shade_levels(frames: &[Vec<f64>]) -> Vec<Vec<i8>> {
    let mut counts = vec![0u32; 100_001];
    for frame in frames {
        for value in frame {
            let bin = (value * 1000.0).round().clamp(0.0, 100_000.0) as usize;
            counts[bin] += 1;
        }
    }
    let total = frames.len() * ICS_ROWS * ICS_WIDTH;
    let percentile = |p: f64| -> f64 {
        let rank = (p * (total as f64 - 1.0)).round() as u64;
        let mut seen = 0u64;
        for (bin, count) in counts.iter().enumerate() {
            seen += u64::from(*count);
            if seen > rank {
                return bin as f64 / 1000.0;
            }
        }
        100.0
    };
    let mut lo = percentile(0.025);
    let mut hi = percentile(0.955);
    if hi - lo < 1.0 {
        lo = 0.0;
        hi = 100.0;
    }
    let dark = ICS_SHADES[ICS_SHADES.len() - 1].1;
    let light = ICS_SHADES[0].1;
    frames
        .iter()
        .map(|frame| {
            let mut lightness: Vec<f64> = frame
                .iter()
                .map(|value| {
                    let t = ((value.clamp(lo, hi) - lo) / (hi - lo)).powf(1.3);
                    dark + t * (light - dark)
                })
                .collect();
            let mut levels = vec![0i8; lightness.len()];
            for index in 0..lightness.len() {
                let column = index % ICS_WIDTH;
                let value = lightness[index];
                let mut best = 0usize;
                for (candidate, shade) in ICS_SHADES.iter().enumerate().skip(1) {
                    if (shade.1 - value).abs() < (ICS_SHADES[best].1 - value).abs() {
                        best = candidate;
                    }
                }
                levels[index] = best as i8;
                let error = value - ICS_SHADES[best].1;
                if column + 1 < ICS_WIDTH {
                    lightness[index + 1] += error * 7.0 / 16.0;
                }
                if index + ICS_WIDTH < lightness.len() {
                    if column > 0 {
                        lightness[index + ICS_WIDTH - 1] += error * 3.0 / 16.0;
                    }
                    lightness[index + ICS_WIDTH] += error * 5.0 / 16.0;
                    if column + 1 < ICS_WIDTH {
                        lightness[index + ICS_WIDTH + 1] += error / 16.0;
                    }
                }
            }
            levels
        })
        .collect()
}

fn ics_rule(run: &[usize], first_weekday: usize, weekly: bool) -> String {
    if run.len() == 1 {
        return String::new();
    }
    if weekly {
        let distinct: BTreeSet<usize> = run.iter().map(|day| day % 7).collect();
        if distinct.len() > 1 {
            let days: BTreeSet<&str> = run
                .iter()
                .map(|day| ICS_WEEKDAYS[(first_weekday + day) % 7])
                .collect();
            return format!(
                "FREQ=WEEKLY;BYDAY={};COUNT={}",
                days.into_iter().collect::<Vec<_>>().join(","),
                run.len()
            );
        }
    }
    let step = run[1] - run[0];
    if step == 7 {
        format!("FREQ=WEEKLY;COUNT={}", run.len())
    } else if step == 1 {
        format!("FREQ=DAILY;COUNT={}", run.len())
    } else {
        format!("FREQ=DAILY;INTERVAL={step};COUNT={}", run.len())
    }
}

fn consider_run(
    run: Vec<usize>,
    weekly: bool,
    first_weekday: usize,
    best_run: &mut Vec<usize>,
    best_rule: &mut String,
) {
    if run.len() < best_run.len() {
        return;
    }
    let text = ics_rule(&run, first_weekday, weekly);
    if run.len() > best_run.len() || text.len() < best_rule.len() {
        *best_run = run;
        *best_rule = text;
    }
}

fn ics_series(days: &[usize], first_weekday: usize) -> Vec<(Vec<usize>, String)> {
    let mut left: BTreeSet<usize> = days.iter().copied().collect();
    let Some(last) = days.last().copied() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for first in days {
        if !left.contains(first) {
            continue;
        }
        let mut best_run = vec![*first];
        let mut best_rule = String::new();
        for next in left.iter().copied() {
            if next == *first {
                continue;
            }
            let step = next - *first;
            if (last - *first) / step + 1 < best_run.len() {
                break;
            }
            let mut n = 2usize;
            while left.contains(&(*first + n * step)) {
                n += 1;
            }
            if n < best_run.len() {
                continue;
            }
            consider_run(
                (0..n).map(|index| *first + index * step).collect(),
                false,
                first_weekday,
                &mut best_run,
                &mut best_rule,
            );
        }
        let mut pattern = BTreeSet::new();
        for day in *first..*first + 7 {
            if left.contains(&day) {
                pattern.insert(day % 7);
            }
        }
        let mut weekly = Vec::new();
        let mut day = *first;
        while !pattern.contains(&(day % 7)) || left.contains(&day) {
            if pattern.contains(&(day % 7)) {
                weekly.push(day);
            }
            day += 1;
            if day > last + 7 {
                break;
            }
        }
        consider_run(weekly, true, first_weekday, &mut best_run, &mut best_rule);
        for day in &best_run {
            left.remove(day);
        }
        out.push((best_run, best_rule));
    }
    out
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn format_ics_time(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = time / 3600;
    let minute = (time % 3600) / 60;
    let second = time % 60;
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}")
}

fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if value == 0 {
        return "0".to_owned();
    }
    let mut chars = Vec::new();
    while value > 0 {
        chars.push(DIGITS[(value % 36) as usize] as char);
        value /= 36;
    }
    chars.reverse();
    chars.into_iter().collect()
}

fn image_to_ics(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let image = image::load_from_memory(input)
        .map_err(|error| niche_error("ics", format!("could not decode the image: {error}")))?
        .to_rgba8();
    let width = image.width() as usize;
    let height = image.height() as usize;
    if width == 0 || height == 0 {
        return Err(niche_error("ics", "the image is empty"));
    }
    let lightness = cell_lightness(image.as_raw(), width, height);
    let weeks = shade_levels(&[lightness]);
    let now = now_millis();
    let days_since_epoch = (now / 86_400_000) as i64;
    let weekday = (days_since_epoch + 4).rem_euclid(7);
    let first_day = (days_since_epoch - weekday) * 86_400;
    let first_weekday = ((weekday + 6) % 7) as usize;
    let id = base36(now.saturating_sub(1_767_225_600_000));
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (week, levels) in weeks.iter().enumerate() {
        for (index, level) in levels.iter().enumerate() {
            let row = index / ICS_WIDTH;
            let column = index % ICS_WIDTH;
            let key = (row * ICS_COLS + (column % ICS_COLS)) * ICS_SHADES.len() + *level as usize;
            groups
                .entry(key)
                .or_default()
                .push(week * 7 + column / ICS_COLS);
        }
    }
    let mut events: Vec<(i64, usize, String)> = Vec::new();
    for (key, days) in &groups {
        let shade = key % ICS_SHADES.len();
        let pixel = (key - shade) / ICS_SHADES.len();
        let minute = ((pixel / ICS_COLS) as i64) * ICS_SPACING + (pixel % ICS_COLS) as i64;
        for (run, rule) in ics_series(days, first_weekday) {
            events.push((run[0] as i64 * 1440 + minute, shade, rule));
        }
    }
    events.sort_by_key(|(start, _, _)| *start);
    let mut body = String::new();
    for (index, (start, shade, rule)) in events.iter().enumerate() {
        let time = format_ics_time(first_day + start * 60);
        body.push_str("BEGIN:VEVENT\n");
        body.push_str(&format!("UID:{id}{}\n", base36(index as u64)));
        body.push_str(&format!("DTSTART:{time}\n"));
        body.push_str(&format!("DURATION:PT{ICS_SPACING}M\n"));
        if !rule.is_empty() {
            body.push_str(&format!("RRULE:{rule}\n"));
        }
        body.push_str(&format!("SUMMARY:{}\n", ICS_SHADES[*shade].0));
        body.push_str("END:VEVENT\n\n");
    }
    let text = format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//convert//imageToIcs//EN\n{body}END:VCALENDAR\n"
    );
    Ok(text.into_bytes())
}

// ---- EXE to BAT -----------------------------------------------------------

fn exe_to_bat(input_name: &str, input: &[u8]) -> Vec<u8> {
    let exe_name = stem(input_name);
    let escaped_name = exe_name.replace('%', "%%");
    let payload = base64_encode(input);
    let text = format!(
        "@echo off\nsetlocal\n\n:: Auto-generated EXE-embedded batch\n:: Reconstructs and runs {exe_name}\n\nset \"outExe=%TEMP%\\\\{escaped_name}.exe\"\nset \"b64file=%TEMP%\\\\payload.b64\"\nset \"selfBat=%~f0\"\n\necho Extracting payload to %b64file%...\n\n:: Clean up existing files\nif exist \"%b64file%\" del \"%b64file%\"\nif exist \"%outExe%\" del \"%outExe%\"\n\n:: Fast extraction using PowerShell\n:: Paths go through the environment, so quotes in them cannot break the PowerShell command\npowershell -NoProfile -Command \"$lines = Get-Content -LiteralPath $env:selfBat; $start = $lines.IndexOf('-----BEGIN PAYLOAD-----') + 1; $end = $lines.IndexOf('-----END PAYLOAD-----'); $payload = $lines[$start..($end-1)]; Set-Content -LiteralPath $env:b64file -Value $payload -Encoding ASCII\"\n\n:: Debug: Check if payload was extracted\nif exist \"%b64file%\" (\n  echo Payload extracted successfully\n  for %%i in (\"%b64file%\") do echo Payload size: %%~zi bytes\n) else (\n  echo ERROR: Payload extraction failed\n  exit /b 1\n)\n\necho Decoding using certutil...\ncertutil -decode \"%b64file%\" \"%outExe%\"\n\n:: Debug: Check certutil result\nif %errorlevel% equ 0 (\n  echo Certutil decoding successful\n) else (\n  echo ERROR: Certutil failed with error code %errorlevel%\n  echo Checking payload content...\n  type \"%b64file%\" | find /C \"TV\" >nul\n  if errorlevel 1 (\n    echo ERROR: Payload does not appear to be valid base64\n  ) else (\n    echo Payload appears to be base64 but certutil failed\n  )\n)\n\nif exist \"%outExe%\" (\n  echo Running %outExe%...\n  start \"\" \"%outExe%\"\n) else (\n  echo ERROR: reconstruction failed.\n)\n\nexit /b 0\n\n-----BEGIN PAYLOAD-----\n{payload}\n-----END PAYLOAD-----\n"
    );
    text.into_bytes()
}

// ---- Bunburrows level -----------------------------------------------------

const COLOR_WALKABLE: [u8; 3] = [0, 0, 0];
const COLOR_BREAKABLE: [u8; 3] = [98, 135, 64];
const COLOR_UNBREAKABLE: [u8; 3] = [46, 76, 24];
const COLOR_BUNNY: [u8; 3] = [255, 255, 255];

fn level_to_png(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    let text = String::from_utf8_lossy(input);
    let tiles: Vec<&str> = text
        .split(|character: char| character.is_whitespace() || matches!(character, ',' | ';' | ':'))
        .filter(|token| !token.is_empty())
        .collect();
    let tiles_wide = 15usize;
    let tiles_high = 9usize;
    if tiles.len() < tiles_wide * tiles_high {
        return Err(niche_error(
            "level",
            format!("invalid level file produced bad length: {}", tiles.len()),
        ));
    }
    let scale = 5usize;
    let width = tiles_wide * scale;
    let height = tiles_high * scale;
    let mut rgba = Vec::with_capacity(width * height * 4);
    for index in 0..width * height {
        let x = index % width;
        let y = index / width;
        let tile_x = x / scale;
        let tile_y = y / scale;
        let px = x % scale;
        let py = y % scale;
        let tile = tiles[tile_y * tiles_wide + tile_x];
        let tail = tile.get(2..).unwrap_or("");
        let mut color = COLOR_BUNNY;
        let diagonal = (px == 1 && py == 0)
            || (px == 0 && py == 1)
            || (px == 4 && py == 2)
            || (px == 3 && py == 3)
            || (px == 2 && py == 4);
        if tile.starts_with('T') {
            color = COLOR_WALKABLE;
            if tail.contains('B') {
                if px + (py % 2) == 0 {
                    color = COLOR_UNBREAKABLE;
                }
            } else {
                if tail.contains('K') && diagonal {
                    color = COLOR_UNBREAKABLE;
                }
                if tail.contains('T') {
                    if diagonal {
                        color = COLOR_UNBREAKABLE;
                    }
                } else if tail.contains('C') {
                    if px == 3 && py == 1 {
                        color = COLOR_UNBREAKABLE;
                    }
                    if (px == 2 && py == 2) || (px == 1 && py == 3) {
                        color = COLOR_BUNNY;
                    }
                }
            }
        } else if tile.starts_with('W') {
            color = COLOR_BREAKABLE;
            if tail.contains('U') && px == 2 && (0..=2).contains(&py) {
                color = COLOR_WALKABLE;
            }
            if tail.contains('D') && px == 2 && (2..=4).contains(&py) {
                color = COLOR_WALKABLE;
            }
            if tail.contains('L') && py == 2 && (0..=2).contains(&px) {
                color = COLOR_WALKABLE;
            }
            if tail.contains('R') && py == 2 && (2..=4).contains(&px) {
                color = COLOR_WALKABLE;
            }
        } else if tile.starts_with('B') {
            color = COLOR_WALKABLE;
            if tail.contains('K') && diagonal {
                color = COLOR_UNBREAKABLE;
            }
            if tail.contains('B') && px + (py % 2) == 0 {
                color = COLOR_UNBREAKABLE;
            }
            if px != 0 && px != 4 && py != 0 && py != 4 && !(px == 2 && py == 1) {
                color = COLOR_BUNNY;
            }
        } else if tile.starts_with('R') {
            color = COLOR_UNBREAKABLE;
            if tail.contains('U') && px == 2 && (0..=2).contains(&py) {
                color = COLOR_WALKABLE;
            }
            if tail.contains('D') && px == 2 && (2..=4).contains(&py) {
                color = COLOR_WALKABLE;
            }
            if tail.contains('L') && py == 2 && (0..=2).contains(&px) {
                color = COLOR_WALKABLE;
            }
            if tile.get(1..).unwrap_or("").contains('R') && py == 2 && (2..=4).contains(&px) {
                color = COLOR_WALKABLE;
            }
        } else if tile.starts_with('E') {
            color = COLOR_WALKABLE;
            if ((py == 1 || py == 3) && (1..=3).contains(&px)) || (py == 2 && (px == 0 || px == 4))
            {
                color = COLOR_BUNNY;
            }
        } else if tile.starts_with('S') {
            color = COLOR_WALKABLE;
            if tail.contains('B') {
                if px + (py % 2) == 0 {
                    color = COLOR_UNBREAKABLE;
                }
            } else if tail.contains('K') && diagonal {
                color = COLOR_UNBREAKABLE;
            }
            if ((py == 1 || py == 3) && (px == 1 || px == 3))
                || (py == 2 && (px == 0 || px == 2 || px == 4))
            {
                color = COLOR_BUNNY;
            }
        } else if tile.starts_with('!') {
            color = COLOR_BUNNY;
            if py == 0 && (px == 0 || px == 4) {
                color = COLOR_WALKABLE;
            }
            if px == 1 || px == 3 || py == 2 || py == 3 || py == 4 {
                color = COLOR_UNBREAKABLE;
            }
        }
        rgba.extend_from_slice(&[color[0], color[1], color[2], 255]);
    }
    let image = image::RgbaImage::from_raw(width as u32, height as u32, rgba)
        .ok_or_else(|| niche_error("level", "could not build the level image"))?;
    let mut output = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut output), image::ImageFormat::Png)
        .map_err(|error| niche_error("level", format!("could not encode the PNG: {error}")))?;
    Ok(output)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "wad" && target == OutputFormat::Wad {
        let (wad_type, lumps) = parse_wad(input)?;
        let bytes = build_wad(&lumps, &wad_type);
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "txt" && target == OutputFormat::Ic {
        let bytes = text_to_ic(input)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "png" && target == OutputFormat::Cgp {
        let bytes = image_to_cgp(input)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "png" && target == OutputFormat::Ics {
        let bytes = image_to_ics(input)?;
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "exe" && target == OutputFormat::Bat {
        let bytes = exe_to_bat(input_name, input);
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if extension == "level" && target == OutputFormat::Png {
        let bytes = level_to_png(input)?;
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

    #[test]
    fn wad_round_trips() {
        let wad = build_wad(
            &[
                WadLump {
                    name: "THINGS".to_owned(),
                    data: vec![1, 2, 3, 4],
                },
                WadLump {
                    name: "LINEDEFS".to_owned(),
                    data: vec![5, 6],
                },
            ],
            "PWAD",
        );
        let files = try_convert(
            "map.wad",
            &wad,
            "wad",
            OutputFormat::Wad,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(files[0].bytes, wad);
    }

    #[test]
    fn text_becomes_an_infinite_craft_save() {
        let files = try_convert(
            "words.txt",
            b"water fire earth",
            "txt",
            OutputFormat::Ic,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        let json = crate::archive::gunzip_bytes(&files[0].bytes).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value["items"].as_array().unwrap().len(), 3);
        assert_eq!(value["items"][0]["text"], "water");
    }

    #[test]
    fn png_becomes_a_cybergrind_pattern() {
        let image = image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 255, 255, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let files = try_convert(
            "icon.png",
            &png,
            "png",
            OutputFormat::Cgp,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        let text = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(text.contains("(10)"), "{text}");
        assert!(text.contains('p'), "{text}");
    }

    #[test]
    fn png_becomes_an_ics_calendar() {
        let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 255, 255, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let files = try_convert(
            "photo.png",
            &png,
            "png",
            OutputFormat::Ics,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        let text = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(text.starts_with("BEGIN:VCALENDAR\nVERSION:2.0\n"), "{text}");
        assert!(text.contains("BEGIN:VEVENT"), "{text}");
    }

    #[test]
    fn exe_becomes_a_base64_batch_wrapper() {
        let files = try_convert(
            "tool.exe",
            b"MZfake",
            "exe",
            OutputFormat::Bat,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        let text = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(text.contains("-----BEGIN PAYLOAD-----"), "{text}");
        assert!(text.contains("TVpmYWtl"), "{text}");
    }

    #[test]
    fn level_becomes_a_png() {
        let level = vec!["T"; 15 * 9].join(" ");
        let files = try_convert(
            "level.level",
            level.as_bytes(),
            "level",
            OutputFormat::Png,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        let image = image::load_from_memory(&files[0].bytes).unwrap();
        assert_eq!((image.width(), image.height()), (75, 45));
    }
}

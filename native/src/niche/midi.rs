// SPDX-License-Identifier: GPL-2.0-or-later

//! MIDI, RTTTL, GRUB init tunes and MusicXML.
//!
//! MIDI files are parsed with `midly`; the event table, RTTTL and GRUB
//! conversions, the MusicXML-to-MIDI reader and the piano-roll/spectrogram
//! image pair follow the website's `midiCodec` and `vexFlow` handlers.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::{output_name, safe_file_name};
use midly::{MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use std::io::{Cursor, Read};
use std::path::Path;

const TICKS_PER_BEAT: u32 = 480;

#[derive(Clone, Debug, PartialEq)]
enum EventKind {
    NoteOn {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    NoteOff {
        channel: u8,
        note: u8,
        velocity: u8,
    },
    ProgramChange {
        channel: u8,
        program: u8,
    },
    ControlChange {
        channel: u8,
        controller: u8,
        value: u8,
    },
    Tempo {
        tempo: u32,
    },
    EndOfTrack,
}

#[derive(Clone, Debug, PartialEq)]
struct Event {
    tick: u64,
    kind: EventKind,
}

fn midi_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Midi(message.into())
}

fn parse_midi(input: &[u8]) -> Result<(Vec<Event>, u32, f64), ConvertError> {
    let smf =
        Smf::parse(input).map_err(|error| midi_error(format!("invalid MIDI file: {error}")))?;
    let ticks_per_beat = match smf.header.timing {
        Timing::Metrical(ticks) => u32::from(ticks.as_int()).max(1),
        Timing::Timecode(..) => TICKS_PER_BEAT,
    };
    let mut events = Vec::new();
    let mut tempo = 500_000u32;
    for track in &smf.tracks {
        let mut tick = 0u64;
        for event in track {
            tick += u64::from(event.delta.as_int());
            match event.kind {
                TrackEventKind::Midi { channel, message } => {
                    let channel = channel.as_int();
                    match message {
                        MidiMessage::NoteOn { key, vel } => {
                            let note = key.as_int();
                            let velocity = vel.as_int();
                            if velocity == 0 {
                                events.push(Event {
                                    tick,
                                    kind: EventKind::NoteOff {
                                        channel,
                                        note,
                                        velocity: 0,
                                    },
                                });
                            } else {
                                events.push(Event {
                                    tick,
                                    kind: EventKind::NoteOn {
                                        channel,
                                        note,
                                        velocity,
                                    },
                                });
                            }
                        }
                        MidiMessage::NoteOff { key, vel } => events.push(Event {
                            tick,
                            kind: EventKind::NoteOff {
                                channel,
                                note: key.as_int(),
                                velocity: vel.as_int(),
                            },
                        }),
                        MidiMessage::Controller { controller, value } => events.push(Event {
                            tick,
                            kind: EventKind::ControlChange {
                                channel,
                                controller: controller.as_int(),
                                value: value.as_int(),
                            },
                        }),
                        MidiMessage::ProgramChange { program } => events.push(Event {
                            tick,
                            kind: EventKind::ProgramChange {
                                channel,
                                program: program.as_int(),
                            },
                        }),
                        _ => {}
                    }
                }
                TrackEventKind::Meta(MetaMessage::Tempo(value)) => {
                    tempo = value.as_int();
                    events.push(Event {
                        tick,
                        kind: EventKind::Tempo { tempo },
                    });
                }
                TrackEventKind::Meta(MetaMessage::EndOfTrack) => events.push(Event {
                    tick,
                    kind: EventKind::EndOfTrack,
                }),
                _ => {}
            }
        }
    }
    let bpm = 60_000_000.0 / f64::from(tempo.max(1));
    Ok((events, ticks_per_beat, bpm))
}

fn write_vlq(output: &mut Vec<u8>, mut value: u64) {
    let mut bytes = vec![(value & 0x7f) as u8];
    value >>= 7;
    while value > 0 {
        bytes.push(((value & 0x7f) as u8) | 0x80);
        value >>= 7;
    }
    bytes.reverse();
    output.extend_from_slice(&bytes);
}

fn build_midi(events: &[Event], ticks_per_beat: u32, bpm: f64) -> Vec<u8> {
    let tempo = if bpm > 0.0 {
        (60_000_000.0 / bpm).round() as u32
    } else {
        500_000
    };
    let mut sorted: Vec<&Event> = events
        .iter()
        .filter(|event| !matches!(event.kind, EventKind::Tempo { .. }))
        .collect();
    sorted.sort_by_key(|event| event.tick);
    let mut track = Vec::new();
    let mut last_tick = 0u64;
    write_vlq(&mut track, 0);
    track.extend_from_slice(&[0xff, 0x51, 0x03]);
    track.extend_from_slice(&tempo.to_be_bytes()[1..4]);
    let mut max_tick = 0u64;
    for event in sorted {
        let delta = event.tick.saturating_sub(last_tick);
        last_tick = event.tick;
        max_tick = max_tick.max(event.tick);
        match event.kind {
            EventKind::NoteOn {
                channel,
                note,
                velocity,
            } => {
                write_vlq(&mut track, delta);
                track.extend_from_slice(&[0x90 | (channel & 0x0f), note & 0x7f, velocity & 0x7f]);
            }
            EventKind::NoteOff {
                channel,
                note,
                velocity,
            } => {
                write_vlq(&mut track, delta);
                track.extend_from_slice(&[0x80 | (channel & 0x0f), note & 0x7f, velocity & 0x7f]);
            }
            EventKind::ProgramChange { channel, program } => {
                write_vlq(&mut track, delta);
                track.extend_from_slice(&[0xc0 | (channel & 0x0f), program & 0x7f]);
            }
            EventKind::ControlChange {
                channel,
                controller,
                value,
            } => {
                write_vlq(&mut track, delta);
                track.extend_from_slice(&[
                    0xb0 | (channel & 0x0f),
                    controller & 0x7f,
                    value & 0x7f,
                ]);
            }
            EventKind::EndOfTrack => {
                write_vlq(&mut track, delta);
                track.extend_from_slice(&[0xff, 0x2f, 0x00]);
            }
            EventKind::Tempo { .. } => {}
        }
    }
    if !events
        .iter()
        .any(|event| matches!(event.kind, EventKind::EndOfTrack))
    {
        write_vlq(&mut track, max_tick.saturating_sub(last_tick));
        track.extend_from_slice(&[0xff, 0x2f, 0x00]);
    }
    let mut output = Vec::with_capacity(22 + track.len());
    output.extend_from_slice(b"MThd");
    output.extend_from_slice(&6u32.to_be_bytes());
    output.extend_from_slice(&0u16.to_be_bytes());
    output.extend_from_slice(&1u16.to_be_bytes());
    output.extend_from_slice(&(ticks_per_beat as u16).to_be_bytes());
    output.extend_from_slice(b"MTrk");
    output.extend_from_slice(&(track.len() as u32).to_be_bytes());
    output.extend_from_slice(&track);
    output
}

fn add_note(
    events: &mut Vec<Event>,
    channel: u8,
    tick: u64,
    note: u8,
    duration_ticks: u64,
    velocity: u8,
) {
    events.push(Event {
        tick,
        kind: EventKind::NoteOn {
            channel,
            note,
            velocity,
        },
    });
    events.push(Event {
        tick: tick + duration_ticks.max(1),
        kind: EventKind::NoteOff {
            channel,
            note,
            velocity: 0,
        },
    });
}

fn parse_rtttl(text: &str) -> Result<(Vec<Event>, u32, f64), ConvertError> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() < 3 {
        return Err(midi_error("invalid RTTTL: expected 'name:settings:notes'"));
    }
    let mut default_duration = 4u32;
    let mut default_octave = 5u32;
    let mut bpm = 63.0f64;
    for parameter in parts[1].split(',') {
        let parameter = parameter.trim();
        if let Some((key, value)) = parameter.split_once('=') {
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim().parse::<f64>().ok();
            match (key.as_str(), value) {
                ("d", Some(value)) => default_duration = value as u32,
                ("o", Some(value)) => default_octave = value as u32,
                ("b", Some(value)) => bpm = value,
                _ => {}
            }
        }
    }
    if bpm <= 0.0 {
        bpm = 63.0;
    }
    let mut events = vec![
        Event {
            tick: 0,
            kind: EventKind::ProgramChange {
                channel: 0,
                program: 80,
            },
        },
        Event {
            tick: 0,
            kind: EventKind::ControlChange {
                channel: 0,
                controller: 73,
                value: 0,
            },
        },
        Event {
            tick: 0,
            kind: EventKind::ControlChange {
                channel: 0,
                controller: 72,
                value: 0,
            },
        },
    ];
    let mut tick = 0u64;
    let notes = parts[2..].join(":");
    for note_text in notes.split(',') {
        let token = note_text.trim();
        if token.is_empty() {
            continue;
        }
        let bytes = token.as_bytes();
        let mut position = 0usize;
        let mut duration_digits = String::new();
        while position < bytes.len() && bytes[position].is_ascii_digit() {
            duration_digits.push(bytes[position] as char);
            position += 1;
        }
        let pitch = match bytes.get(position).map(|byte| byte.to_ascii_lowercase()) {
            Some(b'p') => 'p',
            Some(byte @ b'a'..=b'g') => byte as char,
            _ => continue,
        };
        position += 1;
        let sharp = bytes.get(position) == Some(&b'#');
        if sharp {
            position += 1;
        }
        let mut octave_digits = String::new();
        while position < bytes.len() && bytes[position].is_ascii_digit() {
            octave_digits.push(bytes[position] as char);
            position += 1;
        }
        let dotted = bytes.get(position) == Some(&b'.');
        let duration_number = duration_digits
            .parse::<f64>()
            .ok()
            .filter(|value| *value > 0.0)
            .unwrap_or(f64::from(default_duration));
        let octave = octave_digits.parse::<u32>().unwrap_or(default_octave);
        let mut duration_ticks =
            ((4.0 / duration_number) * f64::from(TICKS_PER_BEAT)).round() as u64;
        if dotted {
            duration_ticks = (duration_ticks as f64 * 1.5).round() as u64;
        }
        if pitch == 'p' {
            tick += duration_ticks.max(1);
        } else {
            let semitone = match pitch {
                'c' => 0,
                'd' => 2,
                'e' => 4,
                'f' => 5,
                'g' => 7,
                'a' => 9,
                'b' => 11,
                _ => 0,
            } + i32::from(sharp);
            let note = (12 * (octave as i32 + 1) + semitone).clamp(0, 127) as u8;
            add_note(&mut events, 0, tick, note, duration_ticks, 100);
            tick += duration_ticks.max(1);
        }
    }
    events.push(Event {
        tick,
        kind: EventKind::EndOfTrack,
    });
    Ok((events, TICKS_PER_BEAT, bpm))
}

fn freq_to_midi(hz: f64) -> u8 {
    (69.0 + 12.0 * (hz / 440.0).log2())
        .round()
        .clamp(0.0, 127.0) as u8
}

fn parse_grub(text: &str) -> Result<(Vec<Event>, u32, f64), ConvertError> {
    let raw = if let Some(start) = text.find("GRUB_INIT_TUNE") {
        let rest = &text[start..];
        let after_equals = rest.find('=').map(|index| &rest[index + 1..]).unwrap_or("");
        let trimmed = after_equals.trim_start();
        let quote = trimmed
            .chars()
            .next()
            .filter(|character| *character == '"' || *character == '\'');
        match quote {
            Some(quote) => trimmed[1..].split(quote).next().unwrap_or("").to_owned(),
            None => trimmed.to_owned(),
        }
    } else {
        text.lines()
            .filter(|line| !line.trim().starts_with('#'))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut numbers = Vec::new();
    for token in raw.split_whitespace() {
        let value = token
            .parse::<f64>()
            .map_err(|_| midi_error("invalid GRUB init tune: expected numbers"))?;
        numbers.push(value);
    }
    if numbers.len() < 3 {
        return Err(midi_error(
            "invalid GRUB init tune: expected 'tempo freq dur [freq dur ...]'",
        ));
    }
    let bpm = numbers[0];
    if bpm <= 0.0 {
        return Err(midi_error("invalid GRUB init tune: tempo must be positive"));
    }
    let mut events = vec![
        Event {
            tick: 0,
            kind: EventKind::ProgramChange {
                channel: 0,
                program: 80,
            },
        },
        Event {
            tick: 0,
            kind: EventKind::ControlChange {
                channel: 0,
                controller: 73,
                value: 0,
            },
        },
        Event {
            tick: 0,
            kind: EventKind::ControlChange {
                channel: 0,
                controller: 72,
                value: 0,
            },
        },
    ];
    let mut tick = 0u64;
    let mut index = 1usize;
    while index + 1 < numbers.len() {
        let frequency = numbers[index];
        let duration_ticks = (numbers[index + 1] * f64::from(TICKS_PER_BEAT)).round() as u64;
        if frequency > 0.0 {
            add_note(
                &mut events,
                0,
                tick,
                freq_to_midi(frequency),
                duration_ticks,
                100,
            );
        }
        tick += duration_ticks.max(1);
        index += 2;
    }
    events.push(Event {
        tick,
        kind: EventKind::EndOfTrack,
    });
    Ok((events, TICKS_PER_BEAT, bpm))
}

struct MelodyNote {
    note: u8,
    duration_ticks: u64,
    rest_ticks: u64,
}

fn extract_melody(events: &[Event], ticks_per_beat: u32, bpm: f64) -> (f64, u32, Vec<MelodyNote>) {
    let mut ons: Vec<(u64, u8)> = Vec::new();
    let mut offs: Vec<(u64, u8)> = Vec::new();
    for event in events {
        match event.kind {
            EventKind::NoteOn { note, velocity, .. } if velocity > 0 => {
                ons.push((event.tick, note))
            }
            EventKind::NoteOff { note, .. } => offs.push((event.tick, note)),
            _ => {}
        }
    }
    if ons.is_empty() {
        return (bpm, ticks_per_beat, Vec::new());
    }
    let mut by_tick: std::collections::BTreeMap<u64, u8> = std::collections::BTreeMap::new();
    for (tick, note) in ons {
        let entry = by_tick.entry(tick).or_insert(note);
        if note > *entry {
            *entry = note;
        }
    }
    let selected: Vec<(u64, u8)> = by_tick.into_iter().collect();
    let mut melody = Vec::with_capacity(selected.len());
    for (index, (tick, note)) in selected.iter().enumerate() {
        let next_on = selected.get(index + 1).map(|(tick, _)| *tick);
        let mut off_tick = u64::MAX;
        for (off, off_note) in &offs {
            if *off_note == *note && *off >= *tick && *off < off_tick {
                off_tick = *off;
            }
        }
        if off_tick == u64::MAX {
            off_tick = next_on.unwrap_or(u64::MAX);
        }
        let end = match next_on {
            Some(next) => off_tick.min(next),
            None => off_tick,
        };
        let duration_ticks = if end == u64::MAX {
            1
        } else {
            end.saturating_sub(*tick).max(1)
        };
        let rest_ticks = match next_on {
            Some(next) if off_tick != u64::MAX => next.saturating_sub(off_tick),
            _ => 0,
        };
        melody.push(MelodyNote {
            note: *note,
            duration_ticks,
            rest_ticks,
        });
    }
    (bpm, ticks_per_beat, melody)
}

const RTTTL_DURATIONS: [(u32, f64); 6] = [
    (1, 4.0),
    (2, 2.0),
    (4, 1.0),
    (8, 0.5),
    (16, 0.25),
    (32, 0.125),
];

fn quantize_to_rtttl(duration_beats: f64) -> (u32, bool) {
    let mut best_code = 4u32;
    let mut best_dotted = false;
    let mut best_diff = f64::INFINITY;
    for (code, beats) in RTTTL_DURATIONS {
        for dotted in [false, true] {
            let candidate = if dotted { beats * 1.5 } else { beats };
            let diff = (candidate - duration_beats).abs();
            if diff < best_diff {
                best_diff = diff;
                best_code = code;
                best_dotted = dotted;
            }
        }
    }
    (best_code, best_dotted)
}

const RTTTL_NOTE_NAMES: [&str; 12] = [
    "c", "c#", "d", "d#", "e", "f", "f#", "g", "g#", "a", "a#", "b",
];

fn midi_note_to_rtttl(note: u8) -> (&'static str, u8) {
    let semitone = usize::from(note % 12);
    let octave = (i32::from(note) / 12 - 1).clamp(4, 7) as u8;
    (RTTTL_NOTE_NAMES[semitone], octave)
}

fn table_to_rtttl(events: &[Event], ticks_per_beat: u32, bpm: f64, name: &str) -> String {
    let song_name = name.replace(':', "");
    let (bpm, ticks_per_beat, melody) = extract_melody(events, ticks_per_beat, bpm);
    if melody.is_empty() {
        return format!("{song_name}:d=4,o=5,b=120:p");
    }
    let mut octave_counts: Vec<(u8, usize)> = Vec::new();
    let mut duration_counts: Vec<(u32, usize)> = Vec::new();
    let mut tokens: Vec<(u32, bool, &'static str, Option<u8>)> = Vec::new();
    for note in &melody {
        let beats = note.duration_ticks as f64 / f64::from(ticks_per_beat);
        let (code, dotted) = quantize_to_rtttl(beats);
        let (pname, octave) = midi_note_to_rtttl(note.note);
        match octave_counts.iter_mut().find(|(value, _)| *value == octave) {
            Some((_, count)) => *count += 1,
            None => octave_counts.push((octave, 1)),
        }
        match duration_counts.iter_mut().find(|(value, _)| *value == code) {
            Some((_, count)) => *count += 1,
            None => duration_counts.push((code, 1)),
        }
        tokens.push((code, dotted, pname, Some(octave)));
        if note.rest_ticks > 0 {
            let rest_beats = note.rest_ticks as f64 / f64::from(ticks_per_beat);
            let (rest_code, rest_dotted) = quantize_to_rtttl(rest_beats);
            match duration_counts
                .iter_mut()
                .find(|(value, _)| *value == rest_code)
            {
                Some((_, count)) => *count += 1,
                None => duration_counts.push((rest_code, 1)),
            }
            tokens.push((rest_code, rest_dotted, "p", None));
        }
    }
    let default_octave = octave_counts
        .iter()
        .max_by_key(|(_, count)| *count)
        .map(|(value, _)| *value)
        .unwrap_or(5);
    let default_duration = duration_counts
        .iter()
        .max_by_key(|(_, count)| *count)
        .map(|(value, _)| *value)
        .unwrap_or(4);
    let parts: Vec<String> = tokens
        .into_iter()
        .map(|(code, dotted, pname, octave)| {
            let mut token = String::new();
            if code != default_duration {
                token.push_str(&code.to_string());
            }
            token.push_str(pname);
            if let Some(octave) = octave {
                if octave != default_octave {
                    token.push_str(&octave.to_string());
                }
            }
            if dotted {
                token.push('.');
            }
            token
        })
        .collect();
    format!(
        "{song_name}:d={default_duration},o={default_octave},b={}:{}",
        bpm.round() as i64,
        parts.join(",")
    )
}

fn table_to_grub(events: &[Event], ticks_per_beat: u32, bpm: f64) -> String {
    let (bpm, ticks_per_beat, melody) = extract_melody(events, ticks_per_beat, bpm);
    if melody.is_empty() {
        return format!("GRUB_INIT_TUNE=\"{}\"", bpm.round() as i64);
    }
    let mut parts = vec![(bpm.round() as i64).to_string()];
    for note in melody {
        let hz = (440.0 * 2f64.powf((f64::from(note.note) - 69.0) / 12.0)).round() as i64;
        let duration = note.duration_ticks as f64 / f64::from(ticks_per_beat);
        parts.push(hz.to_string());
        parts.push(format!("{}", (duration * 10_000.0).round() / 10_000.0));
        if note.rest_ticks > 0 {
            let rest = note.rest_ticks as f64 / f64::from(ticks_per_beat);
            parts.push("0".to_owned());
            parts.push(format!("{}", (rest * 10_000.0).round() / 10_000.0));
        }
    }
    format!("GRUB_INIT_TUNE=\"{}\"", parts.join(" "))
}

fn note_rows(image_height: usize) -> Vec<Option<(usize, usize)>> {
    const SAMPLE_RATE: f64 = 34000.0;
    let mut rows = vec![None; 128];
    for (note, slot) in rows.iter_mut().enumerate().take(109).skip(21) {
        let f_center = 440.0 * 2f64.powf((note as f64 - 69.0) / 12.0);
        let f_low = 440.0 * 2f64.powf((note as f64 - 0.5 - 69.0) / 12.0);
        let f_high = 440.0 * 2f64.powf((note as f64 + 0.5 - 69.0) / 12.0);
        let j_low = (f_low * 2.0 * image_height as f64 / SAMPLE_RATE).ceil() as i64;
        let j_high = (f_high * 2.0 * image_height as f64 / SAMPLE_RATE).floor() as i64;
        let j_l = j_low.max(0);
        let j_h = j_high.min(image_height as i64 - 1);
        if j_l > j_h {
            let j = (f_center * 2.0 * image_height as f64 / SAMPLE_RATE)
                .round()
                .clamp(0.0, image_height as f64 - 1.0) as usize;
            *slot = Some((image_height - 1 - j, image_height - 1 - j));
        } else {
            *slot = Some((
                image_height - 1 - j_h as usize,
                image_height - 1 - j_l as usize,
            ));
        }
    }
    rows
}

fn png_to_midi(input: &[u8]) -> Result<Vec<Event>, ConvertError> {
    let image = image::load_from_memory(input)
        .map_err(|error| midi_error(format!("could not decode the spectrogram PNG: {error}")))?
        .to_rgba8();
    let width = image.width() as usize;
    let height = image.height() as usize;
    if width == 0 || height == 0 {
        return Err(midi_error("the spectrogram PNG is empty"));
    }
    let pixels = image.as_raw();
    const SAMPLE_RATE: f64 = 34000.0;
    const CHUNK_COLS: usize = 4;
    const MAX_POLY: usize = 12;
    const ONSET_THRESH: f64 = 0.002;
    const OFFSET_THRESH: f64 = 0.0008;
    const HOLD_CHUNKS: i32 = 2;
    const DECAY_RATIO: f64 = 0.5;
    const BPM: f64 = 120.0;
    let ticks_per_chunk = (height as f64 / SAMPLE_RATE)
        * (BPM / 60.0)
        * f64::from(TICKS_PER_BEAT)
        * CHUNK_COLS as f64;
    let rows = note_rows(height);
    let mut active: Vec<(usize, u8, i32)> = Vec::new();
    let mut events = Vec::new();
    let mut peak = 0.0f64;
    for pixel in pixels.as_chunks::<4>().0 {
        let amplitude = (f64::from(pixel[0]) + f64::from(pixel[1]) * 256.0) / 65535.0;
        peak = peak.max(amplitude);
    }
    let peak = if peak == 0.0 { 1.0 } else { peak };
    let to_velocity =
        |amplitude: f64| -> u8 { ((amplitude / peak) * 127.0).round().clamp(1.0, 127.0) as u8 };
    let mut tick_float = 0.0f64;
    let chunks = width.div_ceil(CHUNK_COLS);
    for chunk in 0..chunks {
        let x_start = chunk * CHUNK_COLS;
        let x_end = (x_start + CHUNK_COLS).min(width);
        let cols = (x_end - x_start) as f64;
        let tick = tick_float.round() as u64;
        let mut row_amps = vec![0.0f64; height];
        let mut row_peaks = vec![0.0f64; height];
        for x in x_start..x_end {
            for (row, amp) in row_amps.iter_mut().enumerate() {
                let index = (row * width + x) * 4;
                let magnitude = f64::from(pixels[index]) + (f64::from(pixels[index + 1]) * 256.0);
                let amplitude = magnitude / 65535.0;
                *amp += amplitude;
                if amplitude > row_peaks[row] {
                    row_peaks[row] = amplitude;
                }
            }
        }
        for value in &mut row_amps {
            *value /= cols;
        }
        let mut note_amps = [0.0f64; 128];
        let mut note_peaks = [0.0f64; 128];
        for note in 21..=108usize {
            if let Some((low, high)) = rows[note] {
                for row in low..=high {
                    note_amps[note] = note_amps[note].max(row_amps[row]);
                    note_peaks[note] = note_peaks[note].max(row_peaks[row]);
                }
            }
        }
        let mut candidates: Vec<usize> = (21..=108)
            .filter(|note| note_amps[*note] >= ONSET_THRESH)
            .collect();
        candidates.sort_by(|a, b| {
            note_amps[*b]
                .partial_cmp(&note_amps[*a])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let active_set: Vec<usize> = candidates.into_iter().take(MAX_POLY).collect();
        let mut index = 0usize;
        while index < active.len() {
            let (note, velocity, hold) = active[index];
            if active_set.contains(&note) && note_amps[note] >= OFFSET_THRESH {
                let new_velocity = to_velocity(note_peaks[note]);
                if f64::from(new_velocity) <= f64::from(velocity) * DECAY_RATIO {
                    events.push(Event {
                        tick,
                        kind: EventKind::NoteOff {
                            channel: 0,
                            note: note as u8,
                            velocity: 0,
                        },
                    });
                    events.push(Event {
                        tick,
                        kind: EventKind::NoteOn {
                            channel: 0,
                            note: note as u8,
                            velocity: new_velocity,
                        },
                    });
                    active[index].1 = new_velocity;
                }
                active[index].2 = HOLD_CHUNKS;
                index += 1;
            } else {
                active[index].2 = hold - 1;
                if active[index].2 <= 0 {
                    events.push(Event {
                        tick,
                        kind: EventKind::NoteOff {
                            channel: 0,
                            note: note as u8,
                            velocity: 0,
                        },
                    });
                    active.remove(index);
                } else {
                    index += 1;
                }
            }
        }
        for note in active_set {
            if !active
                .iter()
                .any(|(active_note, _, _)| *active_note == note)
            {
                let velocity = to_velocity(note_peaks[note]);
                events.push(Event {
                    tick,
                    kind: EventKind::NoteOn {
                        channel: 0,
                        note: note as u8,
                        velocity,
                    },
                });
                active.push((note, velocity, HOLD_CHUNKS));
            }
        }
        tick_float += ticks_per_chunk;
    }
    let final_tick = tick_float.round() as u64;
    for (note, _, _) in active {
        events.push(Event {
            tick: final_tick,
            kind: EventKind::NoteOff {
                channel: 0,
                note: note as u8,
                velocity: 0,
            },
        });
    }
    events.push(Event {
        tick: final_tick,
        kind: EventKind::EndOfTrack,
    });
    Ok(events)
}

fn midi_to_png(events: &[Event], ticks_per_beat: u32, bpm: f64) -> Result<Vec<u8>, ConvertError> {
    const SAMPLE_RATE: f64 = 34000.0;
    const IMAGE_HEIGHT: usize = 1024;
    let rows = note_rows(IMAGE_HEIGHT);
    let mut active: Vec<((u8, u8), u64, u8)> = Vec::new();
    let mut notes: Vec<(u8, u64, u64, u8)> = Vec::new();
    let mut max_tick = 0u64;
    for event in events {
        max_tick = max_tick.max(event.tick);
        match event.kind {
            EventKind::NoteOn {
                channel,
                note,
                velocity,
            } if velocity > 0 => {
                let key = (channel, note);
                if let Some(entry) = active
                    .iter_mut()
                    .find(|(entry_key, _, _)| *entry_key == key)
                {
                    entry.1 = event.tick;
                    entry.2 = velocity;
                } else {
                    active.push((key, event.tick, velocity));
                }
            }
            EventKind::NoteOff { channel, note, .. } => {
                let key = (channel, note);
                if let Some(position) = active
                    .iter()
                    .position(|(entry_key, _, _)| *entry_key == key)
                {
                    let (_, start_tick, velocity) = active.remove(position);
                    notes.push((note, start_tick, event.tick, velocity));
                }
            }
            _ => {}
        }
    }
    for ((_, note), start_tick, velocity) in active {
        notes.push((note, start_tick, max_tick, velocity));
    }
    let sec_per_tick = 60.0 / (bpm.max(1.0) * f64::from(ticks_per_beat));
    let cols_per_sec = SAMPLE_RATE / IMAGE_HEIGHT as f64;
    let tick_to_col = |tick: u64| tick as f64 * sec_per_tick * cols_per_sec;
    let image_width = (tick_to_col(max_tick).ceil() as usize + 1).max(1);
    let mut pixels = vec![0u8; image_width * IMAGE_HEIGHT * 4];
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    for (note, start_tick, end_tick, velocity) in notes {
        let Some((low, high)) = rows[usize::from(note)] else {
            continue;
        };
        let x_start = tick_to_col(start_tick).floor().max(0.0) as usize;
        let x_end = (tick_to_col(end_tick).ceil() as usize).min(image_width - 1);
        let magnitude = (f64::from(velocity) / 127.0 * 65535.0).floor() as u32;
        let red = (magnitude & 0xff) as u8;
        let green = ((magnitude >> 8) & 0xff) as u8;
        for x in x_start..=x_end {
            for row in low..=high {
                let index = (row * image_width + x) * 4;
                pixels[index] = red;
                pixels[index + 1] = green;
            }
        }
    }
    let image = image::RgbaImage::from_raw(image_width as u32, IMAGE_HEIGHT as u32, pixels)
        .ok_or_else(|| midi_error("could not build the piano-roll image"))?;
    let mut output = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut output), image::ImageFormat::Png)
        .map_err(|error| midi_error(format!("could not encode the piano-roll PNG: {error}")))?;
    Ok(output)
}

fn xml_tag(node: &serde_json::Value) -> &str {
    node.get("_tag")
        .and_then(|value| value.as_str())
        .unwrap_or("")
}

fn xml_children(node: &serde_json::Value) -> &[serde_json::Value] {
    node.get("_children")
        .and_then(|value| value.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn xml_elements(node: &serde_json::Value) -> impl Iterator<Item = &serde_json::Value> {
    xml_children(node)
        .iter()
        .filter(|child| child.get("_tag").is_some())
}

fn xml_text(node: &serde_json::Value) -> String {
    let mut text = String::new();
    for child in xml_children(node) {
        if let Some(value) = child.as_str() {
            text.push_str(value);
        } else if child.get("_tag").is_some() {
            text.push_str(&xml_text(child));
        }
    }
    text
}

fn xml_attr<'a>(node: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    node.get(name).and_then(|value| value.as_str())
}

fn xml_find<'a>(node: &'a serde_json::Value, tag: &str) -> Option<&'a serde_json::Value> {
    for child in xml_elements(node) {
        if xml_tag(child) == tag {
            return Some(child);
        }
        if let Some(found) = xml_find(child, tag) {
            return Some(found);
        }
    }
    None
}

fn xml_find_all<'a>(node: &'a serde_json::Value, tag: &str, out: &mut Vec<&'a serde_json::Value>) {
    for child in xml_elements(node) {
        if xml_tag(child) == tag {
            out.push(child);
        }
        xml_find_all(child, tag, out);
    }
}

fn note_to_midi(step: &str, octave: i32, alter: i32) -> i32 {
    let base = match step.to_ascii_uppercase().as_str() {
        "C" => 0,
        "D" => 2,
        "E" => 4,
        "F" => 5,
        "G" => 7,
        "A" => 9,
        "B" => 11,
        _ => 0,
    };
    base + (octave + 1) * 12 + alter
}

fn duration_ticks_of(node: &serde_json::Value, ticks_per_division: f64) -> u64 {
    let duration = xml_find(node, "duration")
        .map(|element| xml_text(element).trim().parse::<f64>().unwrap_or(0.0))
        .unwrap_or(0.0);
    (duration * ticks_per_division).round().max(0.0) as u64
}

fn musicxml_to_events(xml: &str) -> Result<(Vec<Event>, u32, f64), ConvertError> {
    let document = crate::data::xml_to_json(xml)?;
    let roots = document.as_array().cloned().unwrap_or_default();
    let root = roots
        .iter()
        .find(|node| matches!(xml_tag(node), "score-partwise" | "score-timewise"))
        .ok_or_else(|| {
            midi_error("invalid MusicXML: missing score-partwise or score-timewise element")
        })?;
    let divisions = xml_find(root, "divisions")
        .map(|element| xml_text(element).trim().parse::<f64>().unwrap_or(1.0))
        .filter(|value| *value > 0.0)
        .unwrap_or(1.0);
    let ticks_per_division = f64::from(TICKS_PER_BEAT) / divisions;
    let tempo = xml_find(root, "sound")
        .and_then(|element| xml_attr(element, "tempo"))
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| *value > 0.0)
        .unwrap_or(120.0);
    let parts: Vec<&serde_json::Value> = xml_elements(root)
        .filter(|child| xml_tag(child) == "part")
        .collect();
    if parts.is_empty() {
        return Err(midi_error("no parts found in MusicXML"));
    }
    let mut events = Vec::new();
    for (part_index, part) in parts.iter().enumerate() {
        let channel = (part_index % 16) as u8;
        if xml_find(part, "score-instrument").is_some() {
            events.push(Event {
                tick: 0,
                kind: EventKind::ProgramChange {
                    channel,
                    program: 0,
                },
            });
        }
        let mut measures = Vec::new();
        xml_find_all(part, "measure", &mut measures);
        let mut part_tick = 0u64;
        let mut last_note_start = 0u64;
        for measure in measures {
            for child in xml_elements(measure) {
                match xml_tag(child) {
                    "backup" => {
                        let ticks = duration_ticks_of(child, ticks_per_division);
                        part_tick = part_tick.saturating_sub(ticks);
                    }
                    "forward" => {
                        part_tick += duration_ticks_of(child, ticks_per_division);
                    }
                    "note" => {
                        let is_rest = xml_find(child, "rest").is_some();
                        let is_chord = xml_find(child, "chord").is_some();
                        let duration_ticks = duration_ticks_of(child, ticks_per_division);
                        let note_start = if is_chord {
                            last_note_start
                        } else {
                            last_note_start = part_tick;
                            part_tick += duration_ticks;
                            last_note_start
                        };
                        if is_rest {
                            continue;
                        }
                        let Some(pitch) = xml_find(child, "pitch") else {
                            continue;
                        };
                        let step = xml_find(pitch, "step")
                            .map(xml_text)
                            .unwrap_or_else(|| "C".to_owned());
                        let octave = xml_find(pitch, "octave")
                            .map(|element| xml_text(element).trim().parse::<i32>().unwrap_or(4))
                            .unwrap_or(4);
                        let alter = xml_find(pitch, "alter")
                            .map(|element| xml_text(element).trim().parse::<i32>().unwrap_or(0))
                            .unwrap_or(0);
                        let midi_note = note_to_midi(step.trim(), octave, alter);
                        if !(21..=127).contains(&midi_note) {
                            continue;
                        }
                        let mut velocity = 80u8;
                        if let Some(dynamics) = xml_find(child, "dynamics") {
                            for (tag, value) in [
                                ("pp", 40u8),
                                ("p", 60),
                                ("mp", 70),
                                ("mf", 85),
                                ("f", 100),
                                ("ff", 115),
                            ] {
                                if xml_find(dynamics, tag).is_some() {
                                    velocity = value;
                                    break;
                                }
                            }
                        }
                        add_note(
                            &mut events,
                            channel,
                            note_start,
                            midi_note as u8,
                            duration_ticks,
                            velocity,
                        );
                    }
                    _ => {}
                }
            }
        }
    }
    if !events
        .iter()
        .any(|event| matches!(event.kind, EventKind::NoteOn { .. }))
    {
        return Err(midi_error("no notes found in the MusicXML file"));
    }
    events.push(Event {
        tick: events.iter().map(|event| event.tick).max().unwrap_or(0),
        kind: EventKind::EndOfTrack,
    });
    Ok((events, TICKS_PER_BEAT, tempo))
}

fn read_mxl(input: &[u8]) -> Result<String, ConvertError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(input))
        .map_err(|error| midi_error(format!("could not open the MXL archive: {error}")))?;
    let mut xml_name: Option<String> = None;
    if let Ok(mut container) = archive.by_name("META-INF/container.xml") {
        let mut text = String::new();
        container.read_to_string(&mut text)?;
        if let Ok(document) = crate::data::xml_to_json(&text) {
            if let Some(roots) = document.as_array() {
                if let Some(root) = roots.first() {
                    if let Some(rootfile) = xml_find(root, "rootfile") {
                        if let Some(path) = xml_attr(rootfile, "full-path") {
                            xml_name = Some(path.to_owned());
                        }
                    }
                }
            }
        }
    }
    let names: Vec<String> = (0..archive.len())
        .filter_map(|index| {
            archive
                .by_index(index)
                .ok()
                .map(|file| file.name().to_owned())
        })
        .collect();
    let chosen = xml_name
        .filter(|name| names.iter().any(|candidate| candidate == name))
        .or_else(|| {
            names
                .iter()
                .find(|name| {
                    name.to_ascii_lowercase().ends_with(".xml")
                        && !name.contains("META-INF")
                        && !name.contains("container.xml")
                })
                .cloned()
        })
        .or_else(|| {
            names
                .iter()
                .find(|name| name.to_ascii_lowercase().ends_with(".xml"))
                .cloned()
        })
        .ok_or_else(|| midi_error("could not find a MusicXML file in the MXL archive"))?;
    let mut file = archive
        .by_name(&chosen)
        .map_err(|error| midi_error(format!("could not read {chosen}: {error}")))?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    Ok(text)
}

fn stem(name: &str) -> String {
    Path::new(&safe_file_name(name))
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "song".to_owned())
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    let is_midi_input = matches!(extension, "mid" | "rtttl" | "grub" | "musicxml" | "mxl");
    let is_midi_target = matches!(
        target,
        OutputFormat::Mid | OutputFormat::Rtttl | OutputFormat::Grub | OutputFormat::Png
    );
    if !is_midi_input && !is_midi_target {
        return Ok(None);
    }
    if extension == "png" {
        if !matches!(
            target,
            OutputFormat::Mid | OutputFormat::Rtttl | OutputFormat::Grub
        ) {
            return Ok(None);
        }
        let events = png_to_midi(input)?;
        let bytes = match target {
            OutputFormat::Mid => build_midi(&events, TICKS_PER_BEAT, 120.0),
            OutputFormat::Rtttl => {
                table_to_rtttl(&events, TICKS_PER_BEAT, 120.0, &stem(input_name)).into_bytes()
            }
            OutputFormat::Grub => table_to_grub(&events, TICKS_PER_BEAT, 120.0).into_bytes(),
            _ => unreachable!(),
        };
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]));
    }
    if !is_midi_input {
        return Ok(None);
    }
    if target == OutputFormat::Mid && extension == "mid" {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: input.to_vec(),
        }]));
    }
    if target == OutputFormat::Rtttl && extension == "rtttl" {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: input.to_vec(),
        }]));
    }
    if target == OutputFormat::Grub && extension == "grub" {
        return Ok(Some(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: input.to_vec(),
        }]));
    }
    let (events, ticks_per_beat, bpm) = match extension {
        "mid" => parse_midi(input)?,
        "rtttl" => parse_rtttl(&String::from_utf8_lossy(input))?,
        "grub" => parse_grub(&String::from_utf8_lossy(input))?,
        "musicxml" => musicxml_to_events(&String::from_utf8_lossy(input))?,
        "mxl" => musicxml_to_events(&read_mxl(input)?)?,
        _ => return Ok(None),
    };
    let bytes = match target {
        OutputFormat::Mid => build_midi(&events, ticks_per_beat, bpm),
        OutputFormat::Rtttl => {
            table_to_rtttl(&events, ticks_per_beat, bpm, &stem(input_name)).into_bytes()
        }
        OutputFormat::Grub => table_to_grub(&events, ticks_per_beat, bpm).into_bytes(),
        OutputFormat::Png => midi_to_png(&events, ticks_per_beat, bpm)?,
        _ => return Ok(None),
    };
    Ok(Some(vec![ConvertedFile {
        name: output_name(input_name, target.extension()),
        bytes,
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtttl_round_trips_through_midi() {
        let rtttl = "Test:d=4,o=5,b=120:c,8d,e2";
        let midi = try_convert("tone.rtttl", rtttl.as_bytes(), "rtttl", OutputFormat::Mid)
            .unwrap()
            .unwrap();
        assert!(midi[0].bytes.starts_with(b"MThd"));
        let back = try_convert("tone.mid", &midi[0].bytes, "mid", OutputFormat::Rtttl)
            .unwrap()
            .unwrap();
        let text = String::from_utf8(back[0].bytes.clone()).unwrap();
        assert!(text.starts_with("tone:d="), "{text}");
        assert!(text.contains("c"), "{text}");
    }

    #[test]
    fn grub_tune_converts_to_midi_and_rtttl() {
        let grub = "GRUB_INIT_TUNE=\"120 440 1 0 0.5 494 1\"";
        let midi = try_convert("tune.grub", grub.as_bytes(), "grub", OutputFormat::Mid)
            .unwrap()
            .unwrap();
        assert!(midi[0].bytes.starts_with(b"MThd"));
        let rtttl = try_convert("tune.grub", grub.as_bytes(), "grub", OutputFormat::Rtttl)
            .unwrap()
            .unwrap();
        let text = String::from_utf8(rtttl[0].bytes.clone()).unwrap();
        assert!(text.contains("b=120"), "{text}");
    }

    #[test]
    fn musicxml_converts_to_midi() {
        let xml = r#"<?xml version="1.0"?>
<score-partwise version="3.1">
  <part-list><score-part id="P1"><part-name>Piano</part-name></score-part></part-list>
  <part id="P1">
    <measure number="1">
      <attributes><divisions>1</divisions></attributes>
      <note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note>
      <note><pitch><step>E</step><octave>4</octave></pitch><duration>1</duration></note>
    </measure>
  </part>
</score-partwise>"#;
        let midi = try_convert(
            "score.musicxml",
            xml.as_bytes(),
            "musicxml",
            OutputFormat::Mid,
        )
        .unwrap()
        .unwrap();
        let (events, ticks, _) = parse_midi(&midi[0].bytes).unwrap();
        assert_eq!(ticks, 480);
        let notes: Vec<u8> = events
            .iter()
            .filter_map(|event| match event.kind {
                EventKind::NoteOn { note, .. } => Some(note),
                _ => None,
            })
            .collect();
        assert_eq!(notes, vec![60, 64]);
    }

    #[test]
    fn midi_converts_to_png_and_back() {
        let rtttl = "Test:d=4,o=5,b=120:c,e,g";
        let midi = try_convert("tone.rtttl", rtttl.as_bytes(), "rtttl", OutputFormat::Mid)
            .unwrap()
            .unwrap();
        let png = try_convert("tone.mid", &midi[0].bytes, "mid", OutputFormat::Png)
            .unwrap()
            .unwrap();
        assert!(png[0].bytes.starts_with(b"\x89PNG"));
        let back = try_convert("tone.png", &png[0].bytes, "png", OutputFormat::Mid)
            .unwrap()
            .unwrap();
        assert!(back[0].bytes.starts_with(b"MThd"));
    }
}

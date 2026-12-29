// SPDX-License-Identifier: GPL-2.0-or-later

//! Opus Magnum puzzle (`.puzzle`) and molecule (`.molecule`) formats.
//!
//! The website's `opusMagnumMain` handler parses the binary molecule and
//! puzzle containers, renders molecules as SVG, and writes molecules back.
//! This module ports those containers and the SVG renderer in pure Rust.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use crate::shared::{output_name, safe_file_name};
use std::path::Path;

fn om_error(message: impl Into<String>) -> ConvertError {
    ConvertError::Niche {
        format: "opus-magnum",
        message: message.into(),
    }
}

#[derive(Clone, Copy)]
struct Prime {
    element: u8,
    x: u8,
    y: u8,
}

#[derive(Clone, Copy)]
struct Bond {
    bond_type: u8,
    source_x: u8,
    source_y: u8,
    destination_x: u8,
    destination_y: u8,
}

#[derive(Clone, Default)]
struct Molecule {
    primes: Vec<Prime>,
    bonds: Vec<Bond>,
}

struct Puzzle {
    name: String,
    reagents: Vec<Molecule>,
    products: Vec<Molecule>,
}

fn read_u32(bytes: &[u8], position: &mut usize) -> Result<u32, ConvertError> {
    let slice = bytes
        .get(*position..*position + 4)
        .ok_or_else(|| om_error("the file is truncated"))?;
    *position += 4;
    Ok(u32::from_le_bytes(slice.try_into().expect("four bytes")))
}

fn parse_molecule_at(bytes: &[u8], position: &mut usize) -> Result<Molecule, ConvertError> {
    let prime_count = read_u32(bytes, position)? as usize;
    let mut primes = Vec::with_capacity(prime_count.min(4096));
    for _ in 0..prime_count {
        let slice = bytes
            .get(*position..*position + 3)
            .ok_or_else(|| om_error("the molecule is truncated"))?;
        *position += 3;
        primes.push(Prime {
            element: slice[0],
            x: slice[1],
            y: slice[2],
        });
    }
    let bond_count = read_u32(bytes, position)? as usize;
    let mut bonds = Vec::with_capacity(bond_count.min(4096));
    for _ in 0..bond_count {
        let slice = bytes
            .get(*position..*position + 5)
            .ok_or_else(|| om_error("the molecule is truncated"))?;
        *position += 5;
        bonds.push(Bond {
            bond_type: slice[0],
            source_x: slice[1],
            source_y: slice[2],
            destination_x: slice[3],
            destination_y: slice[4],
        });
    }
    Ok(Molecule { primes, bonds })
}

fn parse_molecule(bytes: &[u8]) -> Result<Molecule, ConvertError> {
    let mut position = 0;
    parse_molecule_at(bytes, &mut position)
}

fn serialize_molecule(molecule: &Molecule) -> Result<Vec<u8>, ConvertError> {
    let mut output = Vec::new();
    output.extend_from_slice(&(molecule.primes.len() as u32).to_le_bytes());
    for prime in &molecule.primes {
        if !(1..=16).contains(&prime.element) {
            return Err(om_error(format!(
                "Error, invalid prime ({})",
                prime.element
            )));
        }
        output.push(prime.element);
        output.push(prime.x);
        output.push(prime.y);
    }
    output.extend_from_slice(&(molecule.bonds.len() as u32).to_le_bytes());
    for bond in &molecule.bonds {
        if bond.bond_type == 0 {
            return Err(om_error("Error, null bond."));
        }
        if bond.bond_type & 0x08 != 0 && bond.bond_type & 0x07 != 0 {
            return Err(om_error(
                "Error, normal bond and triplex bond cannot coexist.",
            ));
        }
        output.push(bond.bond_type);
        output.push(bond.source_x);
        output.push(bond.source_y);
        output.push(bond.destination_x);
        output.push(bond.destination_y);
    }
    Ok(output)
}

fn parse_puzzle(bytes: &[u8]) -> Result<Puzzle, ConvertError> {
    if bytes.len() < 5 {
        return Err(om_error("the puzzle file is truncated"));
    }
    let mut position = 4;
    let name_length = bytes[position] as usize;
    position += 1;
    let name_bytes = bytes
        .get(position..position + name_length)
        .ok_or_else(|| om_error("the puzzle name is truncated"))?;
    let name = String::from_utf8_lossy(name_bytes).into_owned();
    position += name_length + 16;
    if position > bytes.len() {
        return Err(om_error("the puzzle header is truncated"));
    }
    let reagent_count = read_u32(bytes, &mut position)? as usize;
    let mut reagents = Vec::with_capacity(reagent_count.min(256));
    for _ in 0..reagent_count {
        reagents.push(parse_molecule_at(bytes, &mut position)?);
    }
    let product_count = read_u32(bytes, &mut position)? as usize;
    let mut products = Vec::with_capacity(product_count.min(256));
    for _ in 0..product_count {
        products.push(parse_molecule_at(bytes, &mut position)?);
    }
    Ok(Puzzle {
        name,
        reagents,
        products,
    })
}

fn serialize_puzzle(puzzle: &Puzzle) -> Result<Vec<u8>, ConvertError> {
    let mut output = Vec::new();
    output.extend_from_slice(&[0x02, 0x00, 0x00, 0x00]);
    let mut name = puzzle.name.as_bytes().to_vec();
    while name.len() > 255 {
        name.pop();
    }
    output.push(name.len() as u8);
    output.extend_from_slice(&name);
    output.extend_from_slice(&[0u8; 8]);
    output.extend_from_slice(&[0x0f, 0x17, 0xc0, 0x07, 0x00, 0x00, 0x00, 0x00]);
    output.extend_from_slice(&(puzzle.reagents.len() as u32).to_le_bytes());
    for reagent in &puzzle.reagents {
        output.extend_from_slice(&serialize_molecule(reagent)?);
    }
    output.extend_from_slice(&(puzzle.products.len() as u32).to_le_bytes());
    for product in &puzzle.products {
        output.extend_from_slice(&serialize_molecule(product)?);
    }
    Ok(output)
}

fn read_two_complement(value: u8) -> i32 {
    if value >= 128 {
        i32::from(value) - 256
    } else {
        i32::from(value)
    }
}

fn element_symbol(element: u8) -> &'static str {
    match element {
        1 => "🜔",
        2 => "🜁",
        3 => "🜃",
        4 => "🜂",
        5 => "🜄",
        6 => "☿",
        7 => "☉",
        8 => "☽",
        9 => "♀",
        10 => "♂",
        11 => "♃",
        12 => "♄",
        13 => "🜍",
        14 => "🜞",
        15 => "...",
        16 => "✶",
        _ => "",
    }
}

fn element_color(element: u8) -> &'static str {
    match element {
        1 => "rgb(163, 151, 112)",
        2 => "rgb(179, 242, 244)",
        3 => "rgb(175, 220, 2)",
        4 => "rgb(254, 117, 22)",
        5 => "rgb(43, 104, 108)",
        6 => "rgb(187, 181, 162)",
        7 => "rgb(154, 96, 31)",
        8 => "rgb(166, 164, 160)",
        9 => "rgb(129, 72, 55)",
        10 => "rgb(80, 65, 61)",
        11 => "rgb(176, 173, 140)",
        12 => "rgb(149, 167, 168)",
        13 => "rgb(197, 173, 154)",
        14 => "rgb(58, 56, 41)",
        15 => "rgb(136, 136, 136)",
        16 => "rgb(10, 9, 17)",
        _ => "rgb(0, 0, 0)",
    }
}

fn render_molecule_svg(molecule: &Molecule) -> Result<String, ConvertError> {
    let radius = 50.0_f64;
    let spacing_factor = 2.25_f64;
    let scale = radius * spacing_factor;
    let mut body = String::new();

    for bond in &molecule.bonds {
        if bond.bond_type == 0 {
            return Err(om_error("Error, null bond."));
        }
        if bond.bond_type & 0x08 != 0 && bond.bond_type & 0x07 != 0 {
            return Err(om_error(
                "Error, triplex bond and normal bond cannot coexist.",
            ));
        }
        let source_x = f64::from(read_two_complement(bond.source_x));
        let source_y = -f64::from(read_two_complement(bond.source_y));
        let destination_x = f64::from(read_two_complement(bond.destination_x));
        let destination_y = -f64::from(read_two_complement(bond.destination_y));
        let source_x = (source_x - 0.5 * source_y) * scale;
        let source_y = source_y * scale;
        let destination_x = (destination_x - 0.5 * destination_y) * scale;
        let destination_y = destination_y * scale;
        let line = |color: &str, width: f64| {
            format!(
                "\n    <line stroke='{color}' x1='{source_x}' y1='{source_y}' x2='{destination_x}' y2='{destination_y}' stroke-width='{width}'/>"
            )
        };
        if bond.bond_type & 0x08 != 0 {
            body.push_str(&line("black", radius * 0.2));
        }
        if bond.bond_type & 0x04 != 0 {
            body.push_str(&line("red", radius * 0.4));
            body.push('\n');
        }
        if bond.bond_type & 0x02 != 0 {
            body.push_str(&line("black", radius * 0.2));
            body.push('\n');
        }
        if bond.bond_type & 0x01 != 0 {
            body.push_str(&line("yellow", radius * 0.1));
        }
    }

    let mut leftmost = f64::INFINITY;
    let mut upmost = f64::INFINITY;
    let mut rightmost = f64::NEG_INFINITY;
    let mut downmost = f64::NEG_INFINITY;
    for prime in &molecule.primes {
        if !(1..=16).contains(&prime.element) {
            return Err(om_error(format!(
                "Error, invalid prime ({})",
                prime.element
            )));
        }
        let x = f64::from(read_two_complement(prime.x));
        let y = -f64::from(read_two_complement(prime.y));
        let x = (x - 0.5 * y) * scale;
        let y = y * scale;
        body.push_str(&format!(
            "\n    <circle cx='{x}' cy='{y}' fill='black' r='{radius}'/>"
        ));
        body.push_str(&format!(
            "\n    <circle cx='{x}' cy='{y}' fill='{}' r='{}'/>",
            element_color(prime.element),
            radius * 0.9
        ));
        body.push('\n');
        if prime.element == 16 {
            body.push_str(&format!(
                "    <text x='{x}' y='{}' fill='white' text-anchor='middle' dominant-baseline='central' font-size='{radius}'>{}</text>",
                y - 5.0,
                element_symbol(4)
            ));
            body.push_str(&format!(
                "    <text x='{x}' y='{}' fill='white' text-anchor='middle' dominant-baseline='central' font-size='{radius}'>{}</text>",
                y + 5.0,
                element_symbol(5)
            ));
        } else {
            body.push_str(&format!(
                "    <text x='{x}' y='{y}' fill='white' text-anchor='middle' dominant-baseline='central' font-size='{radius}'>{}</text>",
                element_symbol(prime.element)
            ));
        }
        rightmost = rightmost.max(x + radius);
        downmost = downmost.max(y + radius);
        leftmost = leftmost.min(x - radius);
        upmost = upmost.min(y - radius);
    }

    let (big_x, big_y, small_x, small_y) = if leftmost.is_finite() {
        (rightmost - leftmost, downmost - upmost, leftmost, upmost)
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };
    Ok(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{big_x}' height='{big_y}' viewBox='{small_x} {small_y} {big_x} {big_y}'>{body}\n</svg>"
    ))
}

fn stem(name: &str) -> String {
    Path::new(&safe_file_name(name))
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or_else(|| "puzzle".to_owned())
}

fn render_puzzle_files(
    input_name: &str,
    puzzle: &Puzzle,
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut files = Vec::new();
    let puzzle_name = if puzzle.name.is_empty() {
        stem(input_name)
    } else {
        puzzle.name.clone()
    };
    for (index, reagent) in puzzle.reagents.iter().enumerate() {
        let bytes = match target {
            OutputFormat::Molecule => serialize_molecule(reagent)?,
            OutputFormat::Svg => render_molecule_svg(reagent)?.into_bytes(),
            _ => return Err(om_error("unsupported puzzle output")),
        };
        files.push(ConvertedFile {
            name: format!("{puzzle_name}_reagent_{index}.{}", target.extension()).into(),
            bytes,
        });
    }
    for (index, product) in puzzle.products.iter().enumerate() {
        let bytes = match target {
            OutputFormat::Molecule => serialize_molecule(product)?,
            OutputFormat::Svg => render_molecule_svg(product)?.into_bytes(),
            _ => return Err(om_error("unsupported puzzle output")),
        };
        files.push(ConvertedFile {
            name: format!("{puzzle_name}_product_{index}.{}", target.extension()).into(),
            bytes,
        });
    }
    if files.is_empty() {
        return Err(om_error("Empty output."));
    }
    Ok(files)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if extension == "molecule" {
        let molecule = parse_molecule(input)?;
        match target {
            OutputFormat::Molecule => {
                return Ok(Some(vec![ConvertedFile {
                    name: output_name(input_name, target.extension()),
                    bytes: serialize_molecule(&molecule)?,
                }]));
            }
            OutputFormat::Svg => {
                return Ok(Some(vec![ConvertedFile {
                    name: output_name(input_name, target.extension()),
                    bytes: render_molecule_svg(&molecule)?.into_bytes(),
                }]));
            }
            OutputFormat::Puzzle => {
                let puzzle = Puzzle {
                    name: stem(input_name),
                    reagents: vec![molecule],
                    products: Vec::new(),
                };
                return Ok(Some(vec![ConvertedFile {
                    name: output_name(input_name, target.extension()),
                    bytes: serialize_puzzle(&puzzle)?,
                }]));
            }
            _ => {}
        }
    }
    if extension == "puzzle" {
        let puzzle = parse_puzzle(input)?;
        match target {
            OutputFormat::Puzzle => {
                return Ok(Some(vec![ConvertedFile {
                    name: output_name(input_name, target.extension()),
                    bytes: serialize_puzzle(&puzzle)?,
                }]));
            }
            OutputFormat::Molecule | OutputFormat::Svg => {
                return Ok(Some(render_puzzle_files(input_name, &puzzle, target)?));
            }
            _ => {}
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_molecule() -> Molecule {
        Molecule {
            primes: vec![
                Prime {
                    element: 1,
                    x: 0,
                    y: 0,
                },
                Prime {
                    element: 6,
                    x: 1,
                    y: 0,
                },
            ],
            bonds: vec![Bond {
                bond_type: 0x01,
                source_x: 0,
                source_y: 0,
                destination_x: 1,
                destination_y: 0,
            }],
        }
    }

    #[test]
    fn molecule_round_trips() {
        let molecule = sample_molecule();
        let bytes = serialize_molecule(&molecule).unwrap();
        let parsed = parse_molecule(&bytes).unwrap();
        assert_eq!(parsed.primes.len(), 2);
        assert_eq!(parsed.bonds.len(), 1);
        assert_eq!(serialize_molecule(&parsed).unwrap(), bytes);
    }

    #[test]
    fn molecule_renders_svg() {
        let svg = render_molecule_svg(&sample_molecule()).unwrap();
        assert!(svg.starts_with("<svg"));
        assert!(svg.contains("<circle"));
        assert!(svg.contains("<line"));
        assert!(svg.contains("</svg>"));
    }

    #[test]
    fn puzzle_round_trips_and_splits() {
        let puzzle = Puzzle {
            name: "demo".to_owned(),
            reagents: vec![sample_molecule()],
            products: vec![sample_molecule()],
        };
        let bytes = serialize_puzzle(&puzzle).unwrap();
        let parsed = parse_puzzle(&bytes).unwrap();
        assert_eq!(parsed.name, "demo");
        assert_eq!(parsed.reagents.len(), 1);
        assert_eq!(parsed.products.len(), 1);
        let files = render_puzzle_files("demo.puzzle", &parsed, OutputFormat::Molecule).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name.to_string_lossy(), "demo_reagent_0.molecule");
        assert_eq!(files[1].name.to_string_lossy(), "demo_product_0.molecule");
    }

    #[test]
    fn rejects_invalid_molecule_values() {
        let bad = Molecule {
            primes: vec![Prime {
                element: 17,
                x: 0,
                y: 0,
            }],
            bonds: Vec::new(),
        };
        assert!(serialize_molecule(&bad).is_err());
        let bad_bond = Molecule {
            primes: Vec::new(),
            bonds: vec![Bond {
                bond_type: 0,
                source_x: 0,
                source_y: 0,
                destination_x: 0,
                destination_y: 0,
            }],
        };
        assert!(serialize_molecule(&bad_bond).is_err());
    }
}

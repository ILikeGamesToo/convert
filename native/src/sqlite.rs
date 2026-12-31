// SPDX-License-Identifier: GPL-2.0-or-later

//! SQLite database files: one CSV per table for `db`/`itdb` input, and a
//! SQLite database for CSV/TSV input.
//!
//! Reading uses the pure-Rust `sootmark-sqlite` reader. Writing is a small
//! SQLite 3 file writer for the one-table shape the website's `sqlite` handler
//! produces: a `sqlite_master` leaf on page 1 and a rowid table b-tree with
//! overflow pages and interior pages as needed.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::shared::{
    file_extension, is_database_extension, output_name, safe_file_name, unsupported,
};
use crate::text::decode_text;
use sqlite_reader::{Database, TableKind, Value};

pub(crate) fn convert(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    match target {
        OutputFormat::Csv if is_database_extension(&extension) => database_to_csv(input),
        OutputFormat::Sqlite if is_database_extension(&extension) => Ok(vec![ConvertedFile {
            name: output_name(input_name, "db"),
            bytes: input.to_vec(),
        }]),
        OutputFormat::Sqlite if matches!(extension.as_str(), "csv" | "tsv") => {
            csv_to_database(input_name, input, &extension)
        }
        _ => Err(unsupported(&extension, target)),
    }
}

fn database_to_csv(input: &[u8]) -> Result<Vec<ConvertedFile>, ConvertError> {
    let db = Database::open(input).map_err(|error| ConvertError::Sqlite(error.to_string()))?;
    if db.tables.is_empty() {
        return Err(ConvertError::Sqlite(
            "the database has no tables".to_owned(),
        ));
    }
    let mut outputs = Vec::with_capacity(db.tables.len());
    for table in &db.tables {
        if table.kind != TableKind::Rowid {
            return Err(ConvertError::Sqlite(format!(
                "table {:?} is not a rowid table; the pure-Rust reader only reads rowid tables",
                table.name
            )));
        }
        let columns: Vec<String> = table
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect();
        let mut rows = db
            .rows(&table.name)
            .map_err(|error| ConvertError::Sqlite(error.to_string()))?;
        let first = rows.next();
        let column_count = if columns.is_empty() {
            first.as_ref().map(|row| row.values.len()).unwrap_or(0)
        } else {
            columns.len()
        };
        let header: Vec<String> = if columns.is_empty() {
            (1..=column_count)
                .map(|index| format!("column{index}"))
                .collect()
        } else {
            columns
        };
        let mut csv = String::new();
        write_csv_record(&mut csv, header.iter().map(String::as_str));
        if let Some(row) = first {
            write_csv_row(&mut csv, &row.values, column_count);
        }
        for row in rows {
            write_csv_row(&mut csv, &row.values, column_count);
        }
        let name = if table.name.is_empty() {
            "table.csv".to_owned()
        } else {
            safe_file_name(&format!("{}.csv", table.name))
        };
        outputs.push(ConvertedFile {
            name: std::path::PathBuf::from(name),
            bytes: csv.into_bytes(),
        });
    }
    Ok(outputs)
}

fn csv_field(value: &str) -> String {
    if value.contains(['"', ',', '\r', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn write_csv_record<'a>(out: &mut String, fields: impl Iterator<Item = &'a str>) {
    for (index, field) in fields.enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&csv_field(field));
    }
    out.push('\n');
}

fn format_real(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_owned()
    } else if value == f64::INFINITY {
        "Infinity".to_owned()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_owned()
    } else if value == 0.0 {
        "0".to_owned()
    } else {
        value.to_string()
    }
}

fn write_csv_row(out: &mut String, values: &[Value], column_count: usize) {
    for index in 0..column_count {
        if index > 0 {
            out.push(',');
        }
        let field = match values.get(index) {
            None | Some(Value::Null) => String::new(),
            Some(Value::Integer(value)) => value.to_string(),
            Some(Value::Real(value)) => format_real(*value),
            Some(Value::Text(value)) => value.clone(),
            Some(Value::Blob(bytes)) => bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>(),
        };
        out.push_str(&csv_field(&field));
    }
    out.push('\n');
}

/// JavaScript's `Number(text)` for the spellings a CSV cell can carry.
fn js_number(text: &str) -> Option<f64> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Some(0.0);
    }
    if trimmed == "Infinity" || trimmed == "+Infinity" {
        return Some(f64::INFINITY);
    }
    if trimmed == "-Infinity" {
        return Some(f64::NEG_INFINITY);
    }
    if let Some(rest) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        if !rest.is_empty() && rest.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return u128::from_str_radix(rest, 16)
                .ok()
                .map(|value| value as f64);
        }
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        if !rest.is_empty() && rest.chars().all(|ch| ch == '0' || ch == '1') {
            return u128::from_str_radix(rest, 2).ok().map(|value| value as f64);
        }
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
    {
        if !rest.is_empty() && rest.chars().all(|ch| ('0'..='7').contains(&ch)) {
            return u128::from_str_radix(rest, 8).ok().map(|value| value as f64);
        }
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        return None;
    }
    trimmed.parse::<f64>().ok()
}

/// Whether a cell is still the same after being stored as a number, unlike
/// "007", "+1" or "1E5".
fn is_plain_number(value: &str) -> bool {
    let Some(number) = js_number(value) else {
        return false;
    };
    if !number.is_finite() {
        return false;
    }
    if !value.contains('.') {
        return number.fract() == 0.0
            && number.abs() <= 9_007_199_254_740_991.0
            && format!("{}", number as i64) == value;
    }
    if number != 0.0 && (number.abs() < 1e-6 || number.abs() >= 1e21) {
        return false;
    }
    let trimmed = if value.ends_with('0') {
        let trimmed = value.trim_end_matches('0');
        trimmed.strip_suffix('.').unwrap_or(trimmed)
    } else {
        value
    };
    let formatted = if number == 0.0 {
        "0".to_owned()
    } else {
        format!("{number}")
    };
    formatted == trimmed
}

/// Picks the type of a column from all of its cells, ignoring empty ones.
fn infer_type<'a>(cells: impl Iterator<Item = Option<&'a str>>) -> &'static str {
    let values: Vec<&str> = cells.flatten().filter(|cell| !cell.is_empty()).collect();
    if values.is_empty() || !values.iter().all(|value| is_plain_number(value)) {
        return "TEXT";
    }
    if values.iter().any(|value| value.contains('.')) {
        "REAL"
    } else {
        "INTEGER"
    }
}

fn to_sql_value(value: Option<&str>, sql_type: &str) -> SqlValue {
    let Some(value) = value else {
        return SqlValue::Null;
    };
    if value.is_empty() {
        return SqlValue::Null;
    }
    if sql_type == "TEXT" {
        return SqlValue::Text(value.to_owned());
    }
    let number = js_number(value).unwrap_or(0.0);
    if number.fract() == 0.0
        && (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&number)
    {
        SqlValue::Integer(number as i64)
    } else {
        SqlValue::Real(number)
    }
}

fn csv_to_database(
    input_name: &str,
    input: &[u8],
    extension: &str,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let text = decode_text(input)?;
    let delimiter = if extension == "tsv" { b'\t' } else { b',' };
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.as_bytes());
    let mut records = Vec::new();
    for record in reader.records() {
        records.push(record?);
    }
    let Some(header) = records.first() else {
        return Err(ConvertError::Sqlite("the CSV has no header row".to_owned()));
    };
    if header.is_empty() {
        return Err(ConvertError::Sqlite("the CSV has no header row".to_owned()));
    }
    let columns: Vec<String> = header.iter().map(str::to_owned).collect();
    let mut seen = std::collections::HashSet::new();
    for column in &columns {
        if !seen.insert(column.to_ascii_lowercase()) {
            return Err(ConvertError::Sqlite(format!(
                "duplicate column name: {column}"
            )));
        }
    }
    let types: Vec<&'static str> = (0..columns.len())
        .map(|index| infer_type(records.iter().skip(1).map(|record| record.get(index))))
        .collect();
    let mut rows = Vec::with_capacity(records.len().saturating_sub(1));
    for record in records.iter().skip(1) {
        let mut row = Vec::with_capacity(columns.len());
        for (index, sql_type) in types.iter().enumerate() {
            row.push(to_sql_value(record.get(index), sql_type));
        }
        rows.push(row);
    }
    let table_name = std::path::Path::new(input_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("table");
    let columns_with_types: Vec<(String, &'static str)> = columns.into_iter().zip(types).collect();
    let bytes = build_database(table_name, &columns_with_types, &rows)?;
    Ok(vec![ConvertedFile {
        name: output_name(input_name, "db"),
        bytes,
    }])
}

// ---- SQLite file writer ---------------------------------------------------

const PAGE_SIZE: usize = 4096;
const DATABASE_HEADER_SIZE: usize = 100;

#[derive(Clone, Debug, PartialEq)]
enum SqlValue {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn varint_len(value: u64) -> usize {
    if value <= 0x7f {
        1
    } else if value <= 0x3fff {
        2
    } else if value <= 0x1f_ffff {
        3
    } else if value <= 0x0fff_ffff {
        4
    } else if value <= 0x07_ffff_ffff {
        5
    } else if value <= 0x03ff_ffff_ffff {
        6
    } else if value <= 0x01_ffff_ffff_ffff {
        7
    } else if value <= 0x00ff_ffff_ffff_ffff {
        8
    } else {
        9
    }
}

fn write_varint(value: u64, out: &mut Vec<u8>) {
    if value <= 0x7f {
        out.push(value as u8);
        return;
    }
    if value <= 0x00ff_ffff_ffff_ffff {
        let mut groups = Vec::new();
        let mut remaining = value;
        while remaining > 0 {
            groups.push((remaining & 0x7f) as u8);
            remaining >>= 7;
        }
        groups.reverse();
        for (index, group) in groups.iter().enumerate() {
            if index + 1 < groups.len() {
                out.push(group | 0x80);
            } else {
                out.push(*group);
            }
        }
        return;
    }
    let mut bytes = [0_u8; 9];
    let mut remaining = value;
    bytes[8] = (remaining & 0xff) as u8;
    remaining >>= 8;
    for index in (0..8).rev() {
        bytes[index] = ((remaining & 0x7f) as u8) | 0x80;
        remaining >>= 7;
    }
    out.extend_from_slice(&bytes);
}

fn encode_integer(value: i64) -> (u64, Vec<u8>) {
    if value == 0 {
        return (8, Vec::new());
    }
    if value == 1 {
        return (9, Vec::new());
    }
    if (-128..=127).contains(&value) {
        return (1, vec![value as i8 as u8]);
    }
    if (-32_768..=32_767).contains(&value) {
        return (2, (value as i16).to_be_bytes().to_vec());
    }
    if (-8_388_608..=8_388_607).contains(&value) {
        return (3, (value as i32).to_be_bytes()[1..4].to_vec());
    }
    if (-2_147_483_648..=2_147_483_647).contains(&value) {
        return (4, (value as i32).to_be_bytes().to_vec());
    }
    if (-140_737_488_355_328..=140_737_488_355_327).contains(&value) {
        return (5, value.to_be_bytes()[2..8].to_vec());
    }
    (6, value.to_be_bytes().to_vec())
}

fn encode_record(values: &[SqlValue]) -> Vec<u8> {
    let mut serial_types = Vec::with_capacity(values.len());
    let mut body = Vec::new();
    for value in values {
        match value {
            SqlValue::Null => serial_types.push(0),
            SqlValue::Integer(value) => {
                let (serial, bytes) = encode_integer(*value);
                serial_types.push(serial);
                body.extend_from_slice(&bytes);
            }
            SqlValue::Real(value) => {
                serial_types.push(7);
                body.extend_from_slice(&value.to_be_bytes());
            }
            SqlValue::Text(value) => {
                serial_types.push(13 + 2 * value.len() as u64);
                body.extend_from_slice(value.as_bytes());
            }
        }
    }
    let mut serial_bytes = Vec::new();
    for serial in &serial_types {
        write_varint(*serial, &mut serial_bytes);
    }
    let mut header_size = serial_bytes.len() + 1;
    loop {
        let next = serial_bytes.len() + varint_len(header_size as u64);
        if next == header_size {
            break;
        }
        header_size = next;
    }
    let mut out = Vec::with_capacity(header_size + body.len());
    write_varint(header_size as u64, &mut out);
    out.extend_from_slice(&serial_bytes);
    out.extend_from_slice(&body);
    out
}

fn local_payload(payload_len: usize) -> (usize, bool) {
    let max_local = PAGE_SIZE - 35;
    if payload_len <= max_local {
        return (payload_len, false);
    }
    let min_local = ((PAGE_SIZE - 12) * 32 / 255) - 23;
    let surplus = min_local + ((payload_len - min_local) % (PAGE_SIZE - 4));
    let local = if surplus <= max_local {
        surplus
    } else {
        min_local
    };
    (local, true)
}

type OverflowPatch = (usize, Vec<Vec<u8>>);
type LeafOverflowPatch = (u32, usize, Vec<Vec<u8>>);

struct LeafCell {
    rowid: i64,
    overflow: Vec<Vec<u8>>,
    bytes: Vec<u8>,
}

fn leaf_cell(rowid: i64, payload: &[u8]) -> LeafCell {
    let (local_len, has_overflow) = local_payload(payload.len());
    let mut bytes = Vec::new();
    write_varint(payload.len() as u64, &mut bytes);
    write_varint(rowid as u64, &mut bytes);
    bytes.extend_from_slice(&payload[..local_len]);
    let overflow = if has_overflow {
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        payload[local_len..]
            .chunks(PAGE_SIZE - 4)
            .map(|chunk| chunk.to_vec())
            .collect()
    } else {
        Vec::new()
    };
    LeafCell {
        rowid,
        overflow,
        bytes,
    }
}

struct LeafPage {
    page_number: u32,
    cells: Vec<LeafCell>,
    max_rowid: i64,
}

fn partition_leaves(cells: Vec<LeafCell>) -> Vec<LeafPage> {
    let mut leaves = Vec::new();
    let mut current: Vec<LeafCell> = Vec::new();
    let mut used = 8_usize;
    for cell in cells {
        let needed = 2 + cell.bytes.len();
        if !current.is_empty() && used + needed > PAGE_SIZE {
            let max_rowid = current.last().map(|cell| cell.rowid).unwrap_or(0);
            leaves.push(LeafPage {
                page_number: 0,
                cells: std::mem::take(&mut current),
                max_rowid,
            });
            used = 8;
        }
        used += needed;
        current.push(cell);
    }
    if !current.is_empty() || leaves.is_empty() {
        let max_rowid = current.last().map(|cell| cell.rowid).unwrap_or(0);
        leaves.push(LeafPage {
            page_number: 0,
            cells: current,
            max_rowid,
        });
    }
    for (index, leaf) in leaves.iter_mut().enumerate() {
        leaf.page_number = 2 + index as u32;
    }
    leaves
}

#[derive(Clone)]
struct Node {
    page_number: u32,
    max_rowid: i64,
}

struct InteriorPage {
    page_number: u32,
    children: Vec<Node>,
}

fn max_children_per_page() -> usize {
    let mut count = 1_usize;
    let mut used = 12_usize;
    let added = 2 + 4 + varint_len(i64::MAX as u64);
    while used + added <= PAGE_SIZE {
        used += added;
        count += 1;
    }
    count
}

fn partition_children(nodes: &[Node]) -> Vec<Vec<Node>> {
    let max = max_children_per_page().max(2);
    let count = nodes.len();
    let mut group_count = count.div_ceil(max);
    if group_count > count / 2 {
        group_count = count / 2;
    }
    if group_count == 0 {
        group_count = 1;
    }
    let base = count / group_count;
    let extra = count % group_count;
    let mut groups = Vec::with_capacity(group_count);
    let mut index = 0;
    for group in 0..group_count {
        let size = base + usize::from(group < extra);
        groups.push(nodes[index..index + size].to_vec());
        index += size;
    }
    groups
}

fn build_leaf_page(cells: &[LeafCell]) -> (Vec<u8>, Vec<OverflowPatch>) {
    let mut page = vec![0_u8; PAGE_SIZE];
    let mut cursor = PAGE_SIZE;
    let mut pointers = Vec::with_capacity(cells.len());
    let mut overflow_patches = Vec::new();
    for cell in cells {
        cursor -= cell.bytes.len();
        page[cursor..cursor + cell.bytes.len()].copy_from_slice(&cell.bytes);
        pointers.push(cursor as u16);
        if !cell.overflow.is_empty() {
            overflow_patches.push((cursor + cell.bytes.len() - 4, cell.overflow.clone()));
        }
    }
    page[0] = 0x0D;
    page[3..5].copy_from_slice(&(pointers.len() as u16).to_be_bytes());
    page[5..7].copy_from_slice(&(cursor as u16).to_be_bytes());
    for (index, pointer) in pointers.iter().enumerate() {
        page[8 + 2 * index..8 + 2 * index + 2].copy_from_slice(&pointer.to_be_bytes());
    }
    (page, overflow_patches)
}

fn build_interior_page(children: &[Node]) -> Vec<u8> {
    let mut page = vec![0_u8; PAGE_SIZE];
    let mut cursor = PAGE_SIZE;
    let mut pointers = Vec::with_capacity(children.len().saturating_sub(1));
    for child in &children[..children.len() - 1] {
        let mut cell = Vec::with_capacity(4 + 9);
        cell.extend_from_slice(&child.page_number.to_be_bytes());
        write_varint(child.max_rowid as u64, &mut cell);
        cursor -= cell.len();
        page[cursor..cursor + cell.len()].copy_from_slice(&cell);
        pointers.push(cursor as u16);
    }
    page[0] = 0x05;
    page[3..5].copy_from_slice(&(pointers.len() as u16).to_be_bytes());
    page[5..7].copy_from_slice(&(cursor as u16).to_be_bytes());
    page[8..12].copy_from_slice(&children.last().unwrap().page_number.to_be_bytes());
    for (index, pointer) in pointers.iter().enumerate() {
        page[12 + 2 * index..12 + 2 * index + 2].copy_from_slice(&pointer.to_be_bytes());
    }
    page
}

fn write_database_header(page: &mut [u8], page_count: u32) {
    page[0..16].copy_from_slice(b"SQLite format 3\0");
    page[16..18].copy_from_slice(&(PAGE_SIZE as u16).to_be_bytes());
    page[18] = 1;
    page[19] = 1;
    page[20] = 0;
    page[21] = 64;
    page[22] = 32;
    page[23] = 32;
    page[24..28].copy_from_slice(&1_u32.to_be_bytes());
    page[28..32].copy_from_slice(&page_count.to_be_bytes());
    page[32..36].copy_from_slice(&0_u32.to_be_bytes());
    page[36..40].copy_from_slice(&0_u32.to_be_bytes());
    page[40..44].copy_from_slice(&1_u32.to_be_bytes());
    page[44..48].copy_from_slice(&4_u32.to_be_bytes());
    page[48..52].copy_from_slice(&0_u32.to_be_bytes());
    page[52..56].copy_from_slice(&0_u32.to_be_bytes());
    page[56..60].copy_from_slice(&1_u32.to_be_bytes());
    page[60..64].copy_from_slice(&0_u32.to_be_bytes());
    page[64..68].copy_from_slice(&0_u32.to_be_bytes());
    page[68..72].copy_from_slice(&0_u32.to_be_bytes());
    page[72..76].copy_from_slice(&1_u32.to_be_bytes());
    page[76..80].copy_from_slice(&3_040_001_u32.to_be_bytes());
}

fn build_database(
    table_name: &str,
    columns: &[(String, &'static str)],
    rows: &[Vec<SqlValue>],
) -> Result<Vec<u8>, ConvertError> {
    if table_name.contains('\0') || columns.iter().any(|(name, _)| name.contains('\0')) {
        return Err(ConvertError::Sqlite(
            "identifiers cannot contain NUL".to_owned(),
        ));
    }
    let create_sql = format!(
        "CREATE TABLE {} ({})",
        quote_ident(table_name),
        columns
            .iter()
            .map(|(name, sql_type)| format!("{} {}", quote_ident(name), sql_type))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let cells: Vec<LeafCell> = rows
        .iter()
        .enumerate()
        .map(|(index, values)| {
            let payload = encode_record(values);
            leaf_cell(index as i64 + 1, &payload)
        })
        .collect();
    let leaves = partition_leaves(cells);
    let mut nodes: Vec<Node> = leaves
        .iter()
        .map(|leaf| Node {
            page_number: leaf.page_number,
            max_rowid: leaf.max_rowid,
        })
        .collect();
    let mut interior_pages: Vec<InteriorPage> = Vec::new();
    let mut next_page = 2 + leaves.len() as u32;
    while nodes.len() > 1 {
        let groups = partition_children(&nodes);
        let mut next_nodes = Vec::with_capacity(groups.len());
        for group in groups {
            let page_number = next_page;
            next_page += 1;
            let max_rowid = group.last().unwrap().max_rowid;
            interior_pages.push(InteriorPage {
                page_number,
                children: group,
            });
            next_nodes.push(Node {
                page_number,
                max_rowid,
            });
        }
        nodes = next_nodes;
    }
    let root_page = nodes[0].page_number;

    let master_values = [
        SqlValue::Text("table".to_owned()),
        SqlValue::Text(table_name.to_owned()),
        SqlValue::Text(table_name.to_owned()),
        SqlValue::Integer(root_page as i64),
        SqlValue::Text(create_sql),
    ];
    let master_payload = encode_record(&master_values);
    let master_cell = leaf_cell(1, &master_payload);
    let master_offset = PAGE_SIZE
        .checked_sub(master_cell.bytes.len())
        .ok_or_else(|| {
            ConvertError::Sqlite(
                "the table schema is too large for the SQLite master page".to_owned(),
            )
        })?;
    if master_offset < DATABASE_HEADER_SIZE + 8 + 2 {
        return Err(ConvertError::Sqlite(
            "the table schema is too large for the SQLite master page".to_owned(),
        ));
    }
    let master_overflow_count = master_cell.overflow.len();
    let table_overflow_count: usize = leaves
        .iter()
        .flat_map(|leaf| leaf.cells.iter())
        .map(|cell| cell.overflow.len())
        .sum();
    let total_pages =
        1 + leaves.len() + interior_pages.len() + table_overflow_count + master_overflow_count;
    let mut pages = vec![vec![0_u8; PAGE_SIZE]; total_pages];

    let mut leaf_overflow_patches: Vec<LeafOverflowPatch> = Vec::new();
    for leaf in &leaves {
        let (page, patches) = build_leaf_page(&leaf.cells);
        pages[(leaf.page_number - 1) as usize] = page;
        for (offset, chunks) in patches {
            leaf_overflow_patches.push((leaf.page_number, offset, chunks));
        }
    }
    for interior in &interior_pages {
        pages[(interior.page_number - 1) as usize] = build_interior_page(&interior.children);
    }

    let mut overflow_page = 2 + leaves.len() as u32 + interior_pages.len() as u32;
    for (leaf_page, offset, chunks) in leaf_overflow_patches {
        let first = overflow_page;
        for (index, chunk) in chunks.iter().enumerate() {
            let page_number = overflow_page;
            overflow_page += 1;
            let next = if index + 1 < chunks.len() {
                page_number + 1
            } else {
                0
            };
            let page = &mut pages[(page_number - 1) as usize];
            page[0..4].copy_from_slice(&next.to_be_bytes());
            page[4..4 + chunk.len()].copy_from_slice(chunk);
        }
        let page = &mut pages[(leaf_page - 1) as usize];
        page[offset..offset + 4].copy_from_slice(&first.to_be_bytes());
    }

    let mut master_cell_bytes = master_cell.bytes;
    if !master_cell.overflow.is_empty() {
        let first = overflow_page;
        for (index, chunk) in master_cell.overflow.iter().enumerate() {
            let page_number = overflow_page;
            overflow_page += 1;
            let next = if index + 1 < master_cell.overflow.len() {
                page_number + 1
            } else {
                0
            };
            let page = &mut pages[(page_number - 1) as usize];
            page[0..4].copy_from_slice(&next.to_be_bytes());
            page[4..4 + chunk.len()].copy_from_slice(chunk);
        }
        let pointer_offset = master_cell_bytes.len() - 4;
        master_cell_bytes[pointer_offset..pointer_offset + 4].copy_from_slice(&first.to_be_bytes());
    }
    debug_assert_eq!(overflow_page as usize, total_pages + 1);

    let page1 = &mut pages[0];
    let cell_offset = PAGE_SIZE - master_cell_bytes.len();
    page1[cell_offset..cell_offset + master_cell_bytes.len()].copy_from_slice(&master_cell_bytes);
    page1[DATABASE_HEADER_SIZE] = 0x0D;
    page1[DATABASE_HEADER_SIZE + 3..DATABASE_HEADER_SIZE + 5].copy_from_slice(&1_u16.to_be_bytes());
    page1[DATABASE_HEADER_SIZE + 5..DATABASE_HEADER_SIZE + 7]
        .copy_from_slice(&(cell_offset as u16).to_be_bytes());
    page1[DATABASE_HEADER_SIZE + 8..DATABASE_HEADER_SIZE + 10]
        .copy_from_slice(&(cell_offset as u16).to_be_bytes());
    write_database_header(page1, total_pages as u32);

    let mut bytes = Vec::with_capacity(total_pages * PAGE_SIZE);
    for page in pages {
        bytes.extend_from_slice(&page);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::convert_bytes;

    fn csv_to_db(name: &str, csv: &str) -> Vec<u8> {
        convert_bytes(name, csv.as_bytes(), OutputFormat::Sqlite).unwrap()[0]
            .bytes
            .clone()
    }

    fn db_to_csv(name: &str, db: &[u8]) -> Vec<(String, String)> {
        convert_bytes(name, db, OutputFormat::Csv)
            .unwrap()
            .into_iter()
            .map(|file| {
                (
                    file.name.to_string_lossy().into_owned(),
                    String::from_utf8(file.bytes).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn csv_becomes_a_sqlite_database_and_back() {
        let csv = "name,age,score,note\nAda,36,9.5,\"hello, \"\"world\"\"\"\nLin,,7,\n";
        let db = csv_to_db("people.csv", csv);
        assert!(db.starts_with(b"SQLite format 3\0"));
        let tables = db_to_csv("people.db", &db);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].0, "people.csv");
        assert_eq!(
            tables[0].1,
            "name,age,score,note\nAda,36,9.5,\"hello, \"\"world\"\"\"\nLin,,7,\n"
        );

        let parsed = Database::open(&db).unwrap();
        assert_eq!(parsed.tables.len(), 1);
        assert_eq!(parsed.tables[0].name, "people");
        let types: Vec<&str> = parsed.tables[0]
            .columns
            .iter()
            .map(|column| column.declared_type.as_str())
            .collect();
        assert_eq!(types, ["TEXT", "INTEGER", "REAL", "TEXT"]);
    }

    #[test]
    fn infers_types_from_every_row() {
        let csv = "a,b,c,d\n1,2.5,text,\n2,3.5,more,4\n";
        let db = csv_to_db("types.csv", csv);
        let parsed = Database::open(&db).unwrap();
        let types: Vec<&str> = parsed.tables[0]
            .columns
            .iter()
            .map(|column| column.declared_type.as_str())
            .collect();
        assert_eq!(types, ["INTEGER", "REAL", "TEXT", "INTEGER"]);
        let tables = db_to_csv("types.db", &db);
        assert_eq!(tables[0].1, "a,b,c,d\n1,2.5,text,\n2,3.5,more,4\n");

        let mixed = "a,b\n1,2\nx,3\n";
        let db = csv_to_db("mixed.csv", mixed);
        let parsed = Database::open(&db).unwrap();
        let types: Vec<&str> = parsed.tables[0]
            .columns
            .iter()
            .map(|column| column.declared_type.as_str())
            .collect();
        assert_eq!(types, ["TEXT", "INTEGER"]);
    }

    #[test]
    fn keeps_csv_values_that_would_change_when_stored_as_numbers() {
        let csv = "zip,phone,code,price\n02134,+14155550100,1E5,1.50\n90210,+15550199,2E3,2.50\n";
        let db = csv_to_db("values.csv", csv);
        let parsed = Database::open(&db).unwrap();
        let types: Vec<&str> = parsed.tables[0]
            .columns
            .iter()
            .map(|column| column.declared_type.as_str())
            .collect();
        assert_eq!(types, ["TEXT", "TEXT", "TEXT", "REAL"]);
        let tables = db_to_csv("values.db", &db);
        assert_eq!(
            tables[0].1,
            "zip,phone,code,price\n02134,+14155550100,1E5,1.5\n90210,+15550199,2E3,2.5\n"
        );
    }

    #[test]
    fn writes_overflow_pages_and_interior_pages() {
        let big = "x".repeat(12_000);
        let csv = format!("id,text\n1,{big}\n2,small\n");
        let db = csv_to_db("big.csv", &csv);
        let tables = db_to_csv("big.db", &db);
        assert_eq!(tables[0].1, csv);

        let mut many = String::from("id,value\n");
        for index in 1..=3000 {
            many.push_str(&format!("{index},row-{index}\n"));
        }
        let db = csv_to_db("many.csv", &many);
        let tables = db_to_csv("many.db", &db);
        assert_eq!(tables[0].1, many);
    }

    #[test]
    fn writes_overflow_pages_for_a_large_master_schema() {
        let name = "c".repeat(5000);
        let csv = format!("{name}\nvalue\n");
        let db = csv_to_db("wide.csv", &csv);
        let tables = db_to_csv("wide.db", &db);
        assert_eq!(tables[0].1, csv);
    }

    #[test]
    fn handles_empty_tables_and_tsv_input() {
        let db = csv_to_db("empty.csv", "name,age\n");
        let tables = db_to_csv("empty.db", &db);
        assert_eq!(tables[0].1, "name,age\n");

        let tsv = "name\tage\nAda\t36\n";
        let db = csv_to_db("people.tsv", tsv);
        let tables = db_to_csv("people.db", &db);
        assert_eq!(tables[0].1, "name,age\nAda,36\n");
    }

    #[test]
    fn reads_a_real_sqlite_database() {
        let db = include_bytes!("../testdata/sample.db");
        let tables = db_to_csv("sample.db", db);
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].0, "people.csv");
        assert_eq!(tables[1].0, "empty.csv");
        assert_eq!(tables[1].1, "a,b\n");
        let people = &tables[0].1;
        assert!(people.starts_with("id,name,score,note,data\n1,Ada,9.5,\"hello, \"\"world\"\"\",00ff\n2,Lin,,,\n3,Big,1.25,"), "{people}");
        assert!(people.contains(",0102\n"), "{people}");
        assert!(people.contains(&"x".repeat(5000)), "{people}");

        let itdb = db_to_csv("library.itdb", db);
        assert_eq!(itdb, tables);
    }

    #[test]
    fn rejects_without_rowid_tables() {
        let db = include_bytes!("../testdata/sample_without_rowid.db");
        let error = convert_bytes("sample.db", db, OutputFormat::Csv).unwrap_err();
        assert!(
            matches!(&error, ConvertError::Sqlite(message) if message.contains("not a rowid table")),
            "{error}"
        );
    }

    #[test]
    fn copies_database_inputs_and_rejects_bad_shapes() {
        let db = csv_to_db("people.csv", "name,age\nAda,36\n");
        let copied = convert_bytes("people.itdb", &db, OutputFormat::Sqlite).unwrap();
        assert_eq!(copied[0].name, std::path::PathBuf::from("people.db"));
        assert_eq!(copied[0].bytes, db);

        let tables = db_to_csv("people.itdb", &db);
        assert_eq!(tables[0].1, "name,age\nAda,36\n");

        assert!(matches!(
            convert_bytes("people.csv", b"a,a\n1,2\n", OutputFormat::Sqlite),
            Err(ConvertError::Sqlite(_))
        ));
        assert!(matches!(
            convert_bytes("people.csv", b"", OutputFormat::Sqlite),
            Err(ConvertError::Sqlite(_))
        ));
        assert!(matches!(
            convert_bytes("people.db", &db, OutputFormat::Json),
            Err(ConvertError::Unsupported { .. })
        ));
    }
}

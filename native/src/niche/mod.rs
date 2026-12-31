// SPDX-License-Identifier: GPL-2.0-or-later

//! Handlers for small, self-contained niche formats that do not fit the
//! image, audio, archive or document pipelines.

mod bbmodel;
mod bsor;
mod celaria;
mod chess;
mod dem;
mod executables;
pub(crate) mod flo;
mod gdlvl;
mod hwpx;
mod midi;
mod misc;
mod nbt;
mod opus_magnum;
mod qoa;
mod scratch;
mod source_compile;
mod ssh_key;
mod terraria;
mod terraria_tables;
mod wasm;

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    let extension = crate::shared::file_extension(input_name);
    if let Some(files) = source_compile::try_convert(input_name, input, &extension, target)? {
        return Ok(Some(files));
    }
    if let Some(files) = dem::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = nbt::try_convert(input_name, input, &extension, target)? {
        return Ok(Some(files));
    }
    if let Some(files) = midi::try_convert(input_name, input, &extension, target)? {
        return Ok(Some(files));
    }
    if let Some(files) = chess::try_convert(input_name, input, &extension, target)? {
        return Ok(Some(files));
    }
    if let Some(files) = wasm::try_convert(input_name, input, &extension, target)? {
        return Ok(Some(files));
    }
    if let Some(files) = gdlvl::try_convert(input_name, input, &extension, target)? {
        return Ok(Some(files));
    }
    if let Some(files) = qoa::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = bbmodel::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = bsor::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = celaria::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = opus_magnum::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = terraria::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = flo::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = executables::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = hwpx::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = ssh_key::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    if let Some(files) = scratch::try_convert(input_name, input, &extension, target, options)? {
        return Ok(Some(files));
    }
    misc::try_convert(input_name, input, &extension, target, options)
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! XPS fixed-page input through the pure-Rust `postscribe` renderer.

use super::{check_dimensions, decode_error, rgba_image};
use crate::error::ConvertError;
use image::DynamicImage;

/// Renders the first fixed page of an XPS package.
pub(super) fn decode(input: &[u8]) -> Result<DynamicImage, ConvertError> {
    let mut job = postscribe::JobDesc::default();
    job.inputs.push(postscribe::Input::Bytes {
        name: "input.xps".to_owned(),
        data: input.to_vec(),
    });
    job.sink = "raw".to_owned();
    job.output = postscribe::OutputDest::Memory;
    let report = postscribe::Engine::builder()
        .build()
        .run(job)
        .map_err(|error| decode_error("xps", error.to_string()))?;
    let page = report
        .pages
        .into_iter()
        .next()
        .ok_or_else(|| decode_error("xps", "the XPS package has no pages"))?;
    check_dimensions("xps", page.width, page.height)?;
    rgba_image("xps", page.width, page.height, page.rgba)
}

/// Whether the bytes look like an XPS package: a ZIP with a fixed page.
pub(super) fn is_xps(input: &[u8]) -> bool {
    input.starts_with(b"PK\x03\x04")
        && input
            .windows(6)
            .any(|window| window.eq_ignore_ascii_case(b".fpage"))
}

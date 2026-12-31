// SPDX-License-Identifier: GPL-2.0-or-later

//! Conversion entry points that route an input to the per-medium handlers.

use crate::archive::{
    create_tar, create_zip, extract_archive, gunzip_bytes, gzip_bytes, is_archive_bytes,
    MAX_ARCHIVE_ENTRIES,
};
use crate::archive_formats::{create_seven_zip, create_tar_bz2, create_tar_xz};
use crate::audio::{
    apply_audio_options, decode_audio, encode_aiff, encode_au, encode_flac, encode_mp3,
    encode_opus, encode_wav, mp3_sample_rate, opus_sample_rate, preserve_flac_tags,
    preserve_mp3_id3v2,
};
use crate::document::{extract_pdf_text, image_to_pdf, text_to_pdf};
use crate::error::ConvertError;
use crate::ffmpeg_formats::FfmpegKind;
use crate::fonts::{convert_font, sniff as sniff_font};
use crate::format::OutputFormat;
use crate::image_metadata;
use crate::images::{
    encode_image, encode_image_with_metadata, load_image_with_extension, rasterize_svg,
};
use crate::office;
use crate::options::ConversionOptions;
use crate::pdf;
use crate::shared::{
    file_extension, is_archive_name, is_audio_extension, is_data_extension, is_database_extension,
    is_document_video_source, is_ebook_extension, is_epub_extension, is_ffmpeg_audio_extension,
    is_font_extension, is_html_extension, is_image_input_extension, is_latex_extension,
    is_markdown_extension, is_mobi_extension, is_pdf_extension, is_rtf_extension,
    is_style_extension, is_video_input_extension, output_name, page_output_name, safe_file_name,
    unsupported,
};
use crate::text::{convert_text, encode_text};
use crate::trace;
use crate::video::{
    convert_video, extract_video_frame, video_container_source, VideoControl, VideoToolConfig,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct ConvertedFile {
    pub name: PathBuf,
    pub bytes: Vec<u8>,
}

pub fn convert_bytes(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    convert_bytes_with_options(input_name, input, target, ConversionOptions::default())
}

pub fn convert_bytes_with_options(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    convert_bytes_with_video_config(
        input_name,
        input,
        target,
        options,
        &VideoToolConfig::default(),
    )
}

/// Conversion entry point with an explicit ffmpeg configuration. The normal
/// entry points resolve `CONVERT2IT_FFMPEG`/`FFMPEG` and PATH themselves.
pub fn convert_bytes_with_video_config(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
    video: &VideoToolConfig,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    convert_bytes_with_video_control(input_name, input, target, options, video, None)
}

/// The entries an archive target should hold for one input. An input that is
/// itself an archive is unpacked so its members are re-packed into the target
/// container instead of the whole archive being nested inside it, which is what
/// turns a CBR or CB7 comic into a readable CBZ. Anything else becomes a single
/// entry named after the input file.
fn archive_entries(
    input_name: &str,
    input: &[u8],
) -> Result<Vec<(PathBuf, Vec<u8>)>, ConvertError> {
    // The name is checked beside the magic bytes because an old v7 tar carries
    // no ustar marker, and a .cbr or .cb7 is a comic whose extension says what
    // it holds whether or not the bytes are readable.
    if !is_archive_bytes(input) && !is_archive_name(input_name) {
        return Ok(vec![(
            PathBuf::from(safe_file_name(input_name)),
            input.to_vec(),
        )]);
    }
    Ok(extract_archive(input_name, input)?
        .into_iter()
        .map(|file| (file.name, file.bytes))
        .collect())
}

/// Adobe Illustrator inputs are either PDF-compatible or legacy PostScript.
/// Route them through the existing PDF and PostScript handlers by the content
/// rather than the `.ai` name, except for AI to PDF which keeps the bytes.
fn convert_ai(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
    video: &VideoToolConfig,
    control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let Some(kind) = crate::shared::ai_input_kind(input) else {
        return Err(ConvertError::Unsupported {
            input_extension: "ai".to_owned(),
            target: target.label(),
        });
    };
    if target == OutputFormat::Pdf {
        let bytes = if kind == "pdf" {
            input.to_vec()
        } else {
            crate::extra_images::ps_to_pdf(input, "ai")?
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    let mut normalized = PathBuf::from(input_name);
    normalized.set_extension(kind);
    let normalized = normalized.to_string_lossy().into_owned();
    convert_bytes_with_video_control(&normalized, input, target, options, video, control)
}

/// Conversion entry point that accepts the progress and cancellation hooks the
/// ffmpeg encode path uses. A stream-copy remux and a thumbnail are single fast
/// invocations and ignore them; every other conversion ignores them as well.
pub fn convert_bytes_with_video_control(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
    video: &VideoToolConfig,
    mut control: Option<&mut VideoControl<'_>>,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    if extension == "ai" {
        return convert_ai(input_name, input, target, options, video, control);
    }
    if crate::mobi::is_mobi_container(input) || is_mobi_extension(&extension) {
        if !crate::mobi::is_mobi_container(input) {
            return Err(ConvertError::EbookCorrupt {
                message: "the file is not a PalmDOC/MOBI container".to_owned(),
            });
        }
        return crate::mobi::convert_mobi(input_name, input, target, options, video, control);
    }
    if matches!(target, OutputFormat::Mobi | OutputFormat::Azw3) {
        return crate::mobi_write::convert(
            input_name, input, &extension, target, options, video, control,
        );
    }
    if extension == "lrc" && target == OutputFormat::Text {
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: input.to_vec(),
        }]);
    }
    if target == OutputFormat::Jspf {
        if extension != "xspf" {
            return Err(unsupported(&extension, target));
        }
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: crate::xspf::xspf_to_jspf(input)?,
        }]);
    }
    if extension == "rpgmvp" {
        let decrypted = crate::rpgmvp::decrypt(input)?;
        let stem = Path::new(input_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("image");
        let decrypted_name = format!("{stem}.png");
        return convert_bytes_with_video_control(
            &decrypted_name,
            &decrypted,
            target,
            options,
            video,
            control,
        );
    }
    if let Some(files) = crate::disks::convert(input_name, input, &extension, target, options)? {
        return Ok(files);
    }
    if let Some(files) = crate::niche::try_convert(input_name, input, target, options)? {
        return Ok(files);
    }
    if extension == "piskel" && target == OutputFormat::Zip {
        let (_, _, frames) = crate::piskel::frame_pngs(input)?;
        let stem = Path::new(input_name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "sprite".to_owned());
        let entries: Vec<(PathBuf, Vec<u8>)> = frames
            .into_iter()
            .enumerate()
            .map(|(index, bytes)| (PathBuf::from(format!("{stem}_Frame{index}.png")), bytes))
            .collect();
        let bytes = create_zip(&entries, options.archive_compression)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    if matches!(
        target,
        OutputFormat::Cbz | OutputFormat::Cbt | OutputFormat::Cb7
    ) && !is_archive_name(input_name)
    {
        let pdf = if is_pdf_extension(&extension) {
            input.to_vec()
        } else {
            convert_bytes_with_video_control(
                input_name,
                input,
                OutputFormat::Pdf,
                options,
                video,
                control.as_deref_mut(),
            )?[0]
                .bytes
                .clone()
        };
        let pages = render_pdf_pages(input_name, &pdf, OutputFormat::Png, options)?;
        let entries: Vec<(PathBuf, Vec<u8>)> = pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| {
                (
                    PathBuf::from(format!("page_{:03}.png", index + 1)),
                    page.bytes,
                )
            })
            .collect();
        let bytes = match target {
            OutputFormat::Cbz => create_zip(&entries, options.archive_compression)?,
            OutputFormat::Cbt => create_tar(&entries, false, options.archive_compression)?,
            OutputFormat::Cb7 => {
                crate::archive::create_seven_zip(&entries, options.archive_compression)?
            }
            _ => unreachable!("only comic archive targets reach this branch"),
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    if target == OutputFormat::Brarchive {
        let entries = archive_entries(input_name, input)?;
        let bytes = crate::brarchive::pack(&entries)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    if matches!(target, OutputFormat::Zip | OutputFormat::Cbz) {
        let entries = archive_entries(input_name, input)?;
        let bytes = create_zip(&entries, options.archive_compression)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    if matches!(
        target,
        OutputFormat::Tar | OutputFormat::TarGz | OutputFormat::Cbt
    ) {
        let entries = archive_entries(input_name, input)?;
        let gzip = target == OutputFormat::TarGz;
        let bytes = create_tar(&entries, gzip, options.archive_compression)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    if matches!(
        target,
        OutputFormat::SevenZip
            | OutputFormat::Bz2
            | OutputFormat::Xz
            | OutputFormat::Cb7
            | OutputFormat::Lzh
            | OutputFormat::Wim
    ) {
        let entries = archive_entries(input_name, input)?;
        let bytes = match target {
            OutputFormat::SevenZip => create_seven_zip(&entries, options.archive_compression)?,
            OutputFormat::Bz2 => create_tar_bz2(&entries, options.archive_compression)?,
            OutputFormat::Xz => create_tar_xz(&entries, options.archive_compression)?,
            OutputFormat::Cb7 => {
                crate::archive::create_seven_zip(&entries, options.archive_compression)?
            }
            OutputFormat::Lzh => crate::archive_formats::create_lzh(&entries)?,
            OutputFormat::Wim => {
                let output = output_name(input_name, target.extension());
                let image_name = output
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("Image");
                crate::wim::create_wim(&entries, image_name)?
            }
            _ => unreachable!("only the new archive targets reach this branch"),
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }
    if target == OutputFormat::Gzip {
        return Ok(vec![ConvertedFile {
            name: PathBuf::from(format!("{}.gz", safe_file_name(input_name))),
            bytes: gzip_bytes(input, options.archive_compression)?,
        }]);
    }
    if crate::shared::is_model_extension(&extension) || target.is_model_target() {
        return crate::models::convert(input_name, input, &extension, target);
    }
    if target == OutputFormat::Bbcode {
        let html = convert_bytes_with_video_control(
            input_name,
            input,
            OutputFormat::Html,
            options,
            video,
            control.as_deref_mut(),
        )?;
        return crate::bbcode_write::convert(input_name, &String::from_utf8_lossy(&html[0].bytes));
    }
    if target == OutputFormat::Rtf {
        let html = convert_bytes_with_video_control(
            input_name,
            input,
            OutputFormat::Html,
            options,
            video,
            control.as_deref_mut(),
        )?;
        return crate::rtf_write::convert(input_name, &String::from_utf8_lossy(&html[0].bytes));
    }
    if crate::markup::is_markup_output(target) {
        let html = convert_bytes_with_video_control(
            input_name,
            input,
            OutputFormat::Html,
            options,
            video,
            control.as_deref_mut(),
        )?;
        return crate::markup::write_output(input_name, &html[0].bytes, target, options);
    }
    if is_rtf_extension(&extension) {
        return crate::rtf::convert(input_name, input, target, options);
    }
    if is_latex_extension(&extension) {
        return crate::latex::convert(input_name, input, target, options);
    }
    if crate::markup::is_markup_input_extension(&extension) {
        return crate::markup::convert(input_name, input, &extension, target, options);
    }
    // Ebooks are containers whose own formats are text and markup, so they are
    // routed before the text handler: the container decides what is inside, and
    // the extension decides whether bytes that are not a container are HTML or
    // Markdown. MOBI and AZW3 were routed to their EPUB builder at the top.
    if crate::ebook::is_ebook_target(target) {
        if is_epub_extension(&extension) || crate::ebook::is_epub_container(input) {
            return crate::ebook::convert_epub(input_name, input, target);
        }
        if target == OutputFormat::Epub && (extension == "txt" || is_ebook_extension(&extension)) {
            return crate::ebook::convert_to_epub(input_name, input, &extension, options);
        }
        if target == OutputFormat::Epub && is_image_input_extension(&extension) {
            return crate::ebook::image_to_epub(input_name, input, options);
        }
        if (is_html_extension(&extension) || is_markdown_extension(&extension))
            && matches!(
                target,
                OutputFormat::Html
                    | OutputFormat::Markdown
                    | OutputFormat::Text
                    | OutputFormat::TextUtf8NoBom
                    | OutputFormat::TextUtf8Bom
                    | OutputFormat::TextUtf16Le
                    | OutputFormat::TextUtf16Be
                    | OutputFormat::TextUtf32Le
                    | OutputFormat::TextUtf32Be
            )
        {
            return crate::ebook::convert_document(input_name, input, &extension, target);
        }
    }

    if matches!(target, OutputFormat::Svg | OutputFormat::Svgz) {
        return convert_svg_target(input_name, input, target, options);
    }

    if target.is_font_target() {
        if !is_font_extension(&extension) && sniff_font(input).is_none() {
            return Err(unsupported(&extension, target));
        }
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: convert_font(input, target)?,
        }]);
    }

    if target == OutputFormat::Latex {
        let bytes = if is_pdf_extension(&extension) {
            let text = extract_pdf_text(input)?;
            crate::latex_write::from_text(&text).into_bytes()
        } else {
            let html = convert_bytes_with_video_control(
                input_name,
                input,
                OutputFormat::Html,
                options,
                video,
                control,
            )?;
            crate::latex_write::from_html(&String::from_utf8_lossy(&html[0].bytes)).into_bytes()
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if target == OutputFormat::Ai {
        let pdf = if is_pdf_extension(&extension) {
            input.to_vec()
        } else if is_image_input_extension(&extension) {
            image_to_pdf(input, &extension, options)?
        } else if matches!(
            extension.as_str(),
            "docx" | "pptx" | "html" | "htm" | "xhtml"
        ) {
            convert_bytes_with_video_control(
                input_name,
                input,
                OutputFormat::Pdf,
                options,
                video,
                control,
            )?[0]
                .bytes
                .clone()
        } else {
            return Err(unsupported(&extension, target));
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: pdf,
        }]);
    }

    if target.is_video_target() && matches!(extension.as_str(), "svg" | "svgz") {
        let png = convert_bytes_with_video_control(
            input_name,
            input,
            OutputFormat::Png,
            options,
            video,
            control.as_deref_mut(),
        )?;
        let stem = Path::new(input_name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "converted".to_owned());
        return convert_video(
            &format!("{stem}.png"),
            &png[0].bytes,
            target,
            video,
            control,
            options.audio_container_codec,
        );
    }

    if target.is_video_target()
        && !is_video_input_extension(&extension)
        && video_container_source(target, &extension).is_none()
        && is_document_video_source(&extension)
        && target.supports_input(input_name)
    {
        let pdf = if is_pdf_extension(&extension) {
            input.to_vec()
        } else {
            convert_bytes_with_video_control(
                input_name,
                input,
                OutputFormat::Pdf,
                options,
                video,
                control.as_deref_mut(),
            )?[0]
                .bytes
                .clone()
        };
        let pages = render_pdf_pages(input_name, &pdf, OutputFormat::Png, options)?;
        let page_bytes: Vec<Vec<u8>> = pages.into_iter().map(|page| page.bytes).collect();
        return crate::video::encode_pages_to_video(
            input_name,
            &page_bytes,
            target,
            video,
            control,
        );
    }

    if target == OutputFormat::Pdf && is_video_input_extension(&extension) {
        let frame = extract_video_frame(input_name, input, OutputFormat::Png, options, video)?;
        let bytes = image_to_pdf(&frame[0].bytes, "png", options)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if is_pdf_extension(&extension) {
        if target == OutputFormat::Epub {
            return crate::ebook_pdf::pdf_to_epub(input_name, input, options);
        }
        if target.is_image_target() {
            return render_pdf_pages(input_name, input, target, options);
        }
        if target == OutputFormat::Docx {
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: crate::office_write::pdf_to_docx(input)?,
            }]);
        }
        if target == OutputFormat::Pptx {
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: crate::office_write::pdf_to_pptx(input)?,
            }]);
        }
        if matches!(target, OutputFormat::Pclm | OutputFormat::Pwg) {
            let bytes = match target {
                OutputFormat::Pclm => crate::pclm::from_pdf(input)?,
                OutputFormat::Pwg => crate::pwg::from_pdf(input)?,
                _ => unreachable!("only printer raster targets reach this branch"),
            };
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes,
            }]);
        }
        let text = extract_pdf_text(input)?;
        let bytes = match target {
            OutputFormat::Text
            | OutputFormat::TextUtf8NoBom
            | OutputFormat::TextUtf8Bom
            | OutputFormat::TextUtf16Le
            | OutputFormat::TextUtf16Be
            | OutputFormat::TextUtf32Le
            | OutputFormat::TextUtf32Be => encode_text(&text, target)?,
            OutputFormat::Csv => crate::data::text_to_csv(&text)?,
            OutputFormat::Json => serde_json::to_vec_pretty(&serde_json::Value::String(text))?,
            OutputFormat::Xml => crate::data::json_to_xml(&serde_json::json!({ "text": text }))
                .into_bytes(),
            OutputFormat::Markdown => text.into_bytes(),
            OutputFormat::Html => format!(
                "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body><pre>{}</pre></body></html>",
                crate::html_pdf::escape_xml(&text)
            )
            .into_bytes(),
            _ => return Err(unsupported(&extension, target)),
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if target == OutputFormat::Docx && !is_pdf_extension(&extension) {
        return crate::docx_write::convert(input_name, input, &extension, options);
    }

    if target == OutputFormat::Pptx && !is_pdf_extension(&extension) {
        let pdf = convert_bytes_with_video_control(
            input_name,
            input,
            OutputFormat::Pdf,
            options,
            video,
            control,
        )?;
        let bytes = crate::office_write::pdf_to_pptx(&pdf[0].bytes)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if target.is_video_target() {
        // A GIF and an audio-only file are not video containers, but the
        // target is: the image kind's frames are encoded and the audio stream
        // is copied. Both are routed here rather than through a second path.
        if !is_video_input_extension(&extension)
            && video_container_source(target, &extension).is_none()
        {
            return Err(unsupported(&extension, target));
        }
        return convert_video(
            input_name,
            input,
            target,
            video,
            control,
            options.audio_container_codec,
        );
    }

    if let OutputFormat::Ffmpeg(format) = target {
        if format.spec().kind == FfmpegKind::Image {
            if matches!(extension.as_str(), "svg" | "svgz") {
                let png = convert_bytes_with_video_control(
                    input_name,
                    input,
                    OutputFormat::Png,
                    options,
                    video,
                    control.as_deref_mut(),
                )?;
                let stem = Path::new(input_name)
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "converted".to_owned());
                return crate::video::convert_ffmpeg_image(
                    &format!("{stem}.png"),
                    &png[0].bytes,
                    target,
                    video,
                    control,
                );
            }
            if is_image_input_extension(&extension) || is_video_input_extension(&extension) {
                return crate::video::convert_ffmpeg_image(
                    input_name, input, target, video, control,
                );
            }
            return Err(unsupported(&extension, target));
        }
    }

    // A GIF or APNG from a video is an animation, not a single frame, so it
    // goes to the video encoder instead of the thumbnail path below.
    if matches!(target, OutputFormat::Gif | OutputFormat::Apng)
        && is_video_input_extension(&extension)
        && !is_image_input_extension(&extension)
    {
        return convert_video(
            input_name,
            input,
            target,
            video,
            control,
            options.audio_container_codec,
        );
    }

    if target.is_image_target()
        && is_video_input_extension(&extension)
        && !is_image_input_extension(&extension)
    {
        return extract_video_frame(input_name, input, target, options, video);
    }

    if target == OutputFormat::Pdf {
        if is_epub_extension(&extension) || crate::ebook::is_epub_container(input) {
            return crate::ebook_pdf::epub_to_pdf(input_name, input, options);
        }
        if let Some(kind) = office::detect(input_name, input)? {
            return crate::office_pdf::convert(input_name, input, kind, options);
        }
        if is_html_extension(&extension) || is_markdown_extension(&extension) {
            return crate::markup_pdf::convert(input_name, input, &extension, options);
        }
        let bytes = if extension == "txt" {
            text_to_pdf(input, options)?
        } else if is_data_extension(&extension) {
            let html = crate::xlsx_write::data_html(&extension, input)?;
            return crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options);
        } else if is_image_input_extension(&extension) {
            image_to_pdf(input, &extension, options)?
        } else {
            return Err(unsupported(&extension, target));
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if matches!(target, OutputFormat::Pclm | OutputFormat::Pwg) {
        let bytes = if is_image_input_extension(&extension)
            && !matches!(extension.as_str(), "eps" | "ps" | "epi")
        {
            let image = if extension == "svg" || extension == "svgz" {
                rasterize_svg(input)?
            } else {
                load_image_with_extension(input, Some(&extension), options)?
            };
            match target {
                OutputFormat::Pclm => crate::pclm::from_image(&image, options)?,
                OutputFormat::Pwg => crate::pwg::from_image(&image, options)?,
                _ => unreachable!("only printer raster targets reach this branch"),
            }
        } else {
            let pdf = if is_pdf_extension(&extension) {
                input.to_vec()
            } else {
                convert_bytes_with_video_control(
                    input_name,
                    input,
                    OutputFormat::Pdf,
                    options,
                    video,
                    control.as_deref_mut(),
                )?[0]
                    .bytes
                    .clone()
            };
            match target {
                OutputFormat::Pclm => crate::pclm::from_pdf(&pdf)?,
                OutputFormat::Pwg => crate::pwg::from_pdf(&pdf)?,
                _ => unreachable!("only printer raster targets reach this branch"),
            }
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if target.is_image_target()
        && !is_image_input_extension(&extension)
        && !is_video_input_extension(&extension)
    {
        if let Some(kind) = office::detect(input_name, input)? {
            if crate::office_pdf::supports_kind(kind) {
                let pdf = crate::office_pdf::convert(input_name, input, kind, options)?;
                return render_pdf_pages(input_name, &pdf[0].bytes, target, options);
            }
        }
        if is_html_extension(&extension) || is_markdown_extension(&extension) {
            let pdf = crate::markup_pdf::convert(input_name, input, &extension, options)?;
            return render_pdf_pages(input_name, &pdf[0].bytes, target, options);
        }
        if extension == "txt" {
            let pdf = text_to_pdf(input, options)?;
            return render_pdf_pages(input_name, &pdf, target, options);
        }
        if is_latex_extension(&extension) {
            let pdf = crate::latex::convert(input_name, input, OutputFormat::Pdf, options)?;
            return render_pdf_pages(input_name, &pdf[0].bytes, target, options);
        }
        if is_data_extension(&extension) {
            let html = crate::xlsx_write::data_html(&extension, input)?;
            let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
            return render_pdf_pages(input_name, &pdf[0].bytes, target, options);
        }
    }

    if target.is_image_target() {
        if !is_image_input_extension(&extension) {
            return Err(unsupported(&extension, target));
        }
        if matches!(extension.as_str(), "eps" | "ps" | "epi") {
            return convert_postscript_pages(input_name, input, &extension, target, options);
        }
        // GIF, WebP, APNG, JPEG XL and AVIF hold animations, so an animated
        // source keeps every frame, its per-frame delays and its loop count
        // instead of collapsing to the first frame.
        if let Some(animation) = crate::images::decode_animation(input)? {
            let metadata = image_metadata::extract(input);
            match target {
                OutputFormat::Gif => {
                    let bytes = crate::images::encode_animation_gif(&animation)?;
                    return Ok(vec![ConvertedFile {
                        name: output_name(input_name, target.extension()),
                        bytes,
                    }]);
                }
                OutputFormat::Webp if animation.is_animated() => {
                    if let Some(bytes) =
                        crate::images::encode_animation_webp(&animation, &metadata, options)?
                    {
                        return Ok(vec![ConvertedFile {
                            name: output_name(input_name, target.extension()),
                            bytes,
                        }]);
                    }
                }
                OutputFormat::Apng if animation.is_animated() => {
                    let bytes = crate::images::encode_animation_apng(&animation)?;
                    return Ok(vec![ConvertedFile {
                        name: output_name(input_name, target.extension()),
                        bytes,
                    }]);
                }
                OutputFormat::Avif if animation.is_animated() => {
                    let bytes =
                        crate::images::encode_animation_avif(&animation, &metadata, options)?;
                    return Ok(vec![ConvertedFile {
                        name: output_name(input_name, target.extension()),
                        bytes,
                    }]);
                }
                // The JXL encoder is still-only, so an animated JXL keeps its
                // source bytes rather than losing its frames; any other
                // animated source falls through to the still encoder.
                OutputFormat::Jxl
                    if animation.is_animated() && crate::shared::is_jxl_input(input) =>
                {
                    return Ok(vec![ConvertedFile {
                        name: output_name(input_name, target.extension()),
                        bytes: input.to_vec(),
                    }]);
                }
                _ => {}
            }
        }
        let image = if extension == "svg" || extension == "svgz" {
            rasterize_svg(input)?
        } else {
            match load_image_with_extension(input, Some(&extension), options) {
                Ok(image) => image,
                Err(_) if is_video_input_extension(&extension) => {
                    return extract_video_frame(input_name, input, target, options, video);
                }
                Err(error) => return Err(error),
            }
        };
        if target == OutputFormat::Mpc {
            let (mpc, cache) = crate::extra_images::encode_mpc(&image)?;
            return Ok(vec![
                ConvertedFile {
                    name: output_name(input_name, "mpc"),
                    bytes: mpc,
                },
                ConvertedFile {
                    name: output_name(input_name, "cache"),
                    bytes: cache,
                },
            ]);
        }
        let mut metadata = image_metadata::extract(input);
        // Reset the orientation only when the pixels were actually turned: the
        // tag has been applied, or the decoder applied a container transform
        // that the app cannot decline. Otherwise a WebP (whose orientation this
        // app does not apply) or a disabled option keeps the tag it came with.
        let applied = options.image_apply_exif_orientation
            && crate::images::exif_orientation(input).is_some();
        if applied || image_metadata::container_orients_pixels(input) {
            metadata.reset_orientation();
        }
        let bytes = encode_image_with_metadata(image, target, options, &metadata)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if target.is_audio_target()
        && (matches!(
            target,
            OutputFormat::M4a | OutputFormat::Aac | OutputFormat::Ac3
        ) || target.is_ffmpeg_target()
            || is_ffmpeg_audio_extension(&extension))
    {
        if !is_audio_extension(&extension) {
            return Err(unsupported(&extension, target));
        }
        return crate::video::convert_audio_target(
            input_name, input, target, video, control, options,
        );
    }

    if matches!(
        target,
        OutputFormat::Wav
            | OutputFormat::Flac
            | OutputFormat::Aiff
            | OutputFormat::Au
            | OutputFormat::Opus
            | OutputFormat::Mp3
            | OutputFormat::Ogg
    ) {
        if !is_audio_extension(&extension) {
            return Err(unsupported(&extension, target));
        }
        let tags = crate::audio_tags::read(input, &extension);
        // Opus only accepts 8/12/16/24/48 kHz. Map the requested rate before
        // the shared audio options resample so it goes straight to the rate the
        // encoder uses instead of resampling twice.
        let audio_options = match target {
            OutputFormat::Opus | OutputFormat::Ogg => ConversionOptions {
                audio_sample_rate: options.audio_sample_rate.map(opus_sample_rate),
                ..options
            },
            OutputFormat::Mp3 => ConversionOptions {
                audio_sample_rate: options.audio_sample_rate.map(mp3_sample_rate),
                ..options
            },
            _ => options,
        };
        let audio = apply_audio_options(
            decode_audio(input, &extension, options.audio_track)?,
            audio_options,
        )?;
        let bytes = match target {
            OutputFormat::Wav => encode_wav(&audio, options.audio_bit_depth)?,
            OutputFormat::Flac => encode_flac(&audio, options.audio_bit_depth)?,
            OutputFormat::Aiff => encode_aiff(&audio)?,
            OutputFormat::Au => encode_au(&audio)?,
            OutputFormat::Opus | OutputFormat::Ogg => {
                encode_opus(audio, crate::audio_tags::opus_tags(&tags))?
            }
            OutputFormat::Mp3 => encode_mp3(audio, options.mp3_bitrate)?,
            _ => unreachable!("only audio targets reach this branch"),
        };
        let bytes = match target {
            // A same-format re-encode copies the source's own tag verbatim, so
            // frames this app does not model (ReplayGain, chapters) survive.
            OutputFormat::Mp3 if extension == "mp3" => preserve_mp3_id3v2(input, bytes),
            OutputFormat::Mp3 => crate::audio_tags::attach_mp3(bytes, &tags),
            OutputFormat::Flac if extension == "flac" => preserve_flac_tags(input, bytes),
            OutputFormat::Flac => crate::audio_tags::attach_flac(bytes, &tags),
            _ => bytes,
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if target == OutputFormat::Xlsx {
        return crate::xlsx_write::convert(input_name, input, &extension);
    }

    // An office document is extracted, never rendered: its content goes to the
    // text and data targets, and the container rather than the name decides
    // which office format it is.
    if let Some(kind) = office::detect(input_name, input)? {
        if target == OutputFormat::Html {
            let html = if crate::office_pdf::supports_kind(kind) {
                crate::office_pdf::html_document(input_name, input, kind, options)?
            } else {
                let text = office::convert(input_name, input, kind, OutputFormat::Text)?;
                let text = String::from_utf8_lossy(&text[0].bytes);
                format!(
                    "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body><pre>{}</pre></body></html>",
                    crate::html_pdf::escape_xml(&text)
                )
            };
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: html.into_bytes(),
            }]);
        }
        if target == OutputFormat::Epub {
            let markdown = office::convert(input_name, input, kind, OutputFormat::Markdown)?;
            return crate::ebook::convert_to_epub(input_name, &markdown[0].bytes, "md", options);
        }
        return office::convert(input_name, input, kind, target);
    }

    if target == OutputFormat::Html {
        if extension == "svg" || extension == "svgz" {
            let svg = if extension == "svgz" {
                gunzip_bytes(input)?
            } else {
                input.to_vec()
            };
            let html = format!(
                "<meta charset=\"utf-8\"><div><template shadowrootmode=\"open\">{}</template></div><br>",
                String::from_utf8_lossy(&svg)
            );
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: html.into_bytes(),
            }]);
        }
        if is_image_input_extension(&extension) {
            let mime = image_mime(&extension);
            let html = format!(
                "<meta charset=\"utf-8\"><img src=\"data:{mime};base64,{}\"><br>",
                crate::shared::base64_encode(input)
            );
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: html.into_bytes(),
            }]);
        }
        if is_audio_extension(&extension) || is_video_input_extension(&extension) {
            let mime = media_mime(&extension);
            let encoded = crate::shared::base64_encode(input);
            let html = if is_video_input_extension(&extension) {
                format!(
                    "<meta charset=\"utf-8\"><video controls><source src=\"data:{mime};base64,{encoded}\" type=\"{mime}\"></source></video><br>"
                )
            } else {
                format!(
                    "<meta charset=\"utf-8\"><audio controls><source src=\"data:{mime};base64,{encoded}\" type=\"{mime}\"></source></audio><br>"
                )
            };
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: html.into_bytes(),
            }]);
        }
        if is_data_extension(&extension) {
            let html = if extension == "txt" {
                let text = crate::text::decode_text(input)?;
                format!(
                    "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body><pre>{}</pre></body></html>",
                    crate::html_pdf::escape_xml(&text)
                )
            } else {
                crate::xlsx_write::data_html(&extension, input)?
            };
            return Ok(vec![ConvertedFile {
                name: output_name(input_name, target.extension()),
                bytes: html.into_bytes(),
            }]);
        }
    }

    if target == OutputFormat::Text && is_image_input_extension(&extension) {
        let image = if extension == "svg" || extension == "svgz" {
            rasterize_svg(input)?
        } else {
            match load_image_with_extension(input, Some(&extension), options) {
                Ok(image) => image,
                Err(_) if is_video_input_extension(&extension) => {
                    return extract_video_frame(input_name, input, target, options, video);
                }
                Err(error) => return Err(error),
            }
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: crate::image_text::image_to_text(&image).into_bytes(),
        }]);
    }

    if matches!(
        target,
        OutputFormat::Json | OutputFormat::Csv | OutputFormat::Xml
    ) && (is_html_extension(&extension) || is_markdown_extension(&extension))
    {
        return crate::xlsx_write::html_to_data(input_name, input, &extension, target);
    }

    if target == OutputFormat::Css || is_style_extension(&extension) {
        return crate::style::convert(input_name, input, target);
    }

    if target == OutputFormat::Sqlite || is_database_extension(&extension) {
        return crate::sqlite::convert(input_name, input, target);
    }

    if target.is_text_source() {
        return crate::source::convert(input_name, input, target);
    }

    convert_text(input_name, input, target)
}

/// Renders every page of a PDF and encodes each one, giving one output file per
/// page with a zero-based page suffix, which is what the web app's pdf handler
/// does. Encoding happens inside the render callback so a long document is
/// encoded and released page by page rather than held in memory as a whole.
pub(crate) fn render_pdf_pages(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let mut pages = Vec::new();
    pdf::render_pages(input, |index, image| {
        if target == OutputFormat::Mpc {
            let (mpc, cache) = crate::extra_images::encode_mpc(&image)?;
            pages.push(ConvertedFile {
                name: page_output_name(input_name, "mpc", index),
                bytes: mpc,
            });
            pages.push(ConvertedFile {
                name: page_output_name(input_name, "cache", index),
                bytes: cache,
            });
            return Ok(());
        }
        pages.push(ConvertedFile {
            name: page_output_name(input_name, target.extension(), index),
            bytes: encode_image(image, target, options)?,
        });
        Ok(())
    })?;
    Ok(pages)
}

fn convert_postscript_pages(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let pages = crate::extra_images::decode_ps_pages(input, extension)?;
    let multiple = pages.len() > 1;
    let mut files = Vec::new();
    for (index, image) in pages.into_iter().enumerate() {
        if target == OutputFormat::Mpc {
            let (mpc, cache) = crate::extra_images::encode_mpc(&image)?;
            let (mpc_name, cache_name) = if multiple {
                (
                    page_output_name(input_name, "mpc", index),
                    page_output_name(input_name, "cache", index),
                )
            } else {
                (
                    output_name(input_name, "mpc"),
                    output_name(input_name, "cache"),
                )
            };
            files.push(ConvertedFile {
                name: mpc_name,
                bytes: mpc,
            });
            files.push(ConvertedFile {
                name: cache_name,
                bytes: cache,
            });
        } else {
            let name = if multiple {
                page_output_name(input_name, target.extension(), index)
            } else {
                output_name(input_name, target.extension())
            };
            files.push(ConvertedFile {
                name,
                bytes: encode_image(image, target, options)?,
            });
        }
    }
    Ok(files)
}

fn image_mime(extension: &str) -> &'static str {
    match extension {
        "png" | "apng" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" | "gif87" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "svg" | "svgz" => "image/svg+xml",
        "avif" => "image/avif",
        "heic" | "heif" => "image/heic",
        "jxl" => "image/jxl",
        "psd" => "image/vnd.adobe.photoshop",
        "dds" => "image/vnd-ms.dds",
        "tga" => "image/x-tga",
        "qoi" => "image/qoi",
        "hdr" => "image/vnd.radiance",
        "jng" => "image/x-jng",
        "pnm" | "pbm" | "pgm" | "ppm" | "pam" => "image/x-portable-anymap",
        "pkm" => "image/x-portable-arbitrarymap",
        "piskel" => "image/png+json",
        "ff" => "image/x-farbfeld",
        "rpgmvp" => "image/png",
        "exr" => "image/x-exr",
        "jp2" | "j2k" | "j2c" | "jpc" | "jpm" | "jpt" => "image/jp2",
        "jps" | "mpo" => "image/jpeg",
        "pcx" => "image/vnd.zbrush.pcx",
        "xpm" => "image/x-xpixmap",
        "xbm" => "image/x-xbitmap",
        "wbmp" => "image/vnd.wap.wbmp",
        "vst" => "image/x-tga",
        "sgi" => "image/sgi",
        "sf3" => "image/x-sf3",
        "rgb" => "image/x-rgb",
        "ras" => "image/x-cmu-raster",
        "ptif" | "group4" => "image/tiff",
        "sti" => "image/x-sti",
        "psb" => "image/vnd.adobe.photoshop",
        "pfm" => "image/x-pfm",
        "pdb" => "application/vnd.palm",
        "pct" => "image/x-pict",
        "g3" => "image/g3fax",
        "dpx" => "image/dpx",
        "aseprite" | "ase" => "image/x-aseprite",
        "fits" => "image/fits",
        "ani" => "application/x-navi-animation",
        "dcm" => "application/dicom",
        "dng" => "image/x-adobe-dng",
        "dcr" => "image/x-kodak-dcr",
        "icns" => "image/icns",
        "cur" => "image/x-icon",
        "kra" | "krz" => "application/x-krita",
        "xcf" => "image/x-xcf",
        "eps" | "ps" | "epi" => "application/postscript",
        "xps" => "application/oxps",
        "pcl" => "application/vnd.hp-pcl",
        "pfa" | "pfb" => "application/x-font-type1",
        "mpc" => "application/vnd.mophun.certificate",
        _ => "application/octet-stream",
    }
}

fn media_mime(extension: &str) -> &'static str {
    match extension {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "m4a" | "m4b" | "aac" | "alac" => "audio/mp4",
        "aiff" | "aif" => "audio/aiff",
        "ac3" | "eac3" | "ec3" => "audio/ac3",
        "amr" | "amrnb" | "amrwb" => "audio/amr",
        "caf" => "audio/x-caf",
        "ape" => "audio/ape",
        "wv" => "audio/x-wavpack",
        "tta" => "audio/x-tta",
        "dts" => "audio/x-dts",
        "mp2" => "audio/mpeg",
        "mka" => "audio/x-matroska",
        "mp4" => "video/mp4",
        "m4v" => "video/x-m4v",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "asf" => "video/x-ms-asf",
        "mpeg" | "mpg" | "m2v" | "vob" | "mpeg2video" | "mpegvideo" => "video/mpeg",
        "ts" | "mts" | "m2ts" | "mpegtsraw" => "video/mp2t",
        "flv" | "f4v" => "video/x-flv",
        "3gp" => "video/3gpp",
        "3g2" => "video/3gpp2",
        "ogv" => "video/ogg",
        "mxf" | "mxf_d10" => "application/mxf",
        "wtv" => "video/x-ms-wtv",
        "bik" => "video/x-bink",
        "mvi" => "video/x-mvi",
        "mod" => "video/mpeg",
        "hevc" => "video/hevc",
        "h264" => "video/h264",
        "dv" => "video/x-dv",
        "mjpg" => "video/x-mjpeg",
        "mj2" => "video/mj2",
        "vc1" => "video/vc1",
        "vvc" => "video/vvc",
        "avs2" => "video/avs2",
        "avs3" => "video/avs3",
        "cavsvideo" => "video/cavsvideo",
        "dirac" => "video/dirac",
        "dnxhd" => "video/dnxhd",
        "evc" => "video/evc",
        "h261" => "video/x-h261",
        "h263" => "video/x-h263",
        "nut" => "video/x-nut",
        "nsv" => "video/nsv",
        "rm" => "application/vnd.rn-realmedia",
        "roq" => "video/roq",
        "rpl" => "video/rpl",
        "swf" => "application/x-shockwave-flash",
        "yuv4mpegpipe" => "video/yuv4mpegpipe",
        "gxf" => "application/gxf",
        "amv" => "video/amv",
        _ if crate::shared::is_module_extension(extension) => "audio/x-mod",
        _ => "application/octet-stream",
    }
}

/// Writes the one SVG target for the input kind: a font becomes the web
/// handler's glyph specimen, a PDF page becomes vector geometry, a raster is
/// traced, and an SVG is passed through or gzipped. `svgz` is the same document
/// inside gzip, so every route that writes SVG can also write SVGZ.
fn convert_svg_target(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let extension = file_extension(input_name);
    let compress = target == OutputFormat::Svgz;
    let finish = |bytes: Vec<u8>| -> Result<Vec<u8>, ConvertError> {
        if compress {
            gzip_bytes(&bytes, options.archive_compression)
        } else {
            Ok(bytes)
        }
    };

    if is_font_extension(&extension) || sniff_font(input).is_some() {
        let bytes = convert_font(input, OutputFormat::Svg)?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: finish(bytes)?,
        }]);
    }

    if is_pdf_extension(&extension) {
        return render_pdf_svg_pages(input_name, input, target, options);
    }

    if let Some(kind) = office::detect(input_name, input)? {
        if crate::office_pdf::supports_kind(kind) {
            let pdf = crate::office_pdf::convert(input_name, input, kind, options)?;
            return render_pdf_svg_pages(input_name, &pdf[0].bytes, target, options);
        }
    }

    if is_html_extension(&extension) || is_markdown_extension(&extension) {
        let pdf = crate::markup_pdf::convert(input_name, input, &extension, options)?;
        return render_pdf_svg_pages(input_name, &pdf[0].bytes, target, options);
    }

    if extension == "txt" {
        let pdf = text_to_pdf(input, options)?;
        return render_pdf_svg_pages(input_name, &pdf, target, options);
    }

    if is_latex_extension(&extension) {
        let pdf = crate::latex::convert(input_name, input, OutputFormat::Pdf, options)?;
        return render_pdf_svg_pages(input_name, &pdf[0].bytes, target, options);
    }

    if is_data_extension(&extension) {
        let html = crate::xlsx_write::data_html(&extension, input)?;
        let pdf = crate::markup_pdf::convert(input_name, html.as_bytes(), "html", options)?;
        return render_pdf_svg_pages(input_name, &pdf[0].bytes, target, options);
    }

    if crate::markup::is_markup_input_extension(&extension) {
        let pdf =
            crate::markup::convert(input_name, input, &extension, OutputFormat::Pdf, options)?;
        return render_pdf_svg_pages(input_name, &pdf[0].bytes, target, options);
    }

    if extension == "svg" {
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: finish(input.to_vec())?,
        }]);
    }

    if extension == "svgz" {
        let bytes = if compress {
            input.to_vec()
        } else {
            gunzip_bytes(input)?
        };
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes,
        }]);
    }

    if trace::is_traceable_extension(&extension) {
        let svg = trace::trace_with_options(
            &load_image_with_extension(input, Some(&extension), options)?,
            &options,
        )?;
        return Ok(vec![ConvertedFile {
            name: output_name(input_name, target.extension()),
            bytes: finish(svg.into_bytes())?,
        }]);
    }

    Err(unsupported(&extension, target))
}

/// Writes every page of a PDF as a standalone SVG document, one output file per
/// page with the same zero-based suffix the raster path uses. The document is
/// vector, so nothing is rasterised and nothing is encoded.
pub(crate) fn render_pdf_svg_pages(
    input_name: &str,
    input: &[u8],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    let compress = target == OutputFormat::Svgz;
    let mut pages = Vec::new();
    pdf::render_svg_pages(input, |index, svg| {
        let bytes = if compress {
            gzip_bytes(svg.as_bytes(), options.archive_compression)?
        } else {
            svg.into_bytes()
        };
        pages.push(ConvertedFile {
            name: page_output_name(input_name, target.extension(), index),
            bytes,
        });
        Ok(())
    })?;
    Ok(pages)
}

/// How many output files converting `path` to `target` will produce, when that
/// can be counted without converting. A PDF page target gives one file per
/// page, which is why a progress bar cannot assume one file per input; archive
/// extraction gives one file per entry. Every other target gives one file,
/// except a workbook written to CSV, which gives one file per sheet and is not
/// counted here: the sheet list is only known once the workbook is read.
///
/// Counting a PDF reads and parses the document, and counting an archive reads
/// its index, so this costs a second read of the input. It is meant for sizing
/// a progress bar before the conversion starts, not for hot paths.
pub fn planned_output_count(path: &Path, target: OutputFormat) -> Option<usize> {
    let file_name = path.to_string_lossy();
    let extension = file_extension(&file_name);
    if (matches!(target, OutputFormat::Svg | OutputFormat::Svgz) || target.is_image_target())
        && is_pdf_extension(&extension)
    {
        return pdf::page_count(&std::fs::read(path).ok()?).ok();
    }
    Some(1)
}

pub fn convert_batch(
    inputs: &[(PathBuf, Vec<u8>)],
    target: OutputFormat,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    convert_batch_with_options(inputs, target, ConversionOptions::default())
}

pub fn convert_batch_with_options(
    inputs: &[(PathBuf, Vec<u8>)],
    target: OutputFormat,
    options: ConversionOptions,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    convert_batch_with_video_config(inputs, target, options, &VideoToolConfig::default())
}

pub fn convert_batch_with_video_config(
    inputs: &[(PathBuf, Vec<u8>)],
    target: OutputFormat,
    options: ConversionOptions,
    video: &VideoToolConfig,
) -> Result<Vec<ConvertedFile>, ConvertError> {
    if inputs.is_empty() {
        return Err(ConvertError::NoInputFiles);
    }

    if matches!(
        target,
        OutputFormat::Zip
            | OutputFormat::Tar
            | OutputFormat::TarGz
            | OutputFormat::Cbz
            | OutputFormat::Brarchive
            | OutputFormat::Cbt
            | OutputFormat::Cb7
            | OutputFormat::SevenZip
            | OutputFormat::Bz2
            | OutputFormat::Xz
            | OutputFormat::Wim
    ) {
        if inputs.len() > MAX_ARCHIVE_ENTRIES {
            return Err(ConvertError::ArchiveTooManyEntries {
                count: inputs.len(),
                max: MAX_ARCHIVE_ENTRIES,
            });
        }
        let mut seen_names = HashSet::new();
        let mut entries = Vec::with_capacity(inputs.len());

        for (path, bytes) in inputs {
            for (name, member) in archive_entries(path.to_string_lossy().as_ref(), bytes)? {
                let key = name.to_string_lossy().into_owned();
                if !seen_names.insert(key.clone()) {
                    return Err(ConvertError::DuplicateArchiveEntryName(key));
                }
                entries.push((name, member));
            }
            if entries.len() > MAX_ARCHIVE_ENTRIES {
                return Err(ConvertError::ArchiveTooManyEntries {
                    count: entries.len(),
                    max: MAX_ARCHIVE_ENTRIES,
                });
            }
        }

        let (name, bytes) = match target {
            OutputFormat::Zip | OutputFormat::Cbz => (
                if target == OutputFormat::Cbz {
                    "converted.cbz"
                } else {
                    "converted.zip"
                },
                create_zip(&entries, options.archive_compression)?,
            ),
            OutputFormat::Tar => (
                "converted.tar",
                create_tar(&entries, false, options.archive_compression)?,
            ),
            OutputFormat::TarGz => (
                "converted.tar.gz",
                create_tar(&entries, true, options.archive_compression)?,
            ),
            OutputFormat::Brarchive => ("converted.brarchive", crate::brarchive::pack(&entries)?),
            OutputFormat::Cbt => (
                "converted.cbt",
                create_tar(&entries, false, options.archive_compression)?,
            ),
            OutputFormat::Cb7 => (
                "converted.cb7",
                crate::archive::create_seven_zip(&entries, options.archive_compression)?,
            ),
            OutputFormat::SevenZip => (
                "converted.7z",
                create_seven_zip(&entries, options.archive_compression)?,
            ),
            OutputFormat::Bz2 => (
                "converted.bz2",
                create_tar_bz2(&entries, options.archive_compression)?,
            ),
            OutputFormat::Xz => (
                "converted.xz",
                create_tar_xz(&entries, options.archive_compression)?,
            ),
            OutputFormat::Wim => (
                "converted.wim",
                crate::wim::create_wim(&entries, "converted")?,
            ),
            _ => unreachable!("only archive targets reach this branch"),
        };
        return Ok(vec![ConvertedFile {
            name: PathBuf::from(name),
            bytes,
        }]);
    }

    if target == OutputFormat::Gzip {
        let mut converted = Vec::with_capacity(inputs.len());
        for (path, bytes) in inputs {
            converted.push(ConvertedFile {
                name: PathBuf::from(format!(
                    "{}.gz",
                    safe_file_name(path.to_string_lossy().as_ref())
                )),
                bytes: gzip_bytes(bytes, options.archive_compression)?,
            });
        }
        return Ok(converted);
    }

    let mut converted = Vec::new();
    for (path, bytes) in inputs {
        converted.extend(convert_bytes_with_video_config(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .as_ref(),
            bytes,
            target,
            options,
            video,
        )?);
    }
    Ok(converted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ConvertError;
    use crate::format::OutputFormat;
    #[test]
    fn rejects_empty_batches() {
        assert!(matches!(
            convert_batch(&[], OutputFormat::Json),
            Err(ConvertError::NoInputFiles)
        ));
    }
    #[test]
    fn reports_unsupported_format_pairs() {
        let error = convert_bytes("song.mp3", b"not audio", OutputFormat::Png).unwrap_err();
        assert!(matches!(error, ConvertError::Unsupported { .. }));
    }

    #[test]
    fn writes_pdf_and_document_pages_as_cbz() {
        let pdf = convert_bytes("note.txt", b"hello comic", OutputFormat::Pdf).unwrap();
        let cbz = convert_bytes("note.pdf", &pdf[0].bytes, OutputFormat::Cbz).unwrap();
        assert_eq!(cbz[0].name, PathBuf::from("note.cbz"));
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&cbz[0].bytes)).unwrap();
        assert_eq!(archive.len(), 1);
        let mut page = archive.by_index(0).unwrap();
        assert_eq!(page.name(), "page_001.png");
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut page, &mut bytes).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"));

        let html = convert_bytes("note.html", b"<h1>Comic</h1>", OutputFormat::Cbz).unwrap();
        assert_eq!(html[0].name, PathBuf::from("note.cbz"));
        let archive = zip::ZipArchive::new(std::io::Cursor::new(&html[0].bytes)).unwrap();
        assert_eq!(archive.len(), 1);
    }

    #[test]
    fn writes_cbt_and_cb7_comic_archives() {
        for target in [OutputFormat::Cbt, OutputFormat::Cb7] {
            let archive = convert_bytes("note.txt", b"hello comic", target).unwrap();
            assert_eq!(
                archive[0].name,
                PathBuf::from(format!("note.{}", target.extension()))
            );
            let entries =
                extract_archive(&archive[0].name.to_string_lossy(), &archive[0].bytes).unwrap();
            assert_eq!(entries.len(), 1, "{}", target.label());
            assert_eq!(entries[0].name, PathBuf::from("page_001.png"));
            assert!(entries[0].bytes.starts_with(b"\x89PNG"));
        }
    }

    #[test]
    fn illustrator_inputs_route_pdf_and_postscript_content() {
        let pdf =
            crate::document::text_to_pdf(b"vector art", ConversionOptions::default()).unwrap();
        let png = convert_bytes("art.ai", &pdf, OutputFormat::Png).unwrap();
        assert_eq!(png[0].name, PathBuf::from("art_0.png"));
        assert!(png[0].bytes.starts_with(b"\x89PNG"));

        let svg = convert_bytes("art.ai", &pdf, OutputFormat::Svg).unwrap();
        assert_eq!(svg[0].name, PathBuf::from("art_0.svg"));
        assert!(String::from_utf8_lossy(&svg[0].bytes).contains("<svg"));

        let passthrough = convert_bytes("art.ai", &pdf, OutputFormat::Pdf).unwrap();
        assert_eq!(passthrough[0].name, PathBuf::from("art.pdf"));
        assert_eq!(passthrough[0].bytes, pdf);

        for target in [
            OutputFormat::Jpeg,
            OutputFormat::Psd,
            OutputFormat::Ico,
            OutputFormat::Eps,
        ] {
            let files = convert_bytes("art.ai", &pdf, target).unwrap();
            assert_eq!(
                files[0].name,
                PathBuf::from(format!("art_0.{}", target.extension()))
            );
        }

        let html = convert_bytes("art.ai", &pdf, OutputFormat::Html).unwrap();
        assert!(String::from_utf8_lossy(&html[0].bytes).contains("vector art"));

        let pptx = convert_bytes("art.ai", &pdf, OutputFormat::Pptx).unwrap();
        assert_eq!(pptx[0].name, PathBuf::from("art.pptx"));
        assert!(pptx[0].bytes.starts_with(b"PK"));

        let png_fixture = crate::test_support::png_fixture();
        let eps = convert_bytes("logo.png", &png_fixture, OutputFormat::Eps).unwrap()[0]
            .bytes
            .clone();
        let ps_png = convert_bytes("logo.ai", &eps, OutputFormat::Png).unwrap();
        assert_eq!(ps_png[0].name, PathBuf::from("logo.png"));
        assert!(ps_png[0].bytes.starts_with(b"\x89PNG"));
        let ps_pdf = convert_bytes("logo.ai", &eps, OutputFormat::Pdf).unwrap();
        assert_eq!(ps_pdf[0].name, PathBuf::from("logo.pdf"));
        assert!(ps_pdf[0].bytes.starts_with(b"%PDF-"));
        let ps_svg = convert_bytes("logo.ai", &eps, OutputFormat::Svg).unwrap();
        assert_eq!(ps_svg[0].name, PathBuf::from("logo.svg"));
        assert!(String::from_utf8_lossy(&ps_svg[0].bytes).contains("<svg"));
        let ps_pptx = convert_bytes("logo.ai", &eps, OutputFormat::Pptx).unwrap();
        assert_eq!(ps_pptx[0].name, PathBuf::from("logo.pptx"));
        assert!(ps_pptx[0].bytes.starts_with(b"PK"));

        let invalid =
            convert_bytes("broken.ai", b"not an illustrator file", OutputFormat::Png).unwrap_err();
        assert!(matches!(invalid, ConvertError::Unsupported { .. }));
    }

    #[test]
    fn documents_and_html_become_pdf_compatible_ai() {
        let docx = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/sample-office.docx"),
        )
        .unwrap();
        let ai = convert_bytes("report.docx", &docx, OutputFormat::Ai).unwrap();
        assert_eq!(ai[0].name, PathBuf::from("report.ai"));
        assert!(ai[0].bytes.starts_with(b"%PDF-"));

        let html = convert_bytes("page.html", b"<h1>Hello</h1>", OutputFormat::Ai).unwrap();
        assert_eq!(html[0].name, PathBuf::from("page.ai"));
        assert!(html[0].bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn mrpack_is_repacked_as_zip() {
        let inputs = vec![(PathBuf::from("mod.json"), b"{}".to_vec())];
        let zip = convert_batch(&inputs, OutputFormat::Zip).unwrap();
        let repacked = convert_bytes("pack.mrpack", &zip[0].bytes, OutputFormat::Zip).unwrap();
        assert_eq!(repacked[0].name, PathBuf::from("pack.zip"));
        let entries = extract_archive("pack.zip", &repacked[0].bytes).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, PathBuf::from("mod.json"));
        assert_eq!(entries[0].bytes, b"{}");
    }

    #[test]
    fn repacks_archives_into_cbt_and_cb7() {
        let inputs = vec![
            (PathBuf::from("one.txt"), b"one".to_vec()),
            (PathBuf::from("two.txt"), b"two".to_vec()),
        ];
        let zip = convert_batch(&inputs, OutputFormat::Zip).unwrap();
        for target in [OutputFormat::Cbt, OutputFormat::Cb7] {
            let archive = convert_bytes("bundle.zip", &zip[0].bytes, target).unwrap();
            assert_eq!(
                archive[0].name,
                PathBuf::from(format!("bundle.{}", target.extension()))
            );
            let entries =
                extract_archive(&archive[0].name.to_string_lossy(), &archive[0].bytes).unwrap();
            assert_eq!(entries.len(), 2, "{}", target.label());
            assert_eq!(entries[0].name, PathBuf::from("one.txt"));
            assert_eq!(entries[0].bytes, b"one");
            assert_eq!(entries[1].name, PathBuf::from("two.txt"));
            assert_eq!(entries[1].bytes, b"two");
        }
    }
}

// SPDX-License-Identifier: GPL-2.0-or-later

//! Image-to-text ASCII art, matching the website's `image-to-txt` recipe.
//!
//! Each 16x24 pixel cell is sampled at six 8x8 regions and matched against the
//! recipe's character shape table by squared Euclidean distance. The shape
//! table is from zipsegv/image-to-txt (MIT License, Copyright (c) 2025
//! zipsegv), vendored in `image_text_font.rs`.

use crate::image_text_font::FONT;
use image::DynamicImage;

const CELL_WIDTH: usize = 16;
const CELL_HEIGHT: usize = 24;
const SHAPE_POSITIONS: [(f64, f64); 6] = [
    (0.0, 0.0),
    (0.5, 0.0),
    (0.0, 1.0 / 3.0),
    (0.5, 1.0 / 3.0),
    (0.0, 2.0 / 3.0),
    (0.5, 2.0 / 3.0),
];

fn grayscale(rgba: &[u8; 4]) -> f64 {
    let r = f64::from(rgba[0]) / 255.0;
    let g = f64::from(rgba[1]) / 255.0;
    let b = f64::from(rgba[2]) / 255.0;
    let a = f64::from(rgba[3]) / 255.0;
    0.299 * (r * a) + 0.587 * (g * a) + 0.114 * (b * a)
}

fn average_in_region(
    pixels: &[f64],
    width: usize,
    height: usize,
    start_x: usize,
    start_y: usize,
    region_width: usize,
    region_height: usize,
) -> f64 {
    let mut average = 0.0;
    let mut count = 0usize;
    for x in start_x..start_x + region_width {
        for y in start_y..start_y + region_height {
            if x < width && y < height {
                average += pixels[y * width + x];
            }
            count += 1;
        }
    }
    average / count as f64
}

fn distance_squared(a: &[f64; 6], b: &[f64; 6]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(left, right)| (left - right) * (left - right))
        .sum()
}

pub(crate) fn image_to_text(image: &DynamicImage) -> String {
    let rgba = image.to_rgba8();
    let width = rgba.width() as usize;
    let height = rgba.height() as usize;
    let pixels: Vec<f64> = rgba
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .map(grayscale)
        .collect();
    let mut output = String::new();
    let cell_rows = height.div_ceil(CELL_HEIGHT);
    let cell_columns = width.div_ceil(CELL_WIDTH);
    for cell_y in 0..cell_rows {
        for cell_x in 0..cell_columns {
            let mut shape = [0.0; 6];
            for (index, (position_x, position_y)) in SHAPE_POSITIONS.iter().enumerate() {
                let start_x = ((cell_x as f64 + position_x) * CELL_WIDTH as f64).floor() as usize;
                let start_y = ((cell_y as f64 + position_y) * CELL_HEIGHT as f64).floor() as usize;
                shape[index] = average_in_region(
                    &pixels,
                    width,
                    height,
                    start_x,
                    start_y,
                    CELL_WIDTH / 2,
                    CELL_HEIGHT / 3,
                );
            }
            let mut best = FONT[0].0;
            let mut best_distance = f64::INFINITY;
            for (text, candidate) in FONT {
                let distance = distance_squared(candidate, &shape);
                if distance < best_distance {
                    best_distance = distance;
                    best = text;
                }
            }
            output.push_str(best);
        }
        output.push('\n');
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbaImage};

    #[test]
    fn black_and_white_images_become_ascii_art() {
        let black =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(16, 24, image::Rgba([0, 0, 0, 255])));
        assert_eq!(image_to_text(&black), " \n");

        let white = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            16,
            24,
            image::Rgba([255, 255, 255, 255]),
        ));
        let text = image_to_text(&white);
        assert_eq!(text.lines().count(), 1);
        assert_eq!(text.trim_end().chars().count(), 1);
        assert_ne!(text, " \n");
    }

    #[test]
    fn png_and_jpeg_convert_to_text() {
        let image = DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            16,
            24,
            image::Rgba([255, 255, 255, 255]),
        ));
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let files =
            crate::convert::convert_bytes("photo.png", &png, crate::format::OutputFormat::Text)
                .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("photo.txt"));
        assert_eq!(files[0].bytes, image_to_text(&image).into_bytes());

        let mut jpeg = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let files =
            crate::convert::convert_bytes("photo.jpg", &jpeg, crate::format::OutputFormat::Text)
                .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("photo.txt"));
        assert!(!files[0].bytes.is_empty());
    }

    #[test]
    fn partial_cells_are_padded_with_black() {
        let image =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(17, 25, image::Rgba([0, 0, 0, 255])));
        let text = image_to_text(&image);
        assert_eq!(text, "  \n  \n");
    }
}

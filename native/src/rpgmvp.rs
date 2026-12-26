// SPDX-License-Identifier: GPL-2.0-or-later

//! RPG Maker MV encrypted image (`.rpgmvp`) decryption.
//!
//! The format is a 16-byte fake header followed by a PNG whose first 16 bytes
//! are XORed with a key derived from the 16 bytes after the fake header. The
//! algorithm matches the website's `rpgmvp-decrypter` recipe.

use crate::error::ConvertError;

const HEADER_LEN: usize = 16;
const FAKE_HEADER: [u8; HEADER_LEN] = [
    b'R', b'P', b'G', b'M', b'V', 0, 0, 0, 0, 3, 1, 0, 0, 0, 0, 0,
];
const PNG_HEADER: [u8; HEADER_LEN] = [
    0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D', b'R',
];

pub(crate) fn decrypt(input: &[u8]) -> Result<Vec<u8>, ConvertError> {
    if input.len() < HEADER_LEN * 2 {
        return Err(ConvertError::Rpgmvp(
            "the file is too short for an RPG Maker MV header".to_owned(),
        ));
    }
    if input[..HEADER_LEN] != FAKE_HEADER {
        return Err(ConvertError::Rpgmvp(
            "the fake header does not match the RPG Maker MV template".to_owned(),
        ));
    }
    let mut key = [0u8; HEADER_LEN];
    for index in 0..HEADER_LEN {
        key[index] = input[HEADER_LEN + index] ^ PNG_HEADER[index];
    }
    let mut output = input[HEADER_LEN..].to_vec();
    for index in 0..HEADER_LEN {
        output[index] ^= key[index];
    }
    if !output.starts_with(&PNG_HEADER) {
        return Err(ConvertError::Rpgmvp(
            "the decrypted bytes are not a PNG image".to_owned(),
        ));
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt(png: &[u8]) -> Vec<u8> {
        let mut key = [0u8; HEADER_LEN];
        for index in 0..HEADER_LEN {
            key[index] = png[index] ^ PNG_HEADER[index];
        }
        let mut output = Vec::with_capacity(HEADER_LEN + png.len());
        output.extend_from_slice(&FAKE_HEADER);
        output.extend_from_slice(png);
        for index in 0..HEADER_LEN {
            output[HEADER_LEN + index] ^= key[index];
        }
        output
    }

    #[test]
    fn decrypts_an_encrypted_png() {
        let mut png = PNG_HEADER.to_vec();
        png.extend_from_slice(b"rest-of-the-png");
        let encrypted = encrypt(&png);
        assert_eq!(decrypt(&encrypted).unwrap(), png);
    }

    #[test]
    fn converts_an_encrypted_image_to_png() {
        let image = image::RgbImage::from_pixel(3, 2, image::Rgb([10, 20, 30]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let encrypted = encrypt(&png);
        let files = crate::convert::convert_bytes(
            "sprite.rpgmvp",
            &encrypted,
            crate::format::OutputFormat::Png,
        )
        .unwrap();
        assert_eq!(files[0].name, std::path::PathBuf::from("sprite.png"));
        let decoded = image::load_from_memory(&files[0].bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
    }

    #[test]
    fn rejects_a_wrong_header() {
        let error = decrypt(b"not-an-rpgmvp-file-at-all").unwrap_err();
        assert!(matches!(error, ConvertError::Rpgmvp(_)));
    }
}

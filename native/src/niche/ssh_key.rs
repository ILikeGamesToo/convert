// SPDX-License-Identifier: GPL-2.0-or-later

//! OpenSSH Ed25519 private keys to PuTTY PPK version 3, matching the website's
//! sshKey handler. Only unencrypted Ed25519 keys are converted.

use crate::convert::ConvertedFile;
use crate::error::ConvertError;
use crate::format::OutputFormat;
use crate::options::ConversionOptions;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

fn corrupted() -> ConvertError {
    ConvertError::Niche {
        format: "OpenSSH key",
        message: "This key is corrupted or incomplete".to_owned(),
    }
}

fn read_pieces(bytes: &[u8], count: usize) -> Result<Vec<Vec<u8>>, ConvertError> {
    let mut pieces = Vec::with_capacity(count);
    let mut position = 0usize;
    while pieces.len() < count {
        if position + 4 > bytes.len() {
            return Err(corrupted());
        }
        let length = u32::from_be_bytes(
            bytes[position..position + 4]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        position += 4;
        if position + length > bytes.len() {
            return Err(corrupted());
        }
        pieces.push(bytes[position..position + length].to_vec());
        position += length;
    }
    Ok(pieces)
}

fn join_pieces(pieces: &[&[u8]]) -> Vec<u8> {
    let mut result = Vec::new();
    for piece in pieces {
        let length = piece.len() as u32;
        result.extend_from_slice(&length.to_be_bytes());
        result.extend_from_slice(piece);
    }
    result
}

fn strip_headers_and_whitespace(text: &str) -> String {
    let mut remaining = text;
    let mut stripped = String::with_capacity(text.len());
    while let Some(start) = remaining.find("-----") {
        stripped.push_str(&remaining[..start]);
        let after_start = &remaining[start + 5..];
        if let Some(end) = after_start.find("-----") {
            remaining = &after_start[end + 5..];
        } else {
            remaining = "";
            break;
        }
    }
    stripped.push_str(remaining);
    stripped
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn decode_openssh(input: &[u8]) -> Result<String, ConvertError> {
    let file_text = String::from_utf8_lossy(input);
    if !file_text.contains("BEGIN OPENSSH PRIVATE KEY") {
        return Err(ConvertError::Niche {
            format: "OpenSSH key",
            message: "This is not an OpenSSH private key".to_owned(),
        });
    }
    let base64_text = strip_headers_and_whitespace(&file_text);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(base64_text.as_bytes())
        .map_err(|_| corrupted())?;
    if bytes.len() < 15 {
        return Err(corrupted());
    }
    let cipher_pieces = read_pieces(&bytes[15..], 1)?;
    if String::from_utf8_lossy(&cipher_pieces[0]) != "none" {
        return Err(ConvertError::Niche {
            format: "OpenSSH key",
            message: "Keys with a password are not supported yet".to_owned(),
        });
    }
    if bytes.len() < 39 {
        return Err(corrupted());
    }
    let pieces = read_pieces(&bytes[39..], 2)?;
    let public_key = &pieces[0];
    let private_section = &pieces[1];
    if private_section.len() < 8 {
        return Err(corrupted());
    }
    let key_pieces = read_pieces(&private_section[8..], 4)?;
    let key_type = &key_pieces[0];
    let secret = &key_pieces[2];
    let raw_comment = &key_pieces[3];
    if String::from_utf8_lossy(key_type) != "ssh-ed25519" {
        return Err(ConvertError::Niche {
            format: "OpenSSH key",
            message: "Only Ed25519 keys are supported for now".to_owned(),
        });
    }
    if secret.len() < 32 {
        return Err(corrupted());
    }
    let private_key = join_pieces(&[&secret[..32]]);
    let mut comment = String::new();
    let mut in_newlines = false;
    for character in String::from_utf8_lossy(raw_comment).chars() {
        if matches!(character, '\r' | '\n') {
            if !in_newlines {
                comment.push(' ');
                in_newlines = true;
            }
        } else {
            comment.push(character);
            in_newlines = false;
        }
    }
    let comment_bytes = comment.as_bytes();
    let data_to_seal = join_pieces(&[key_type, b"none", comment_bytes, public_key, &private_key]);
    let mut mac = Hmac::<Sha256>::new_from_slice(&[0u8; 64]).map_err(|_| corrupted())?;
    mac.update(&data_to_seal);
    let mac_bytes = mac.finalize().into_bytes();
    let mac_text: String = mac_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let engine = base64::engine::general_purpose::STANDARD;
    let public_text = engine.encode(public_key);
    let public_lines = format!(
        "{}\r\n{}",
        &public_text[..public_text.len().min(64)],
        &public_text[public_text.len().min(64)..]
    );
    let private_text = engine.encode(&private_key);
    let output = [
        "PuTTY-User-Key-File-3: ssh-ed25519".to_owned(),
        "Encryption: none".to_owned(),
        format!("Comment: {comment}"),
        "Public-Lines: 2".to_owned(),
        public_lines,
        "Private-Lines: 1".to_owned(),
        private_text,
        format!("Private-MAC: {mac_text}"),
        String::new(),
    ]
    .join("\r\n");
    Ok(output)
}

pub(crate) fn try_convert(
    input_name: &str,
    input: &[u8],
    extension: &str,
    target: OutputFormat,
    _options: ConversionOptions,
) -> Result<Option<Vec<ConvertedFile>>, ConvertError> {
    if target != OutputFormat::Ppk {
        return Ok(None);
    }
    if extension != "key"
        && !input
            .windows(25)
            .any(|window| window == b"BEGIN OPENSSH PRIVATE KEY")
    {
        return Ok(None);
    }
    let bytes = decode_openssh(input)?;
    let name = crate::shared::output_name(input_name, target.extension());
    Ok(Some(vec![ConvertedFile {
        name,
        bytes: bytes.into_bytes(),
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_openssh_key(key_type: &str, comment: &str, public: &[u8], secret: &[u8]) -> String {
        let engine = base64::engine::general_purpose::STANDARD;
        let mut blob = Vec::new();
        blob.extend_from_slice(b"openssh-key-v1\0");
        blob.extend_from_slice(&join_pieces(&[b"none", b"none", b""]));
        blob.extend_from_slice(&1u32.to_be_bytes());
        let inner = join_pieces(&[b"ssh-ed25519", public]);
        blob.extend_from_slice(&join_pieces(&[&inner]));
        let mut private_section = vec![1, 2, 3, 4, 5, 6, 7, 8];
        private_section.extend_from_slice(&join_pieces(&[
            key_type.as_bytes(),
            public,
            secret,
            comment.as_bytes(),
        ]));
        blob.extend_from_slice(&join_pieces(&[&private_section]));
        format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----\n",
            engine.encode(&blob)
        )
    }

    #[test]
    fn converts_an_unencrypted_ed25519_key_to_ppk() {
        let public = [7u8; 32];
        let secret = [9u8; 64];
        let key = encode_openssh_key("ssh-ed25519", "test key", &public, &secret);
        let files = try_convert(
            "id.key",
            key.as_bytes(),
            "key",
            OutputFormat::Ppk,
            ConversionOptions::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(files[0].name.to_string_lossy(), "id.ppk");
        let text = String::from_utf8(files[0].bytes.clone()).unwrap();
        assert!(text.starts_with(
            "PuTTY-User-Key-File-3: ssh-ed25519\r\nEncryption: none\r\nComment: test key\r\n"
        ));
        assert!(text.ends_with("\r\n"));
        assert!(text.contains("Private-MAC: "));
        assert_eq!(text.matches("Private-MAC: ").count(), 1);
    }

    #[test]
    fn rejects_encrypted_and_non_ed25519_keys() {
        let public = [7u8; 32];
        let secret = [9u8; 64];
        let encrypted = encode_openssh_key("ssh-ed25519", "x", &public, &secret)
            .replace("bm9uZQ", "YWVzMjU2LWN0cg");
        assert!(try_convert(
            "id.key",
            encrypted.as_bytes(),
            "key",
            OutputFormat::Ppk,
            ConversionOptions::default(),
        )
        .is_err());
        let rsa = encode_openssh_key("ssh-rsa", "x", &public, &secret);
        assert!(try_convert(
            "id.key",
            rsa.as_bytes(),
            "key",
            OutputFormat::Ppk,
            ConversionOptions::default(),
        )
        .is_err());
    }
}

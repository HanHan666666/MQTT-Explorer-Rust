//! Parsing and size validation for payloads entered in the publish composer.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use bytes::Bytes;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadInputMode {
    Utf8,
    /// Text editor modes preserve the exact entered bytes on publish. Formatting
    /// is explicit so editing mode never silently rewrites a broker payload.
    Xml,
    Json,
    Hex,
    Base64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PayloadParseError {
    TooLarge { max_bytes: usize },
    InvalidHex,
    InvalidBase64,
}

impl fmt::Display for PayloadParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { max_bytes } => write!(f, "Payload exceeds the {max_bytes}-byte limit"),
            Self::InvalidHex => write!(
                f,
                "Enter complete hex bytes, for example 00125a, 00 12 5a or 0x00 0x12 0x5a"
            ),
            Self::InvalidBase64 => write!(
                f,
                "Invalid Base64 payload; use standard Base64 with padding"
            ),
        }
    }
}

pub fn parse_payload(
    mode: PayloadInputMode,
    text: &str,
    max_bytes: usize,
) -> Result<Bytes, PayloadParseError> {
    let too_large = || PayloadParseError::TooLarge { max_bytes };
    match mode {
        PayloadInputMode::Utf8 | PayloadInputMode::Xml | PayloadInputMode::Json => {
            if text.len() > max_bytes {
                return Err(too_large());
            }
            Ok(Bytes::copy_from_slice(text.as_bytes()))
        }
        PayloadInputMode::Hex => {
            let mut digits = 0;
            for token in text.split_ascii_whitespace() {
                if let Some(byte) = hex_byte_literal(token) {
                    // An explicit byte cannot complete a preceding half-byte.
                    if digits % 2 != 0 || byte.len() != 2 {
                        return Err(PayloadParseError::InvalidHex);
                    }
                    digits += 2;
                } else {
                    digits += token.len();
                }
            }
            if digits % 2 != 0 {
                return Err(PayloadParseError::InvalidHex);
            }
            if digits / 2 > max_bytes {
                return Err(too_large());
            }
            let mut result = Vec::with_capacity(digits / 2);
            let mut high = None;
            for byte in text
                .split_ascii_whitespace()
                .flat_map(|token| hex_byte_literal(token).unwrap_or(token).bytes())
            {
                let digit = match byte {
                    b'0'..=b'9' => byte - b'0',
                    b'a'..=b'f' => byte - b'a' + 10,
                    b'A'..=b'F' => byte - b'A' + 10,
                    _ => return Err(PayloadParseError::InvalidHex),
                };
                if let Some(first) = high.take() {
                    result.push(first << 4 | digit);
                } else {
                    high = Some(digit);
                }
            }
            Ok(Bytes::from(result))
        }
        PayloadInputMode::Base64 => {
            let encoded_len = text.bytes().filter(|b| !b.is_ascii_whitespace()).count();
            if encoded_len % 4 != 0 {
                return Err(PayloadParseError::InvalidBase64);
            }
            let padding = text
                .bytes()
                .rev()
                .filter(|b| !b.is_ascii_whitespace())
                .take_while(|b| *b == b'=')
                .count();
            if padding > 2 {
                return Err(PayloadParseError::InvalidBase64);
            }
            let decoded_len = (encoded_len / 4)
                .checked_mul(3)
                .and_then(|len| len.checked_sub(padding))
                .ok_or(PayloadParseError::InvalidBase64)?;
            if decoded_len > max_bytes {
                return Err(too_large());
            }
            let encoded: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
            STANDARD
                .decode(encoded)
                .map(Bytes::from)
                .map_err(|_| PayloadParseError::InvalidBase64)
        }
    }
}

fn hex_byte_literal(token: &str) -> Option<&str> {
    token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binary_hex_and_base64_with_whitespace() {
        assert_eq!(
            parse_payload(PayloadInputMode::Hex, "00 ff\n", 2).unwrap(),
            &[0, 255][..]
        );
        assert_eq!(
            parse_payload(PayloadInputMode::Base64, "AP\n8=", 2).unwrap(),
            &[0, 255][..]
        );
    }

    #[test]
    fn accepts_each_prefixed_hex_byte_without_changing_existing_pairs() {
        for text in ["0x00 0x12 0x5a", "00\t0X12\n5 A", "00125a"] {
            assert_eq!(
                parse_payload(PayloadInputMode::Hex, text, 3).unwrap(),
                &[0x00, 0x12, 0x5a][..]
            );
            assert_eq!(
                parse_payload(PayloadInputMode::Hex, text, 2),
                Err(PayloadParseError::TooLarge { max_bytes: 2 })
            );
        }
        for text in ["0x", "0x1", "0x1234", "1 0x12 3", "0xgg"] {
            assert_eq!(
                parse_payload(PayloadInputMode::Hex, text, 16),
                Err(PayloadParseError::InvalidHex)
            );
        }
    }

    #[test]
    fn rejects_invalid_encodings() {
        assert_eq!(
            parse_payload(PayloadInputMode::Hex, "a", 10),
            Err(PayloadParseError::InvalidHex)
        );
        assert_eq!(
            parse_payload(PayloadInputMode::Hex, "zz", 10),
            Err(PayloadParseError::InvalidHex)
        );
        for text in ["!!!!", "AA=A", "AB==", "AA", "===="] {
            assert_eq!(
                parse_payload(PayloadInputMode::Base64, text, 10),
                Err(PayloadParseError::InvalidBase64)
            );
        }
    }

    #[test]
    fn enforces_decoded_byte_limit_and_utf8_byte_length() {
        for (mode, text) in [
            (PayloadInputMode::Utf8, "é"),
            (PayloadInputMode::Xml, "é"),
            (PayloadInputMode::Json, "é"),
            (PayloadInputMode::Hex, "00ff"),
            (PayloadInputMode::Base64, "AP8="),
        ] {
            assert_eq!(
                parse_payload(mode, text, 1),
                Err(PayloadParseError::TooLarge { max_bytes: 1 })
            );
            assert_eq!(parse_payload(mode, text, 2).unwrap().len(), 2);
        }
    }

    #[test]
    fn round_trips_arbitrary_bytes_and_empty_payloads() {
        let data: Vec<u8> = (0..=255).collect();
        let encoded = STANDARD.encode(&data);
        assert_eq!(
            parse_payload(PayloadInputMode::Base64, &encoded, data.len()).unwrap(),
            data
        );
        for mode in [
            PayloadInputMode::Utf8,
            PayloadInputMode::Xml,
            PayloadInputMode::Json,
            PayloadInputMode::Hex,
            PayloadInputMode::Base64,
        ] {
            assert!(parse_payload(mode, "", 0).unwrap().is_empty());
        }
    }
}

//! Compression is a Value-view transform, independent of the display format.

use std::io::Read as _;

use lz4_flex::{block, frame::FrameDecoder};
use thiserror::Error;

use crate::{DecodeError, Format, Limits, Preview, decode};

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;
const AUTO_PROBE_INPUT: usize = 64 * KIB;
const AUTO_PROBE_OUTPUT: usize = 256 * KIB;
const AUTO_FRAME_OUTPUT: usize = 4 * MIB;
const MANUAL_OUTPUT: usize = 16 * MIB;
// lz4_flex can use three 4 MiB block buffers and a 64 KiB linked-block window.
const LZ4_FRAME_SCRATCH: usize = 12 * MIB + 64 * KIB;
const LZ4_MAGIC: &[u8] = &[0x04, 0x22, 0x4d, 0x18];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Compression {
    #[default]
    Auto,
    Original,
    Codec(Codec),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Codec {
    Lz4Frame,
    Lz4Block,
}

struct CodecSpec {
    id: Codec,
    name: &'static str,
    magic: Option<&'static [u8]>,
    auto_limit: usize,
    scratch: usize,
    decode: fn(&[u8], usize) -> Result<Vec<u8>, CompressionError>,
}

// Future signature-based codecs go here. A codec without a signature is
// manual-only unless it is explicitly chosen as the single bounded probe.
const CODECS: [CodecSpec; 2] = [
    CodecSpec {
        id: Codec::Lz4Frame,
        name: "LZ4 Frame",
        magic: Some(LZ4_MAGIC),
        auto_limit: AUTO_FRAME_OUTPUT,
        scratch: LZ4_FRAME_SCRATCH,
        decode: lz4_frame,
    },
    CodecSpec {
        id: Codec::Lz4Block,
        name: "LZ4 Block",
        magic: None,
        auto_limit: AUTO_PROBE_OUTPUT,
        scratch: 0,
        decode: lz4_block,
    },
];
const BLOCK_PROBE: Codec = Codec::Lz4Block;

pub fn codecs() -> impl Iterator<Item = Codec> {
    CODECS.iter().map(|spec| spec.id)
}

impl Codec {
    fn spec(self) -> &'static CodecSpec {
        CODECS
            .iter()
            .find(|spec| spec.id == self)
            .expect("each registered codec has one specification")
    }

    pub fn label(self) -> &'static str {
        self.spec().name
    }
}

#[derive(Debug, Error, Eq, PartialEq)]
pub enum CompressionError {
    #[error("invalid, incomplete, or unsupported compressed data")]
    Invalid,
    #[error("decompressed data exceeds the {mib} MiB limit")]
    OutputLimit { mib: usize },
}

#[derive(Debug, Eq, PartialEq)]
pub enum ValueFallback {
    Binary,
    InvalidJson,
    Compression {
        codec: Codec,
        error: CompressionError,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ValueSource {
    Original,
    Decompressed { codec: Codec, bytes: usize },
}

#[derive(Debug, Eq, PartialEq)]
pub struct ValuePreview {
    pub preview: Preview,
    pub source: ValueSource,
    pub format: Format,
    pub fallback: Option<ValueFallback>,
}

#[derive(Clone, Copy)]
enum Attempt {
    Original,
    Decode {
        codec: Codec,
        cap: usize,
        probe: bool,
    },
}

fn attempt(payload: &[u8], mode: Compression) -> Attempt {
    match mode {
        Compression::Original => Attempt::Original,
        Compression::Codec(codec) => Attempt::Decode {
            codec,
            cap: MANUAL_OUTPUT,
            probe: false,
        },
        Compression::Auto => {
            if let Some(spec) = CODECS
                .iter()
                .find(|spec| spec.magic.is_some_and(|magic| payload.starts_with(magic)))
            {
                Attempt::Decode {
                    codec: spec.id,
                    cap: spec.auto_limit,
                    probe: false,
                }
            } else if !payload.is_empty() && payload.len() <= AUTO_PROBE_INPUT {
                // Classify text inside the worker. Admission only reads signatures.
                Attempt::Decode {
                    codec: BLOCK_PROBE,
                    cap: BLOCK_PROBE.spec().auto_limit,
                    probe: true,
                }
            } else {
                Attempt::Original
            }
        }
    }
}

fn check_input(payload: &[u8], limits: Limits) -> Result<(), DecodeError> {
    if payload.len() > limits.max_input_bytes {
        return Err(DecodeError::InputTooLarge {
            actual: payload.len(),
            limit: limits.max_input_bytes,
        });
    }
    Ok(())
}

pub(super) fn reserve(
    payload: &[u8],
    format: Format,
    mode: Compression,
    limits: Limits,
) -> Result<u32, DecodeError> {
    check_input(payload, limits)?;
    let (expanded, scratch, probe) = match attempt(payload, mode) {
        Attempt::Original => (0, 0, false),
        Attempt::Decode { codec, cap, probe } => (cap, codec.spec().scratch, probe),
    };
    // JSON validation/formatting may need a scratch buffer as large as either
    // input. A raw probe validates JSON even when the requested format is Hex.
    let parse = if matches!(format, Format::Json | Format::Utf8) || probe {
        // UTF-8 display can also validate a NUL-terminated decompressed JSON value.
        expanded.max(if format == Format::Json {
            payload.len()
        } else {
            0
        })
    } else {
        0
    };
    payload
        .len()
        .checked_add(expanded)
        .and_then(|n| n.checked_add(scratch))
        .and_then(|n| n.checked_add(parse))
        .and_then(|n| n.checked_add(limits.max_output_bytes.checked_mul(2)?))
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(DecodeError::InvalidBudget)
}

pub(super) fn preview_value(
    payload: &[u8],
    format: Format,
    mode: Compression,
    limits: Limits,
) -> Result<ValuePreview, DecodeError> {
    check_input(payload, limits)?;
    let mut decoded = None;
    let mut source = ValueSource::Original;
    let mut fallback = None;
    if let Attempt::Decode { codec, cap, probe } = attempt(payload, mode)
        && (!probe || !is_text(payload))
    {
        match (codec.spec().decode)(payload, cap) {
            Ok(bytes) => {
                // Some publishers compress a C string with its final NUL. Only
                // remove one byte, and only when it leaves a complete JSON value.
                let normalized = if probe || matches!(format, Format::Utf8 | Format::Json) {
                    bytes
                        .strip_suffix(&[0])
                        .filter(|text| is_structured_json(text))
                } else {
                    None
                };
                if !probe || normalized.is_some() || is_structured_json(&bytes) {
                    let length = normalized.map_or(bytes.len(), <[u8]>::len);
                    source = ValueSource::Decompressed {
                        codec,
                        bytes: bytes.len(),
                    };
                    decoded = Some((bytes, length));
                }
            }
            Err(error) if !probe => {
                fallback = Some(ValueFallback::Compression { codec, error });
            }
            Err(_) => {} // A signatureless probe is not evidence of compression.
        }
    }
    let mut effective = format;
    let data = match &decoded {
        Some((bytes, len)) if matches!(format, Format::Utf8 | Format::Json) => &bytes[..*len],
        Some((bytes, _)) => bytes,
        None => payload,
    };
    if fallback.is_some() {
        effective = Format::Hex;
    } else if matches!(format, Format::Utf8 | Format::Json) && !is_text(data) {
        effective = Format::Hex;
        fallback = Some(ValueFallback::Binary);
    }
    let limits = Limits {
        max_input_bytes: limits.max_input_bytes.max(data.len()),
        ..limits
    };
    let preview = match decode(data, effective, limits) {
        Err(DecodeError::InvalidJson(_)) => {
            effective = Format::Utf8;
            fallback = Some(ValueFallback::InvalidJson);
            decode(data, effective, limits)?
        }
        result => result?,
    };
    Ok(ValuePreview {
        preview,
        source,
        format: effective,
        fallback,
    })
}

fn is_text(bytes: &[u8]) -> bool {
    // C0/DEL control bytes are not printable payload text. Keep normal whitespace.
    !bytes
        .iter()
        .any(|&b| b < b' ' && !matches!(b, b'\t' | b'\n' | b'\r') || b == 127)
        && std::str::from_utf8(bytes).is_ok()
}

fn is_structured_json(bytes: &[u8]) -> bool {
    matches!(
        bytes.iter().copied().find(|b| !b.is_ascii_whitespace()),
        Some(b'{' | b'[')
    ) && decode(
        bytes,
        Format::Json,
        Limits {
            max_input_bytes: bytes.len(),
            max_output_bytes: 0,
        },
    )
    .is_ok()
}

fn lz4_block(input: &[u8], cap: usize) -> Result<Vec<u8>, CompressionError> {
    // The LZ4 token/extension scheme expands by less than 255x. This bound
    // avoids reserving a multi-megabyte output for a tiny manual decode.
    let bound = input.len().saturating_mul(255).min(cap);
    let mut output = vec![0; bound];
    let count = block::decompress_into(input, &mut output).map_err(|error| match error {
        block::DecompressError::OutputTooSmall { .. } => output_limit(cap),
        _ => CompressionError::Invalid,
    })?;
    output.truncate(count);
    Ok(output)
}

fn output_limit(cap: usize) -> CompressionError {
    CompressionError::OutputLimit { mib: cap / MIB }
}

fn lz4_frame(input: &[u8], cap: usize) -> Result<Vec<u8>, CompressionError> {
    // FrameDecoder treats EOF before a block header as ordinary end of input.
    // Require an explicit end mark and one complete standard frame first.
    check_frame_end(input, cap)?;
    let mut decoder = FrameDecoder::new(input);
    let mut output = Vec::new();
    let mut chunk = [0; 32 * KIB];
    loop {
        let count = decoder
            .read(&mut chunk)
            .map_err(|_| CompressionError::Invalid)?;
        if count == 0 {
            break;
        }
        let needed = output.len() + count;
        if needed > cap {
            return Err(output_limit(cap));
        }
        if needed > output.capacity() {
            // Grow geometrically without requesting a buffer above the byte cap.
            let next = output.capacity().saturating_mul(2).max(needed).min(cap);
            output.reserve_exact(next - output.len());
        }
        output.extend_from_slice(&chunk[..count]);
    }
    if !decoder.get_ref().is_empty() {
        return Err(CompressionError::Invalid);
    }
    Ok(output)
}

fn check_frame_end(input: &[u8], cap: usize) -> Result<(), CompressionError> {
    fn take<'a>(remaining: &mut &'a [u8], len: usize) -> Result<&'a [u8], CompressionError> {
        let (head, tail) = remaining
            .split_at_checked(len)
            .ok_or(CompressionError::Invalid)?;
        *remaining = tail;
        Ok(head)
    }

    let mut rest = input
        .strip_prefix(LZ4_MAGIC)
        .ok_or(CompressionError::Invalid)?;
    let flags = take(&mut rest, 2)?[0]; // FLG and BD; the library validates both.
    if flags & 0x08 != 0 {
        let size = u64::from_le_bytes(
            *take(&mut rest, 8)?
                .first_chunk()
                .ok_or(CompressionError::Invalid)?,
        );
        if size > cap as u64 {
            return Err(output_limit(cap));
        }
    }
    if flags & 0x01 != 0 {
        return Err(CompressionError::Invalid); // No preset dictionaries are supplied.
    }
    take(&mut rest, 1)?; // Header checksum.
    loop {
        let header = u32::from_le_bytes(
            *take(&mut rest, 4)?
                .first_chunk()
                .ok_or(CompressionError::Invalid)?,
        );
        if header == 0 {
            break;
        }
        let len = (header & 0x7fff_ffff) as usize;
        if len == 0 {
            return Err(CompressionError::Invalid);
        }
        take(&mut rest, len)?;
        if flags & 0x10 != 0 {
            take(&mut rest, 4)?;
        }
    }
    if flags & 0x04 != 0 {
        take(&mut rest, 4)?;
    }
    if !rest.is_empty() {
        return Err(CompressionError::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Content, DecoderPool};
    use std::io::Write as _;

    const LIMITS: Limits = Limits {
        max_input_bytes: 16 * MIB,
        max_output_bytes: MIB,
    };

    fn encode_frame(data: &[u8]) -> Vec<u8> {
        let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn detects_nul_terminated_json_in_literal_and_match_blocks() {
        for (block, expected) in [
            (&b"\x80{\"x\":1}\0"[..], &b"{\"x\":1}"[..]),
            // One literal `A` followed by an overlapping match of eight bytes.
            (
                &b"\x74{\"x\":\"A\x01\x00\x90\",\"y\":7}\0"[..],
                &b"{\"x\":\"AAAAAAAAA\",\"y\":7}"[..],
            ),
        ] {
            let value = preview_value(block, Format::Utf8, Compression::Auto, LIMITS).unwrap();
            assert_eq!(
                value.source,
                ValueSource::Decompressed {
                    codec: Codec::Lz4Block,
                    bytes: expected.len() + 1
                }
            );
            assert_eq!(
                value.preview.content,
                Content::Text(std::str::from_utf8(expected).unwrap().into())
            );
            assert!(value.fallback.is_none());
            let binary = preview_value(block, Format::Raw, Compression::Auto, LIMITS).unwrap();
            assert_eq!(
                binary.preview.content,
                Content::Bytes([expected, &[0]].concat())
            );
            let raw = preview_value(block, Format::Raw, Compression::Original, LIMITS).unwrap();
            assert_eq!(raw.preview.content, Content::Bytes(block.to_vec()));
        }
    }

    #[test]
    fn raw_plain_text_needs_manual_selection_and_invalid_data_stays_hex() {
        let ordinary = b"{\"temp\":22}";
        let plain = preview_value(ordinary, Format::Utf8, Compression::Auto, LIMITS).unwrap();
        assert_eq!(plain.source, ValueSource::Original);
        assert_eq!(plain.preview.content, Content::Text("{\"temp\":22}".into()));
        let manual = Compression::Codec(Codec::Lz4Block);
        let text = b"\xb0temperature";
        let auto = preview_value(text, Format::Utf8, Compression::Auto, LIMITS).unwrap();
        assert_eq!(auto.fallback, Some(ValueFallback::Binary));
        let value = preview_value(text, Format::Json, manual, LIMITS).unwrap();
        assert_eq!(value.fallback, Some(ValueFallback::InvalidJson));
        assert_eq!(value.preview.content, Content::Text("temperature".into()));
        for invalid in [&b"\xff"[..], &b"\x11X\0\0"[..]] {
            let value = preview_value(invalid, Format::Utf8, manual, LIMITS).unwrap();
            assert_eq!(value.source, ValueSource::Original);
            assert_eq!(value.format, Format::Hex);
            assert_eq!(
                value.fallback,
                Some(ValueFallback::Compression {
                    codec: Codec::Lz4Block,
                    error: CompressionError::Invalid
                })
            );
        }
    }

    #[test]
    fn validates_standard_frames_and_rejects_missing_end_or_trailing_data() {
        let data = b"{\"temp\":22}";
        let encoded = encode_frame(data);
        let value = preview_value(&encoded, Format::Json, Compression::Auto, LIMITS).unwrap();
        assert_eq!(
            value.source,
            ValueSource::Decompressed {
                codec: Codec::Lz4Frame,
                bytes: data.len()
            }
        );
        assert_eq!(
            value.preview.content,
            Content::Text("{\n  \"temp\": 22\n}".into())
        );
        for invalid in [
            &encoded[..4],
            &encoded[..encoded.len() - 4],
            &[encoded.as_slice(), &[1]].concat(),
        ] {
            let value = preview_value(invalid, Format::Utf8, Compression::Auto, LIMITS).unwrap();
            assert_eq!(
                value.fallback,
                Some(ValueFallback::Compression {
                    codec: Codec::Lz4Frame,
                    error: CompressionError::Invalid
                })
            );
            assert_eq!(value.source, ValueSource::Original);
        }
    }

    #[tokio::test]
    async fn manual_expansion_exceeds_auto_and_preview_budgets_but_stops_at_hard_limit() {
        let bytes = vec![b'x'; AUTO_FRAME_OUTPUT + 1];
        let frame = bytes::Bytes::from(encode_frame(&bytes));
        let pool = DecoderPool::new(2, 72 * MIB as u32).unwrap();
        let auto = pool
            .preview_value(frame.clone(), Format::Utf8, Compression::Auto, LIMITS)
            .await
            .unwrap();
        assert_eq!(
            auto.fallback,
            Some(ValueFallback::Compression {
                codec: Codec::Lz4Frame,
                error: output_limit(AUTO_FRAME_OUTPUT)
            })
        );
        let manual = pool
            .preview_value(
                frame,
                Format::Utf8,
                Compression::Codec(Codec::Lz4Frame),
                LIMITS,
            )
            .await
            .unwrap();
        assert_eq!(
            manual.source,
            ValueSource::Decompressed {
                codec: Codec::Lz4Frame,
                bytes: bytes.len()
            }
        );
        assert!(manual.preview.truncated);
        assert!(matches!(manual.preview.content, Content::Text(text) if text.len() == MIB));
        let oversized = block::compress(&vec![b'x'; MANUAL_OUTPUT + 1]);
        assert_eq!(
            lz4_block(&oversized, MANUAL_OUTPUT),
            Err(output_limit(MANUAL_OUTPUT))
        );
    }
}

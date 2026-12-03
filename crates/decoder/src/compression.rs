//! Payload compression detection and decoding, independent of display or export format.

use crate::Content;
use flate2::bufread::MultiGzDecoder;
use lz4_flex::{block, frame::FrameDecoder};
use ruzstd::decoding::{StreamingDecoder, errors::FrameDecoderError};
use serde::{Deserialize, Serialize};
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
// Gzip's optional header fields and DEFLATE workspace are bounded independently of output.
const GZIP_SCRATCH: usize = 512 * KIB;
const GZIP_MAGIC: &[u8] = &[0x1f, 0x8b, 0x08];
// Bound the history window separately from the output. A small streaming frame
// may declare a large window even when it expands to only a handful of bytes.
const ZSTD_WINDOW: usize = 16 * MIB;
// Allow for the window, ring-buffer growth slack and per-block decode tables.
const ZSTD_SCRATCH: usize = ZSTD_WINDOW + 2 * MIB;
const ZSTD_MAGIC: &[u8] = &[0x28, 0xb5, 0x2f, 0xfd];

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Compression {
    #[default]
    Auto,
    Original,
    Codec(Codec),
}

impl Compression {
    pub fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Codec {
    Lz4Frame,
    Lz4Block,
    Gzip,
    Zstd,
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
const CODECS: [CodecSpec; 4] = [
    CodecSpec {
        id: Codec::Gzip,
        name: "Gzip",
        magic: Some(GZIP_MAGIC),
        auto_limit: AUTO_FRAME_OUTPUT,
        scratch: GZIP_SCRATCH,
        decode: gzip,
    },
    CodecSpec {
        id: Codec::Zstd,
        name: "Zstandard (zstd)",
        magic: Some(ZSTD_MAGIC),
        auto_limit: AUTO_FRAME_OUTPUT,
        scratch: ZSTD_SCRATCH,
        decode: zstd,
    },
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
    #[error("this frame requires an external dictionary")]
    DictionaryRequired,
    #[error("this frame requires a window larger than {mib} MiB")]
    WindowLimit { mib: usize },
    #[error("decompressed data exceeds the {mib} MiB limit")]
    OutputLimit { mib: usize },
    #[error("decompressed data exceeds the {bytes} byte limit")]
    OutputByteLimit { bytes: usize },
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

fn attempt(payload: &[u8], mode: Compression, max_expanded: usize) -> Attempt {
    let choice = match mode {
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
    };
    match choice {
        Attempt::Decode { codec, cap, probe } => Attempt::Decode {
            codec,
            cap: cap.min(max_expanded),
            probe,
        },
        Attempt::Original => Attempt::Original,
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
    max_expanded: usize,
) -> Result<u32, DecodeError> {
    check_input(payload, limits)?;
    let (expanded, scratch, probe) = match attempt(payload, mode, max_expanded) {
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

struct ExpandedPayload {
    codec: Codec,
    bytes: Vec<u8>,
    text_len: usize,
    validated_json: bool,
}

fn expand(
    payload: &[u8],
    mode: Compression,
    max_expanded: usize,
    text_output: bool,
) -> Result<Option<ExpandedPayload>, (Codec, CompressionError)> {
    let Attempt::Decode { codec, cap, probe } = attempt(payload, mode, max_expanded) else {
        return Ok(None);
    };
    if probe && is_text(payload) {
        return Ok(None);
    }
    let bytes = match (codec.spec().decode)(payload, cap) {
        Ok(bytes) => bytes,
        // A signatureless probe is not evidence of compression.
        Err(_) if probe => return Ok(None),
        Err(error) => return Err((codec, error)),
    };
    // Some publishers compress a C string with its final NUL. Omit it from
    // textual output only when the remainder is a complete JSON object or array.
    let without_nul = bytes.strip_suffix(&[0]);
    let json_candidate = without_nul.unwrap_or(&bytes);
    let validated_json =
        (probe || (text_output && without_nul.is_some())) && is_structured_json(json_candidate);
    if probe && !validated_json {
        return Ok(None);
    }
    let text_len = if validated_json {
        json_candidate.len()
    } else {
        bytes.len()
    };
    Ok(Some(ExpandedPayload {
        codec,
        bytes,
        text_len,
        validated_json,
    }))
}

pub struct ExpandedFilePayload {
    pub codec: Codec,
    pub bytes: Vec<u8>,
    pub validated_json: bool,
    pub decoded_len: usize,
}

pub fn expand_for_file(
    payload: &[u8],
    mode: Compression,
) -> Result<Option<ExpandedFilePayload>, CompressionError> {
    let expanded = expand(payload, mode, MANUAL_OUTPUT, true).map_err(|(_, error)| error)?;
    Ok(expanded.map(|mut value| {
        let decoded_len = value.bytes.len();
        value.bytes.truncate(value.text_len);
        ExpandedFilePayload {
            codec: value.codec,
            bytes: value.bytes,
            validated_json: value.validated_json,
            decoded_len,
        }
    }))
}

pub fn payload_text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok().filter(|text| {
        !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    })
}

pub struct PayloadPreview {
    pub content: Content,
    pub decoded_from: Option<Codec>,
    pub decoded_len: Option<usize>,
    pub content_len: usize,
    pub decode_error: Option<CompressionError>,
}

pub fn payload_preview(
    payload: &[u8],
    mode: Compression,
    limits: Limits,
) -> Result<PayloadPreview, DecodeError> {
    check_input(payload, limits)?;
    let (expanded, decode_error) = match expand_for_file(payload, mode) {
        Ok(expanded) => (expanded, None),
        Err(error) => (None, Some(error)),
    };
    let bytes = expanded
        .as_ref()
        .map_or(payload, |value| value.bytes.as_slice());
    let cap = bytes.len().min(limits.max_output_bytes);
    let content = match payload_text(bytes) {
        Some(text) => Content::Text(text[..text.floor_char_boundary(cap)].to_owned()),
        None => Content::Bytes(bytes[..cap].to_vec()),
    };
    Ok(PayloadPreview {
        content,
        decoded_from: expanded.as_ref().map(|value| value.codec),
        decoded_len: expanded.as_ref().map(|value| value.decoded_len),
        content_len: bytes.len(),
        decode_error,
    })
}

/// Expand one payload on a blocking export worker using the Value detection
/// rules and per-codec limits. The result is complete, including non-text bytes.
pub fn expand_for_export(
    payload: &[u8],
    mode: Compression,
) -> Result<Option<(Codec, Vec<u8>)>, CompressionError> {
    Ok(expand_for_file(payload, mode)?.map(|value| (value.codec, value.bytes)))
}

/// Synchronous bounded transform for callers that already own a blocking lane.
pub fn preview_value(
    payload: &[u8],
    format: Format,
    mode: Compression,
    limits: Limits,
    max_expanded: usize,
) -> Result<ValuePreview, DecodeError> {
    check_input(payload, limits)?;
    let text_output = matches!(format, Format::Utf8 | Format::Json);
    let (decoded, mut fallback) = match expand(payload, mode, max_expanded, text_output) {
        Ok(decoded) => (decoded, None),
        Err((codec, error)) => (None, Some(ValueFallback::Compression { codec, error })),
    };
    let source =
        decoded
            .as_ref()
            .map_or(ValueSource::Original, |value| ValueSource::Decompressed {
                codec: value.codec,
                bytes: value.bytes.len(),
            });
    let mut effective = format;
    let data = match &decoded {
        Some(value) if text_output => &value.bytes[..value.text_len],
        Some(value) => &value.bytes,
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
    if cap.is_multiple_of(MIB) {
        CompressionError::OutputLimit { mib: cap / MIB }
    } else {
        CompressionError::OutputByteLimit { bytes: cap }
    }
}

fn lz4_frame(input: &[u8], cap: usize) -> Result<Vec<u8>, CompressionError> {
    // FrameDecoder treats EOF before a block header as ordinary end of input.
    // Require an explicit end mark and one complete standard frame first.
    check_frame_end(input, cap)?;
    let mut decoder = FrameDecoder::new(input);
    let mut output = Vec::new();
    read_bounded(&mut decoder, &mut output, cap)?;
    if !decoder.get_ref().is_empty() {
        return Err(CompressionError::Invalid);
    }
    Ok(output)
}

fn gzip(input: &[u8], cap: usize) -> Result<Vec<u8>, CompressionError> {
    // One MQTT payload may contain multiple gzip members. Read through EOF to
    // validate every member's trailer, even when the output fits exactly.
    let mut output = Vec::new();
    read_bounded(&mut MultiGzDecoder::new(input), &mut output, cap)?;
    Ok(output)
}

fn zstd(mut input: &[u8], cap: usize) -> Result<Vec<u8>, CompressionError> {
    let mut output = Vec::new();
    loop {
        // Accept concatenated standard frames, but never treat arbitrary trailing
        // data or skippable frames as a successful decode.
        if !input.starts_with(ZSTD_MAGIC) {
            return Err(CompressionError::Invalid);
        }
        let descriptor = *input
            .get(ZSTD_MAGIC.len())
            .ok_or(CompressionError::Invalid)?;
        if descriptor & 0x08 != 0 {
            return Err(CompressionError::Invalid); // Reserved bit in the frame header.
        }
        let mut decoder = StreamingDecoder::new_with_max_window_size(input, ZSTD_WINDOW as u64)
            .map_err(|error| match error {
                FrameDecoderError::DictNotProvided { .. } => CompressionError::DictionaryRequired,
                FrameDecoderError::WindowSizeTooBig { .. } => CompressionError::WindowLimit {
                    mib: ZSTD_WINDOW / MIB,
                },
                _ => CompressionError::Invalid,
            })?;
        let before = output.len();
        let declared = decoder.decoder.content_size();
        if declared > (cap - before) as u64 {
            return Err(output_limit(cap));
        }
        read_bounded(&mut decoder, &mut output, cap)?;
        // ruzstd reports these values; the streaming Read API does not compare them.
        // A single-segment flag or a nonzero size flag means the size is present.
        let has_size = descriptor & 0xe0 != 0;
        if (has_size && declared != (output.len() - before) as u64)
            || decoder
                .decoder
                .get_checksum_from_data()
                .is_some_and(|expected| decoder.decoder.get_calculated_checksum() != Some(expected))
        {
            return Err(CompressionError::Invalid);
        }
        input = decoder.into_inner();
        if input.is_empty() {
            return Ok(output);
        }
    }
}

fn read_bounded(
    decoder: &mut impl std::io::Read,
    output: &mut Vec<u8>,
    cap: usize,
) -> Result<(), CompressionError> {
    let mut chunk = [0; 32 * KIB];
    loop {
        // Allow one byte beyond the cap to distinguish exact fit from overflow.
        let size = chunk.len().min((cap - output.len()).saturating_add(1));
        let count = decoder
            .read(&mut chunk[..size])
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
    Ok(())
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

    fn preview_value(
        payload: &[u8],
        format: Format,
        mode: Compression,
        limits: Limits,
    ) -> Result<ValuePreview, DecodeError> {
        super::preview_value(payload, format, mode, limits, usize::MAX)
    }

    const LIMITS: Limits = Limits {
        max_input_bytes: 16 * MIB,
        max_output_bytes: MIB,
    };

    fn encode_frame(data: &[u8]) -> Vec<u8> {
        let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn encode_gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::GzBuilder::new()
            .filename("fixture.json")
            .write(Vec::new(), flate2::Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn encode_zstd(data: &[u8]) -> Vec<u8> {
        use ruzstd::encoding::{CompressionLevel, compress_to_vec};
        compress_to_vec(data, CompressionLevel::Fastest)
    }

    #[test]
    fn file_expansion_reports_json_already_validated_by_the_decoder() {
        let json = br#"{"x":1}"#;
        let terminated_json = [json.as_slice(), b"\0"].concat();
        let invalid_json = b"{bad}\0";
        for (wire, codec, expected, validated_json) in [
            (
                b"\x74{\"x\":\"A\x01\x00\x80\",\"y\":7}".to_vec(),
                Codec::Lz4Block,
                br#"{"x":"AAAAAAAAA","y":7}"#.as_slice(),
                true,
            ),
            (b"\x80{\"x\":1}\0".to_vec(), Codec::Lz4Block, json, true),
            (encode_gzip(&terminated_json), Codec::Gzip, json, true),
            (encode_gzip(json), Codec::Gzip, json, false),
            (encode_gzip(invalid_json), Codec::Gzip, invalid_json, false),
        ] {
            let expanded = expand_for_file(&wire, Compression::Auto).unwrap().unwrap();
            assert_eq!(expanded.codec, codec);
            assert_eq!(expanded.bytes, expected);
            assert_eq!(expanded.validated_json, validated_json);
        }
    }

    #[test]
    fn gzip_and_zstd_detect_mixed_formats_and_keep_original_bytes_on_failure() {
        let text = b"{\"reading\":22}";
        for (wire, codec, second) in [
            (encode_gzip(text), Codec::Gzip, encode_gzip(b"\n")),
            (encode_zstd(text), Codec::Zstd, encode_zstd(b"\n")),
        ] {
            let expected = Some((codec, text.to_vec()));
            assert_eq!(
                expand_for_export(&wire, Compression::Auto).unwrap(),
                expected
            );
            assert_eq!(
                expand_for_export(&wire, Compression::Codec(codec)).unwrap(),
                expected
            );
            assert_eq!(
                expand_for_export(&wire, Compression::Original).unwrap(),
                None
            );
            let value = preview_value(&wire, Format::Json, Compression::Auto, LIMITS).unwrap();
            assert_eq!(
                value.source,
                ValueSource::Decompressed {
                    codec,
                    bytes: text.len()
                }
            );
            assert_eq!(
                value.preview.content,
                Content::Text("{\n  \"reading\": 22\n}".into())
            );
            assert!(value.fallback.is_none());
            assert_eq!(
                expand_for_export(&[wire.as_slice(), &second].concat(), Compression::Auto).unwrap(),
                Some((codec, [text.as_slice(), b"\n"].concat()))
            );
            for invalid in [
                &wire[..wire.len() - 1],
                &[wire.as_slice(), b"garbage"].concat(),
            ] {
                let value =
                    preview_value(invalid, Format::Utf8, Compression::Auto, LIMITS).unwrap();
                assert_eq!(value.source, ValueSource::Original);
                assert_eq!(value.format, Format::Hex);
                assert_eq!(
                    value.fallback,
                    Some(ValueFallback::Compression {
                        codec,
                        error: CompressionError::Invalid
                    })
                );
            }
        }
        let gz = encode_gzip(text);
        assert_eq!(
            expand_for_export(&gz, Compression::Codec(Codec::Zstd)),
            Err(CompressionError::Invalid)
        );
    }

    #[test]
    fn validates_gzip_trailer_and_zstd_checksum_size_and_window() {
        let mut gzip = encode_gzip(b"hello");
        let crc = gzip.len() - 8;
        gzip[crc] ^= 1;
        assert_eq!(
            expand_for_export(&gzip, Compression::Auto),
            Err(CompressionError::Invalid)
        );

        // A standard single-segment raw block for "a", with an XXH64 checksum.
        let mut zstd = b"\x28\xb5\x2f\xfd\x24\x01\x09\x00\x00a\x5b\x6e\x8c\xa9".to_vec();
        assert_eq!(
            expand_for_export(&zstd, Compression::Auto).unwrap(),
            Some((Codec::Zstd, b"a".to_vec()))
        );
        zstd[13] ^= 1;
        assert_eq!(
            expand_for_export(&zstd, Compression::Auto),
            Err(CompressionError::Invalid)
        );
        let wrong_size = b"\x28\xb5\x2f\xfd\x20\x02\x09\x00\x00a";
        assert_eq!(
            expand_for_export(wrong_size, Compression::Auto),
            Err(CompressionError::Invalid)
        );
        let dict = b"\x28\xb5\x2f\xfd\x21\x07\x01\x09\x00\x00a";
        assert_eq!(
            expand_for_export(dict, Compression::Auto),
            Err(CompressionError::DictionaryRequired)
        );
        let large_window = b"\x28\xb5\x2f\xfd\x00\x78\x09\x00\x00a";
        assert_eq!(
            expand_for_export(large_window, Compression::Auto),
            Err(CompressionError::WindowLimit { mib: 16 })
        );
    }

    #[test]
    fn gzip_and_zstd_expansion_limits_apply_to_all_members_and_frames() {
        const CAP: usize = 4096;
        let text = vec![b'x'; CAP];
        let codecs = [
            (Codec::Gzip, encode_gzip as fn(&[u8]) -> Vec<u8>),
            (Codec::Zstd, encode_zstd),
        ];
        for (codec, encode) in codecs {
            let mode = Compression::Codec(codec);
            let exact = encode(&text);
            let preview =
                |wire: &[u8]| super::preview_value(wire, Format::Utf8, mode, LIMITS, CAP).unwrap();
            assert_eq!(
                preview(&exact).source,
                ValueSource::Decompressed { codec, bytes: CAP }
            );
            let two = [exact, encode(b"x")].concat();
            assert_eq!(
                preview(&two).fallback,
                Some(ValueFallback::Compression {
                    codec,
                    error: output_limit(CAP)
                })
            );

            let large = vec![b'x'; AUTO_FRAME_OUTPUT + 1];
            let wire = encode(&large);
            assert_eq!(
                expand_for_export(&wire, Compression::Auto),
                Err(output_limit(AUTO_FRAME_OUTPUT))
            );
            assert_eq!(
                expand_for_export(&wire, mode).unwrap(),
                Some((codec, large))
            );
        }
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
    async fn chart_sized_expansion_rejects_oversized_blocks_and_frames() {
        let cap = 4 * KIB;
        let pool = DecoderPool::new(1, 16 * MIB as u32).unwrap();
        let limits = Limits {
            max_input_bytes: cap,
            max_output_bytes: cap,
        };
        for size in [cap, cap + 1] {
            let text = vec![b'x'; size];
            for (wire, codec) in [
                (block::compress(&text), Codec::Lz4Block),
                (encode_frame(&text), Codec::Lz4Frame),
            ] {
                assert!(wire.len() < cap);
                let preview = pool
                    .preview_bounded_value(
                        wire.into(),
                        Format::Utf8,
                        Compression::Codec(codec),
                        limits,
                        cap,
                    )
                    .await
                    .unwrap();
                if size == cap {
                    assert!(!preview.preview.truncated);
                    assert_eq!(preview.preview.total_input_bytes, cap);
                    assert_eq!(
                        preview.source,
                        ValueSource::Decompressed { codec, bytes: cap }
                    );
                } else {
                    assert_eq!(
                        preview.fallback,
                        Some(ValueFallback::Compression {
                            codec,
                            error: output_limit(cap)
                        })
                    );
                    assert_eq!(preview.source, ValueSource::Original);
                }
            }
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
        let frame = encode_frame(&bytes);
        assert_eq!(
            expand_for_export(&frame, Compression::Auto),
            Err(output_limit(AUTO_FRAME_OUTPUT))
        );
        assert_eq!(
            expand_for_export(&frame, Compression::Codec(Codec::Lz4Frame)).unwrap(),
            Some((Codec::Lz4Frame, bytes))
        );
        let oversized = block::compress(&vec![b'x'; MANUAL_OUTPUT + 1]);
        assert_eq!(
            expand_for_export(&oversized, Compression::Codec(Codec::Lz4Block)),
            Err(output_limit(MANUAL_OUTPUT))
        );
    }
}

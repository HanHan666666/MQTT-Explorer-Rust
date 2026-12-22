use crate::Codec;
use std::io::{self, Write};

pub fn compress_publish(codec: Codec, data: &[u8]) -> io::Result<Vec<u8>> {
    match codec {
        Codec::Lz4Block => Ok(lz4_flex::block::compress(data)),
        Codec::Lz4Frame => {
            let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
            encoder.write_all(data)?;
            encoder.finish().map_err(io::Error::other)
        }
        Codec::Gzip => {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            encoder.write_all(data)?;
            encoder.finish()
        }
        Codec::Zstd => Ok(ruzstd::encoding::compress_to_vec(
            data,
            ruzstd::encoding::CompressionLevel::Fastest,
        )),
    }
}

pub fn pretty_json(value: &[u8]) -> Option<Vec<u8>> {
    const MAX_PRETTY_BYTES: usize = 32 * 1024 * 1024;
    let value = value.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(value);
    let mut output = Vec::with_capacity(value.len().min(MAX_PRETTY_BYTES));
    let mut depth = 0usize;
    let mut quoted = false;
    let mut escape = false;
    let mut previous = None;
    let newline = |output: &mut Vec<u8>, depth| {
        output.push(b'\n');
        output.extend(std::iter::repeat_n(b' ', depth * 2));
    };
    for &byte in value {
        if !quoted && matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if quoted {
            if escape {
                escape = false;
            } else if byte == b'\\' {
                escape = true;
            } else if byte == b'"' {
                quoted = false;
            }
            output.push(byte);
        } else {
            let after_open = matches!(previous, Some(b'{' | b'['));
            if matches!(byte, b'}' | b']') {
                depth = depth.checked_sub(1)?;
                if !after_open {
                    newline(&mut output, depth);
                }
            } else if after_open || previous == Some(b',') {
                newline(&mut output, depth);
            }
            output.push(byte);
            match byte {
                b'{' | b'[' => depth += 1,
                b':' => output.push(b' '),
                b'"' => quoted = true,
                _ => {}
            }
        }
        previous = Some(byte);
        if output.len() >= MAX_PRETTY_BYTES {
            return None;
        }
    }
    output.push(b'\n');
    Some(output)
}

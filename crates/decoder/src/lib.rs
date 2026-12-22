//! Bounded, on-demand payload previews. Run decoding away from a UI thread.
//!
//! The pool keeps admission permits until a blocking job actually finishes,
//! even if its caller is cancelled. Returned previews belong to the caller,
//! which must separately bound retained results.

mod compression;
mod draft;
pub use compression::{
    Codec, Compression, CompressionError, ExpandedFilePayload, PayloadPreview, ValueFallback,
    ValuePreview, ValueSource, codecs, expand_for_export, expand_for_file, payload_preview,
    payload_text, preview_value as preview_bounded_value,
};
pub use draft::{compress_publish, pretty_json};

use std::{
    io::{self, Write},
    sync::Arc,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use thiserror::Error;
use tokio::sync::Semaphore;

/// Representation to produce on demand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    Raw,
    Utf8,
    Json,
    Hex,
    Base64,
}

/// Explicit limits for input work and returned output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
}

/// Raw bytes stay bytes; text formats contain valid UTF-8.
#[derive(Debug, Eq, PartialEq)]
pub enum Content {
    Bytes(Vec<u8>),
    Text(String),
}

/// Truncation describes the preview, not data loss in storage.
#[derive(Debug, Eq, PartialEq)]
pub struct Preview {
    pub content: Content,
    pub total_input_bytes: usize,
    pub truncated: bool,
}

#[derive(Debug, Error)]
pub enum DecodeError {
    #[error("payload has {actual} bytes, exceeding input limit {limit}")]
    InputTooLarge { actual: usize, limit: usize },
    #[error("payload is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] std::str::Utf8Error),
    #[error("invalid JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),
    #[error(transparent)]
    Compression(#[from] CompressionError),
    #[error("decoder capacity is exhausted")]
    Busy,
    #[error("invalid decoder pool configuration or request budget")]
    InvalidBudget,
    #[error("decoder worker failed: {0}")]
    Worker(#[from] tokio::task::JoinError),
}

/// Decode synchronously on a worker, never the UI thread.
///
/// UTF-8 and JSON validate the entire accepted input even when the output is
/// short. JSON transcoding streams into a bounded writer instead of building
/// a JSON value or allocating the entire formatted output first.
pub fn decode(payload: &[u8], format: Format, limits: Limits) -> Result<Preview, DecodeError> {
    if payload.len() > limits.max_input_bytes {
        return Err(DecodeError::InputTooLarge {
            actual: payload.len(),
            limit: limits.max_input_bytes,
        });
    }
    let cap = limits.max_output_bytes;
    let (content, truncated) = match format {
        Format::Raw => {
            let n = payload.len().min(cap);
            (Content::Bytes(payload[..n].to_vec()), n < payload.len())
        }
        Format::Utf8 => {
            let text = std::str::from_utf8(payload)?;
            let mut end = text.len().min(cap);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            (Content::Text(text[..end].to_owned()), end < text.len())
        }
        Format::Hex => {
            let count = payload.len().min(cap / 2);
            let mut out = String::with_capacity(count * 2);
            const DIGITS: &[u8; 16] = b"0123456789abcdef";
            for &b in &payload[..count] {
                out.push(DIGITS[(b >> 4) as usize] as char);
                out.push(DIGITS[(b & 15) as usize] as char);
            }
            (Content::Text(out), count < payload.len())
        }
        Format::Base64 => {
            // A truncated preview contains complete decodable quanta.
            let full_len = payload
                .len()
                .checked_add(2)
                .and_then(|n| n.checked_div(3))
                .and_then(|n| n.checked_mul(4));
            let count = if full_len.is_some_and(|n| n <= cap) {
                payload.len()
            } else {
                payload.len().min((cap / 4).saturating_mul(3))
            };
            (
                Content::Text(STANDARD.encode(&payload[..count])),
                count < payload.len(),
            )
        }
        Format::Json => {
            let mut writer = CappedWriter::new(cap);
            let mut deserializer = serde_json::Deserializer::from_slice(payload);
            {
                let mut serializer = serde_json::Serializer::pretty(&mut writer);
                serde_transcode::transcode(&mut deserializer, &mut serializer)?;
            }
            deserializer.end()?;
            // A cap can split a multibyte character; discard its partial bytes.
            let mut end = writer.bytes.len();
            while std::str::from_utf8(&writer.bytes[..end]).is_err() {
                end -= 1;
            }
            let truncated = writer.truncated || end < writer.bytes.len();
            writer.bytes.truncate(end);
            (
                Content::Text(String::from_utf8(writer.bytes).expect("valid UTF-8 JSON output")),
                truncated,
            )
        }
    };
    Ok(Preview {
        content,
        total_input_bytes: payload.len(),
        truncated,
    })
}

struct CappedWriter {
    bytes: Vec<u8>,
    cap: usize,
    truncated: bool,
}
impl CappedWriter {
    fn new(cap: usize) -> Self {
        Self {
            bytes: Vec::new(),
            cap,
            truncated: false,
        }
    }
}
impl Write for CappedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let keep = bytes.len().min(self.cap.saturating_sub(self.bytes.len()));
        self.bytes.extend_from_slice(&bytes[..keep]);
        self.truncated |= keep < bytes.len();
        // Consume discarded bytes so the parser still validates the input.
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Concurrent worker admission and bytes reserved for in-flight jobs.
///
/// Admission is non-blocking: overload returns `Busy`. Reservations cover
/// the input allocation, an input-sized JSON scratch allowance, and twice the
/// output limit for allocation growth. This is an admission estimate, not an
/// exact process-memory bound; callers also own payloads awaiting submission.
#[derive(Clone)]
pub struct DecoderPool {
    slots: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
    byte_limit: u32,
}
impl DecoderPool {
    pub fn new(max_concurrent: usize, byte_limit: u32) -> Result<Self, DecodeError> {
        if max_concurrent == 0
            || max_concurrent > Semaphore::MAX_PERMITS
            || byte_limit == 0
            || byte_limit as usize > Semaphore::MAX_PERMITS
        {
            return Err(DecodeError::InvalidBudget);
        }
        Ok(Self {
            slots: Arc::new(Semaphore::new(max_concurrent)),
            bytes: Arc::new(Semaphore::new(byte_limit as usize)),
            byte_limit,
        })
    }

    /// Start a blocking job. Dropping the future cannot release permits early.
    pub async fn decode(
        &self,
        payload: Vec<u8>,
        format: Format,
        limits: Limits,
    ) -> Result<Preview, DecodeError> {
        if payload.len() > limits.max_input_bytes {
            return Err(DecodeError::InputTooLarge {
                actual: payload.len(),
                limit: limits.max_input_bytes,
            });
        }
        let reserve = payload
            .capacity()
            .checked_add(payload.len())
            .and_then(|n| {
                limits
                    .max_output_bytes
                    .checked_mul(2)
                    .and_then(|output| n.checked_add(output))
            })
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(DecodeError::InvalidBudget)?;
        self.run(reserve, move || decode(&payload, format, limits))
            .await?
    }

    /// Decode a selected message under the same admission budget as ordinary previews.
    /// Keeping the shared bytes also keeps the archive read permit until the job exits.
    pub async fn preview_value(
        &self,
        payload: bytes::Bytes,
        format: Format,
        compression: Compression,
        limits: Limits,
    ) -> Result<ValuePreview, DecodeError> {
        self.preview_bounded_value(payload, format, compression, limits, usize::MAX)
            .await
    }

    /// Apply a caller's tighter expansion ceiling before allocating or decoding.
    pub async fn preview_bounded_value(
        &self,
        payload: bytes::Bytes,
        format: Format,
        compression: Compression,
        limits: Limits,
        max_expanded: usize,
    ) -> Result<ValuePreview, DecodeError> {
        let reserve = compression::reserve(&payload, format, compression, limits, max_expanded)?;
        self.run(reserve, move || {
            compression::preview_value(&payload, format, compression, limits, max_expanded)
        })
        .await?
    }

    pub async fn payload_preview(
        &self,
        payload: bytes::Bytes,
        mode: Compression,
        limits: Limits,
    ) -> Result<PayloadPreview, DecodeError> {
        let reserve = compression::reserve(&payload, Format::Utf8, mode, limits, usize::MAX)?;
        self.run(reserve, move || payload_preview(&payload, mode, limits))
            .await?
    }

    pub async fn expand_file_payload(
        &self,
        payload: bytes::Bytes,
        mode: Compression,
        max_input_bytes: usize,
    ) -> Result<Option<ExpandedFilePayload>, DecodeError> {
        let limits = Limits {
            max_input_bytes,
            max_output_bytes: 0,
        };
        let reserve = compression::reserve(&payload, Format::Utf8, mode, limits, usize::MAX)?;
        Ok(self
            .run(reserve, move || expand_for_file(&payload, mode))
            .await??)
    }

    async fn run<T: Send + 'static>(
        &self,
        reserve: u32,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, DecodeError> {
        if reserve > self.byte_limit {
            return Err(DecodeError::InvalidBudget);
        }
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| DecodeError::Busy)?;
        let bytes = self
            .bytes
            .clone()
            .try_acquire_many_owned(reserve)
            .map_err(|_| DecodeError::Busy)?;
        Ok(tokio::task::spawn_blocking(move || {
            let _permits = (slot, bytes);
            job()
        })
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits(output: usize) -> Limits {
        Limits {
            max_input_bytes: 1024,
            max_output_bytes: output,
        }
    }

    #[test]
    fn raw_and_utf8_report_truncation_without_breaking_characters() {
        let bytes = "a猫z".as_bytes();
        assert_eq!(
            decode(bytes, Format::Raw, limits(3)).unwrap(),
            Preview {
                content: Content::Bytes(bytes[..3].to_vec()),
                total_input_bytes: 5,
                truncated: true
            }
        );
        assert_eq!(
            decode(bytes, Format::Utf8, limits(3)).unwrap().content,
            Content::Text("a".into())
        );
        assert_eq!(
            decode(bytes, Format::Utf8, limits(4)).unwrap().content,
            Content::Text("a猫".into())
        );
        assert!(!decode(bytes, Format::Raw, limits(5)).unwrap().truncated);
        assert!(matches!(
            decode(&[0xff], Format::Utf8, limits(0)),
            Err(DecodeError::InvalidUtf8(_))
        ));
        assert!(matches!(
            decode(b"a\xff", Format::Utf8, limits(1)),
            Err(DecodeError::InvalidUtf8(_))
        ));
    }

    #[test]
    fn hex_and_base64_roundtrip_binary_and_report_limits() {
        let data = [0, 255, 1, 2, 3];
        assert_eq!(
            decode(&data, Format::Hex, limits(10)).unwrap().content,
            Content::Text("00ff010203".into())
        );
        let Content::Text(encoded) = decode(&data, Format::Base64, limits(8)).unwrap().content
        else {
            panic!()
        };
        assert_eq!(STANDARD.decode(encoded).unwrap(), data);
        let partial = decode(&data, Format::Base64, limits(4)).unwrap();
        assert!(partial.truncated);
        let Content::Text(encoded) = partial.content else {
            panic!()
        };
        assert_eq!(STANDARD.decode(encoded).unwrap(), data[..3]);
        assert!(decode(&data, Format::Hex, limits(1)).unwrap().truncated);
    }

    #[test]
    fn json_checks_full_input_and_limits_output() {
        let payload = "{\"name\":\"猫\",\"v\":[1,2]}".as_bytes();
        let full = decode(payload, Format::Json, limits(100)).unwrap();
        assert!(!full.truncated);
        let Content::Text(json) = full.content else {
            panic!()
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap(),
            serde_json::from_slice::<serde_json::Value>(payload).unwrap()
        );
        for cap in 0..json.len() {
            let preview = decode(payload, Format::Json, limits(cap)).unwrap();
            assert!(preview.truncated);
            let Content::Text(text) = preview.content else {
                panic!()
            };
            assert!(text.len() <= cap && json.starts_with(&text));
        }
        assert!(matches!(
            decode(b"[1,2] trailing", Format::Json, limits(1)),
            Err(DecodeError::InvalidJson(_))
        ));
        assert!(matches!(
            decode(&[0xff], Format::Json, limits(10)),
            Err(DecodeError::InvalidJson(_))
        ));
    }

    #[tokio::test]
    async fn pool_enforces_budget_and_releases_permits() {
        let pool = DecoderPool::new(1, 32).unwrap();
        let slot = pool.slots.clone().acquire_owned().await.unwrap();
        assert!(matches!(
            pool.decode(vec![1], Format::Raw, limits(1)).await,
            Err(DecodeError::Busy)
        ));
        drop(slot);
        assert!(pool.decode(vec![1], Format::Raw, limits(1)).await.is_ok());
        assert!(matches!(
            pool.decode(vec![1], Format::Raw, limits(100)).await,
            Err(DecodeError::InvalidBudget)
        ));
        assert!(matches!(
            decode(
                &[0; 3],
                Format::Raw,
                Limits {
                    max_input_bytes: 2,
                    max_output_bytes: 1
                }
            ),
            Err(DecodeError::InputTooLarge { .. })
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancellation_keeps_worker_permits_until_job_finishes() {
        let pool = DecoderPool::new(1, 16).unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker_pool = pool.clone();
        let caller = tokio::spawn(async move {
            worker_pool
                .run(16, move || {
                    let _ = started_tx.send(());
                    release_rx.recv().unwrap();
                })
                .await
        });
        started_rx.await.unwrap();
        caller.abort();
        let _ = caller.await;
        assert!(matches!(pool.run(1, || ()).await, Err(DecodeError::Busy)));
        release_tx.send(()).unwrap();
        // A bounded timeout prevents a failing test from hanging indefinitely.
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if pool.slots.available_permits() == 1 && pool.bytes.available_permits() == 16 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}

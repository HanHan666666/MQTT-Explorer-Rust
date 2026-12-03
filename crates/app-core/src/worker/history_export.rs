use super::{CoreError, ExportFormat, ExportStats, HistoryExportStats};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use decoder::Compression;
use domain::{MessageMeta, PublishProperties, QoS};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    time::SystemTime,
};

pub(crate) struct ExportWriter {
    file: BufWriter<File>,
    format: ExportFormat,
    compression: Compression,
    stats: HistoryExportStats,
}

impl ExportWriter {
    pub(crate) fn open(
        path: &Path,
        format: ExportFormat,
        compression: Compression,
    ) -> Result<Self, CoreError> {
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| CoreError::Export)?;
        let mut writer = Self {
            file: BufWriter::new(file),
            format,
            compression,
            stats: HistoryExportStats {
                export: ExportStats {
                    messages: 0,
                    bytes: 0,
                },
                decode_fallbacks: 0,
            },
        };
        if matches!(format, ExportFormat::Csv) {
            let header = "id,topic,received_at_ns,qos,retain,dup,payload_len,payload_base64";
            let suffix = if compression == Compression::Original {
                ""
            } else {
                ",decoded_from"
            };
            writer.write_line(&format!("{header}{suffix}"))?;
        }
        Ok(writer)
    }

    pub(crate) fn append(
        &mut self,
        topic: &str,
        meta: &MessageMeta,
        payload: &[u8],
    ) -> Result<(), CoreError> {
        let expanded = match decoder::expand_for_file(payload, self.compression) {
            Ok(expanded) => expanded,
            Err(_) => {
                self.stats.decode_fallbacks += 1;
                None
            }
        };
        let (decoded_from, decoded_len, output) =
            expanded.as_ref().map_or((None, None, payload), |value| {
                (
                    Some(value.codec.label()),
                    Some(value.decoded_len),
                    value.bytes.as_slice(),
                )
            });
        let timestamp = i64::try_from(
            meta.received_at
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(|_| CoreError::Export)?
                .as_nanos(),
        )
        .map_err(|_| CoreError::Export)?;
        let qos = match meta.qos {
            QoS::AtMostOnce => 0,
            QoS::AtLeastOnce => 1,
            QoS::ExactlyOnce => 2,
        };
        let line = match self.format {
            ExportFormat::Jsonl => serde_json::to_string(&JsonlRecord {
                id: meta.id.0,
                message_id: meta.id.0,
                connection_id: meta.connection_id,
                topic,
                received_at_ns: timestamp.to_string(),
                received_at_ns_exact: timestamp.to_string(),
                received_at: crate::agent::rfc3339(timestamp),
                qos,
                retain: meta.retain,
                dup: meta.duplicate,
                payload_len: meta.payload_len,
                payload: JsonlPayload::from_bytes(output),
                decoded_from,
                decoded_len,
                content_len: output.len(),
                returned_len: output.len(),
                truncated: false,
                properties: &meta.properties,
            })
            .map_err(|_| CoreError::Export)?,
            ExportFormat::Csv => {
                let mut line = format!(
                    "{},{},{},{},{},{},{},{}",
                    csv_field(&meta.id.0.to_string()),
                    csv_field(topic),
                    timestamp,
                    qos,
                    meta.retain,
                    meta.duplicate,
                    meta.payload_len,
                    csv_field(&STANDARD.encode(output))
                );
                if self.compression != Compression::Original {
                    line.push(',');
                    line.push_str(&csv_field(decoded_from.unwrap_or_default()));
                }
                line
            }
        };
        self.write_line(&line)?;
        self.stats.export.messages = self
            .stats
            .export
            .messages
            .checked_add(1)
            .ok_or(CoreError::Export)?;
        Ok(())
    }

    fn write_line(&mut self, line: &str) -> Result<(), CoreError> {
        writeln!(self.file, "{line}").map_err(|_| CoreError::Export)?;
        self.stats.export.bytes = self
            .stats
            .export
            .bytes
            .checked_add(line.len() as u64 + 1)
            .ok_or(CoreError::Export)?;
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<HistoryExportStats, CoreError> {
        self.file.flush().map_err(|_| CoreError::Export)?;
        Ok(self.stats)
    }
}

fn csv_field(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

#[derive(serde::Serialize)]
struct JsonlRecord<'a> {
    id: uuid::Uuid,
    message_id: uuid::Uuid,
    connection_id: domain::ConnectionId,
    topic: &'a str,
    received_at_ns: String,
    received_at_ns_exact: String,
    received_at: String,
    qos: u8,
    retain: bool,
    dup: bool,
    payload_len: u64,
    #[serde(flatten)]
    payload: JsonlPayload<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decoded_from: Option<&'static str>,
    decoded_len: Option<usize>,
    content_len: usize,
    returned_len: usize,
    truncated: bool,
    properties: &'a Option<PublishProperties>,
}

#[derive(serde::Serialize)]
#[serde(tag = "payload_encoding", rename_all = "lowercase")]
enum JsonlPayload<'a> {
    Utf8 { payload: &'a str },
    Base64 { payload_base64: String },
}

impl<'a> JsonlPayload<'a> {
    fn from_bytes(bytes: &'a [u8]) -> Self {
        match decoder::payload_text(bytes) {
            Some(payload) => Self::Utf8 { payload },
            None => Self::Base64 {
                payload_base64: STANDARD.encode(bytes),
            },
        }
    }
}

use super::*;

pub fn read_publish_payload(path: &Path) -> Result<Vec<u8>, Error> {
    crate::publish_file::read_bounded(path, agent_api::MAX_WRITE_BYTES).map_err(|cause| {
        let code = match cause.kind() {
            std::io::ErrorKind::InvalidInput => Code::InvalidArguments,
            _ => Code::Io,
        };
        Error::new(code, format!("Cannot read --payload-file: {cause}."))
    })
}

fn new_file(path: &str) -> Result<std::fs::File, Error> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| error(CoreError::Export))
}

pub(super) async fn save_payload(
    source: &Source<'_>,
    path: String,
    bytes: Bytes,
) -> Result<(), Error> {
    if matches!(source, Source::Offline(_)) {
        return write_payload(&path, &bytes);
    }
    tokio::task::spawn_blocking(move || write_payload(&path, &bytes))
        .await
        .map_err(|_| error(CoreError::Export))?
}

fn write_payload(path: &str, bytes: &[u8]) -> Result<(), Error> {
    new_file(path)?
        .write_all(bytes)
        .map_err(|_| error(CoreError::Export))
}

pub(super) async fn export(
    source: &Source<'_>,
    connection: ConnectionId,
    topic: TopicName,
    format: Format,
    out: &str,
    decode: Decode,
) -> Result<Value, Error> {
    let format = match format {
        Format::Csv => crate::ExportFormat::Csv,
        Format::Jsonl => crate::ExportFormat::Jsonl,
    };
    let compression = compression(decode);
    let stats = match source {
        Source::Online(core) => {
            let topic_id = core.topic_id(connection, topic).await?;
            core.export_history(connection, topic_id, out.into(), format, compression)
                .await?
        }
        Source::Offline(offline) => {
            let offline = locked(offline);
            let archive = offline.archive.as_ref().ok_or(CoreError::NotFound)?;
            if archive
                .topic_count(connection, &topic)
                .map_err(|_| CoreError::Storage)?
                == 0
            {
                return Err(error(CoreError::NotFound));
            }
            let mut writer = crate::worker::history_export::ExportWriter::open(
                Path::new(out),
                format,
                compression,
            )?;
            let mut cursor = None;
            loop {
                let page = archive
                    .query_page(connection, &topic, TopicId(0), cursor.as_ref(), 100)
                    .map_err(|_| CoreError::Storage)?;
                for row in page.messages {
                    let PayloadLookup::Present(bytes) = archive
                        .payload(row.meta.id)
                        .map_err(|_| CoreError::Storage)?
                    else {
                        return Err(error(CoreError::Export));
                    };
                    writer.append(row.topic.as_str(), &row.meta, &bytes)?;
                }
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            writer.finish()?
        }
    };
    Ok(
        json!({"messages": stats.export.messages, "bytes": stats.export.bytes, "decode_fallbacks": stats.decode_fallbacks}),
    )
}

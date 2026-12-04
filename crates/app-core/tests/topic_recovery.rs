use app_core::CoreHandle;
use app_core::config::TopicOrder;
use archive_sqlite::repository::{ArchiveRecord, Repository};
use bytes::Bytes;
use domain::{
    ConnectionId, ConnectionProfile, MessageId, MessageMeta, PayloadState, ProtocolVersion, QoS,
    TopicId, TopicName, Transport,
};
use std::{path::PathBuf, time::SystemTime};

fn profile() -> ConnectionProfile {
    ConnectionProfile {
        id: ConnectionId::new(),
        name: "test".into(),
        protocol: ProtocolVersion::V311,
        client_id: "test".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port: 1883,
        },
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 30,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}

fn temp_path() -> PathBuf {
    std::env::temp_dir().join(format!("mqtt-core-recovery-{}", uuid::Uuid::new_v4()))
}

#[tokio::test]
async fn agent_search_and_payloads_share_nul_terminated_lz4_decoding() {
    use agent_api::{Decode, Request};
    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = ConnectionId::new();
    let text = serde_json::json!({"info":{"softVersion":"2.0","model":"Demo-RK3568"},"padding":"x".repeat(5000)}).to_string();
    let text = text.as_bytes();
    let extra_literals = text.len() + 1 - 15;
    let mut wire = vec![0xf0];
    wire.extend(std::iter::repeat_n(255, extra_literals / 255));
    wire.push((extra_literals % 255) as u8);
    wire.extend(text);
    wire.push(0);
    let topic = TopicName::new("gateway/a/login").unwrap();
    let id = MessageId::new();
    let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_nanos(1_796_202_593_658_614_700);
    let rows = [
        (topic.clone(), id, Bytes::from(wire.clone())),
        (
            TopicName::new("gateway/b/login").unwrap(),
            MessageId::new(),
            Bytes::from_static(b"ordinary"),
        ),
    ];
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&rows.map(|(topic, id, payload)| ArchiveRecord {
            topic,
            meta: MessageMeta {
                id,
                connection_id: connection,
                topic_id: TopicId(1),
                received_at: at,
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: payload.len() as u64,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
            payload,
        }))
        .unwrap();
    let core = CoreHandle::open(path.clone()).unwrap();
    for query in ["softVersion", "demo-rk3568"] {
        let result = app_core::agent::online_read(
            &core,
            Request::Search {
                connection,
                query: query.into(),
                limit: 50,
                after: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(result["topics"].as_array().unwrap().len(), 1);
        assert_eq!(result["topics"][0]["topic"], topic.as_str());
    }
    let message = app_core::agent::online_read(
        &core,
        Request::Message {
            message_id: id,
            decode: Decode::Auto,
            save_to: None,
            save_decoded_to: None,
        },
    )
    .await
    .unwrap();
    let inline_len = agent_api::MAX_INLINE_BYTES;
    assert_eq!(
        message["payload"],
        std::str::from_utf8(&text[..inline_len]).unwrap()
    );
    assert_eq!(message["decoded_len"], text.len() + 1);
    assert_eq!(message["payload_len"], wire.len());
    assert_eq!(message["returned_len"], inline_len);
    assert_eq!(message["truncated"], true);
    assert_eq!(message["received_at_ns_exact"], "1796202593658614700");
    let latest = |after| Request::Latest {
        connection,
        filter: domain::TopicFilter::new("gateway/+/login").unwrap(),
        limit: 1,
        max_bytes: 20,
        after,
        decode: Decode::Auto,
    };
    let first = app_core::agent::online_read(&core, latest(None))
        .await
        .unwrap();
    assert_eq!(first["messages"][0]["truncated"], true);
    assert_eq!(first["messages"][0]["returned_len"], 20);
    assert_eq!(first["messages"][0]["decoded_len"], text.len() + 1);
    let second = app_core::agent::online_read(
        &core,
        latest(Some(first["next_after"].as_str().unwrap().into())),
    )
    .await
    .unwrap();
    assert_eq!(second["messages"][0]["topic"], "gateway/b/login");
    assert!(second["next_after"].is_null());
    let save = path.join("original.bin");
    app_core::agent::online_read(
        &core,
        Request::Message {
            message_id: id,
            decode: Decode::Auto,
            save_to: Some(save.to_str().unwrap().into()),
            save_decoded_to: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(save).unwrap(), wire);
    let decoded_path = path.join("decoded.json");
    let save_decoded = |decode, output: &std::path::Path| Request::Message {
        message_id: id,
        decode,
        save_to: None,
        save_decoded_to: Some(output.to_str().unwrap().into()),
    };
    let saved = app_core::agent::online_read(&core, save_decoded(Decode::Auto, &decoded_path))
        .await
        .unwrap();
    assert_eq!(saved["saved_original"], false);
    assert_eq!(saved["bytes_written"], text.len());
    assert_eq!(saved["decoded_from"], "LZ4 Block");
    assert_eq!(std::fs::read(&decoded_path).unwrap(), text);
    assert_eq!(
        app_core::agent::online_read(&core, save_decoded(Decode::Lz4Block, &decoded_path))
            .await
            .unwrap_err()
            .code,
        agent_api::Code::Io
    );
    assert_eq!(std::fs::read(&decoded_path).unwrap(), text);
    let wrong_codec = path.join("wrong-codec.json");
    assert_eq!(
        app_core::agent::online_read(&core, save_decoded(Decode::Gzip, &wrong_codec))
            .await
            .unwrap_err()
            .code,
        agent_api::Code::Decode
    );
    assert!(!wrong_codec.exists());
    let export_path = path.join("decoded.jsonl");
    app_core::agent::online_read(
        &core,
        Request::Export {
            connection,
            topic,
            format: agent_api::Format::Jsonl,
            out: export_path.to_str().unwrap().into(),
            decode: Decode::Auto,
        },
    )
    .await
    .unwrap();
    let exported: serde_json::Value =
        serde_json::from_slice(&std::fs::read(export_path).unwrap()).unwrap();
    assert_eq!(exported["payload"], std::str::from_utf8(text).unwrap());
    assert_eq!(exported["returned_len"], text.len());
    assert_eq!(exported["truncated"], false);
    for key in [
        "message_id",
        "received_at_ns_exact",
        "received_at",
        "payload_encoding",
        "payload_len",
        "decoded_len",
        "content_len",
    ] {
        assert_eq!(exported[key], message[key], "{key}");
    }
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn agent_topics_reserve_room_for_large_escaped_branch_and_cursor() {
    use agent_api::{FRAME_LIMIT, Mode, Request, Response};
    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = ConnectionId::new();
    let at = SystemTime::now();
    let names = ['a', 'b', 'c'].map(|suffix| format!("{}{suffix}", "\"".repeat(60_000)));
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&names.each_ref().map(|name| ArchiveRecord {
            topic: TopicName::new(name.clone()).unwrap(),
            meta: MessageMeta {
                id: MessageId::new(),
                connection_id: connection,
                topic_id: TopicId(1),
                received_at: at,
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: 1,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
            payload: Bytes::from_static(b"x"),
        }))
        .unwrap();
    let core = CoreHandle::open(path.clone()).unwrap();
    let mut after = None;
    let mut read = Vec::new();
    for _ in 0..names.len() {
        let page = app_core::agent::online_read(
            &core,
            Request::Topics {
                connection,
                prefix: None,
                limit: 100,
                after,
                depth: Some(1),
            },
        )
        .await
        .unwrap();
        let wire = serde_json::to_vec(&Response::new(Mode::Online, Ok(page.clone()))).unwrap();
        assert!(wire.len() <= FRAME_LIMIT);
        for topic in page["topics"].as_array().unwrap() {
            read.push(topic["topic"].as_str().unwrap().to_owned());
        }
        after = page["next_after"].as_str().map(str::to_owned);
        if after.is_none() {
            break;
        }
    }
    assert!(after.is_none());
    assert_eq!(read, names);
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn export_refusal_explains_retry_and_never_overwrites_existing_file() {
    use app_core::{CoreError, ExportFormat};

    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let core = CoreHandle::open(path.clone()).unwrap();
    let connection = ConnectionId::new();
    let existing = path.join("existing.jsonl");
    std::fs::write(&existing, b"keep existing bytes").unwrap();
    for destination in [
        existing.clone(),
        path.join("missing-directory").join("out.jsonl"),
    ] {
        let error = core
            .export_messages(connection, None, destination, ExportFormat::Jsonl)
            .await
            .err()
            .unwrap();
        assert!(matches!(error, CoreError::Export));
        assert!(error.to_string().contains("new file in a writable folder"));
    }
    assert_eq!(std::fs::read(existing).unwrap(), b"keep existing bytes");
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn topic_head_returns_the_latest_pair_with_a_stable_history_cursor() {
    use std::time::Duration;

    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = profile();
    let topic = TopicName::new("selection/sensor").unwrap();
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let records: Vec<_> = (0..5)
        .map(|i| ArchiveRecord {
            topic: if i == 4 {
                TopicName::new("selection/other").unwrap()
            } else {
                topic.clone()
            },
            payload: Bytes::from_static(b"value"),
            meta: MessageMeta {
                id: MessageId::new(),
                connection_id: connection.id,
                topic_id: TopicId(0),
                received_at: base + Duration::from_secs(i),
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: 5,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
        })
        .collect();
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&records)
        .unwrap();
    let core = CoreHandle::open(path.clone()).unwrap();
    let browsing = core
        .workspace_snapshot_at(Some(connection.id), None, String::new(), 0)
        .await
        .unwrap();
    assert!(!browsing.topics.is_empty());
    assert!(browsing.messages.is_empty() && browsing.message_topics.is_empty());
    let broker_history = core
        .snapshot(Some(connection.id), None, String::new())
        .await
        .unwrap();
    assert_eq!(broker_history.messages.len(), records.len());
    let id = core.topic_id(connection.id, topic).await.unwrap();
    let selected = core
        .workspace_snapshot_at(Some(connection.id), Some(id), String::new(), 0)
        .await
        .unwrap();
    assert_eq!(selected.messages.len(), 4);
    let head = core.topic_head(connection.id, id, 0).await.unwrap();
    let tail = core
        .history(connection.id, id, Some(head.next.unwrap()), 2)
        .await
        .unwrap();
    assert_eq!(
        head.messages
            .iter()
            .chain(&tail.messages)
            .map(|m| m.id)
            .collect::<Vec<_>>(),
        records[..4]
            .iter()
            .rev()
            .map(|r| r.meta.id)
            .collect::<Vec<_>>()
    );
    assert!(tail.next.is_none());
    let branch = core
        .topic_node(connection.id, "selection".into())
        .await
        .unwrap();
    let empty = core.topic_head(connection.id, branch, 0).await.unwrap();
    assert!(empty.messages.is_empty() && empty.next.is_none());
    assert!(matches!(
        core.topic_head(connection.id, id, 1).await,
        Err(app_core::CoreError::NotFound)
    ));
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn jsonl_export_preserves_readable_text_and_binary_in_the_same_file() {
    use app_core::ExportFormat;
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::time::Duration;

    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = profile();
    let topic = TopicName::new("export/readings").unwrap();
    let fixtures: &[(&[u8], &str)] = &[
        ("  café 温度\t21 °C\r\nsecond \"line\"\n".as_bytes(), "utf8"),
        (
            b" {\n  \"temperature\": 21.5, \"sensor\": \"north\"\n}\n",
            "utf8",
        ),
        (b"", "utf8"),
        (b"\0\x01ASCII", "base64"),
        (b"\xff\x80mixed", "base64"),
    ];
    let properties = domain::PublishProperties {
        content_type: Some("application/octet-stream".into()),
        ..Default::default()
    };
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let records: Vec<_> = fixtures
        .iter()
        .enumerate()
        .map(|(index, &(payload, _))| ArchiveRecord {
            topic: topic.clone(),
            payload: Bytes::from_static(payload),
            meta: MessageMeta {
                id: MessageId::new(),
                connection_id: connection.id,
                topic_id: TopicId(1),
                received_at: base + Duration::from_secs(index as u64),
                qos: QoS::AtLeastOnce,
                retain: true,
                duplicate: false,
                payload_len: payload.len() as u64,
                properties: Some(properties.clone()),
                payload_state: PayloadState::PendingArchive,
            },
        })
        .collect();
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&records)
        .unwrap();

    let core = CoreHandle::open(path.clone()).unwrap();
    let topic_id = core.topic_id(connection.id, topic).await.unwrap();
    let destination = path.join("messages.jsonl");
    let stats = core
        .export_messages(
            connection.id,
            Some(topic_id),
            destination.clone(),
            ExportFormat::Jsonl,
        )
        .await
        .unwrap();
    let content = std::fs::read_to_string(destination).unwrap();
    assert_eq!(stats.messages, fixtures.len() as u64);
    assert_eq!(stats.bytes, content.len() as u64);
    assert!(content.ends_with('\n'));
    assert_eq!(content.lines().count(), fixtures.len());
    assert!(content.contains("café 温度"));
    for (line, (&(original, encoding), record)) in
        content.lines().zip(fixtures.iter().zip(&records).rev())
    {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        assert_eq!(row["id"], record.meta.id.0.to_string());
        assert_eq!(row["topic"], record.topic.as_str());
        assert_eq!(row["payload_len"], original.len());
        assert_eq!(row["qos"], 1);
        assert_eq!(row["retain"], true);
        assert_eq!(row["dup"], false);
        assert_eq!(
            row["properties"],
            serde_json::to_value(&properties).unwrap()
        );
        assert_eq!(row["payload_encoding"], encoding);
        if encoding == "utf8" {
            assert_eq!(row["payload"].as_str().unwrap().as_bytes(), original);
            assert!(row.get("payload_base64").is_none());
        } else {
            assert_eq!(
                STANDARD
                    .decode(row["payload_base64"].as_str().unwrap())
                    .unwrap(),
                original
            );
            assert!(row.get("payload").is_none());
        }
    }
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn archived_lz4_preview_does_not_change_exported_bytes() {
    use app_core::{Codec, Compression, Content, ExportFormat, Format, ValueSource};
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = profile();
    let topic = TopicName::new("test/lz4").unwrap();
    let id = MessageId::new();
    let payload = b"\x80{\"x\":1}\0";
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&[ArchiveRecord {
            topic: topic.clone(),
            payload: Bytes::from_static(payload),
            meta: MessageMeta {
                id,
                connection_id: connection.id,
                topic_id: TopicId(1),
                received_at: SystemTime::now(),
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: payload.len() as u64,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
        }])
        .unwrap();

    let core = CoreHandle::open(path.clone()).unwrap();
    let value = core
        .preview_value(id, Format::Utf8, Compression::Auto)
        .await
        .unwrap();
    assert_eq!(
        value.source,
        ValueSource::Decompressed {
            codec: Codec::Lz4Block,
            bytes: 8
        }
    );
    assert_eq!(value.preview.content, Content::Text("{\"x\":1}".into()));
    let original = core
        .preview_value(id, Format::Raw, Compression::Original)
        .await
        .unwrap();
    assert_eq!(original.preview.content, Content::Bytes(payload.to_vec()));
    let topic_id = core.topic_id(connection.id, topic).await.unwrap();
    let destination = path.join("messages.jsonl");
    core.export_messages(
        connection.id,
        Some(topic_id),
        destination.clone(),
        ExportFormat::Jsonl,
    )
    .await
    .unwrap();
    let row: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(destination).unwrap()).unwrap();
    assert_eq!(row["payload_encoding"], "base64");
    assert_eq!(
        STANDARD
            .decode(row["payload_base64"].as_str().unwrap())
            .unwrap(),
        payload
    );

    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn history_exports_use_selected_compression_and_preserve_archive() {
    use app_core::{Codec, Compression, ExportFormat, PayloadLookup};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::time::Duration;

    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = profile();
    let topic = TopicName::new("export/compressed").unwrap();
    let fixtures: &[(&[u8], &[u8])] = &[
        (b"\x80{\"x\":1}\0", b"{\"x\":1}"),
        (b"\xb0temperature", b"temperature"),
        (b"\x20\xff\0", b"\xff\0"),
        (b"\x04\x22\x4d\x18", b"\x04\x22\x4d\x18"),
    ];
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let records: Vec<_> = fixtures
        .iter()
        .enumerate()
        .map(|(index, &(wire, _))| ArchiveRecord {
            topic: topic.clone(),
            payload: Bytes::from_static(wire),
            meta: MessageMeta {
                id: MessageId::new(),
                connection_id: connection.id,
                topic_id: TopicId(1),
                received_at: base + Duration::from_secs(index as u64),
                qos: QoS::AtLeastOnce,
                retain: false,
                duplicate: false,
                payload_len: wire.len() as u64,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
        })
        .collect();
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&records)
        .unwrap();

    let core = CoreHandle::open(path.clone()).unwrap();
    let topic_id = core.topic_id(connection.id, topic).await.unwrap();
    let block = Compression::Codec(Codec::Lz4Block);
    for (file, mode, decoded_count, fallbacks) in [
        ("auto.jsonl", Compression::Auto, 1, 1),
        ("block.jsonl", block, 3, 1),
        ("original.jsonl", Compression::Original, 0, 0),
    ] {
        let destination = path.join(file);
        let stats = core
            .export_history(
                connection.id,
                topic_id,
                destination.clone(),
                ExportFormat::Jsonl,
                mode,
            )
            .await
            .unwrap();
        let content = std::fs::read_to_string(destination).unwrap();
        assert_eq!(stats.export.messages, fixtures.len() as u64);
        assert_eq!(stats.export.bytes as usize, content.len());
        assert_eq!(stats.decode_fallbacks, fallbacks);
        assert_eq!(content.lines().count(), fixtures.len());
        for (index, line) in content.lines().rev().enumerate() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let (wire, expanded) = fixtures[index];
            let decoded = index < decoded_count;
            assert_eq!(row["id"], records[index].meta.id.0.to_string());
            assert_eq!(row["payload_len"], wire.len());
            if decoded {
                assert_eq!(row["decoded_from"], "LZ4 Block");
            } else {
                assert!(row.get("decoded_from").is_none());
            }
            if decoded && index < 2 {
                assert_eq!(row["payload_encoding"], "utf8");
                assert_eq!(row["payload"].as_str().unwrap().as_bytes(), expanded);
            } else {
                assert_eq!(row["payload_encoding"], "base64");
                assert_eq!(
                    STANDARD
                        .decode(row["payload_base64"].as_str().unwrap())
                        .unwrap(),
                    if decoded { expanded } else { wire },
                );
            }
        }
    }

    for (file, mode, decoded_count) in [
        ("auto.csv", Compression::Auto, 1),
        ("block.csv", block, 3),
        ("original.csv", Compression::Original, 0),
    ] {
        let destination = path.join(file);
        let stats = core
            .export_history(
                connection.id,
                topic_id,
                destination.clone(),
                ExportFormat::Csv,
                mode,
            )
            .await
            .unwrap();
        let content = std::fs::read_to_string(destination).unwrap();
        assert_eq!(stats.export.bytes as usize, content.len());
        let mut lines = content.lines();
        let with_codec = mode != Compression::Original;
        assert_eq!(lines.next().unwrap().ends_with(",decoded_from"), with_codec);
        for (index, line) in lines.rev().enumerate() {
            let columns: Vec<_> = line.split(',').collect();
            let (wire, expanded) = fixtures[index];
            let decoded = index < decoded_count;
            assert_eq!(columns.len(), if with_codec { 9 } else { 8 });
            assert_eq!(
                STANDARD.decode(columns[7].trim_matches('"')).unwrap(),
                if decoded { expanded } else { wire }
            );
            if with_codec {
                assert_eq!(columns[8], if decoded { "\"LZ4 Block\"" } else { "\"\"" });
            }
        }
    }

    for (record, (wire, _)) in records.iter().zip(fixtures) {
        assert!(
            matches!(core.payload(record.meta.id).await.unwrap(), PayloadLookup::Present(bytes) if bytes.as_ref() == *wire)
        );
    }
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn decoded_list_previews_cover_latest_and_older_values_without_changing_wire_bytes() {
    use app_core::{
        Codec, Compression, CoreError, LIST_PREVIEW_BATCH, ListPreviewKey, PayloadLookup,
    };
    use std::time::Duration;

    fn literal_block(bytes: &[u8]) -> Bytes {
        let mut block = vec![(bytes.len().min(15) as u8) << 4];
        if bytes.len() >= 15 {
            let extra = bytes.len() - 15;
            block.extend(std::iter::repeat_n(255, extra / 255));
            block.push((extra % 255) as u8);
        }
        block.extend(bytes);
        Bytes::from(block)
    }

    let path = temp_path();
    std::fs::create_dir(&path).unwrap();
    let connection = profile();
    let topic = TopicName::new("test/lz4").unwrap();
    let payloads = [
        literal_block(b"{\n\"seq\": 7\n}\0"),
        literal_block(format!("{{\"seq\": 8, \"label\": \"{}\"}}\0", "界".repeat(700)).as_bytes()),
        literal_block(b"two\nlines"),
        Bytes::from_static(b"normal\ntext"),
        Bytes::from_static(b"\xff\0"),
        literal_block(&vec![b'x'; 16 * 1024]),
        Bytes::from("界".repeat(8192).into_bytes()),
    ];
    let ids: Vec<_> = (0..payloads.len()).map(|_| MessageId::new()).collect();
    let now = SystemTime::now();
    let records: Vec<_> = ids
        .iter()
        .zip(&payloads)
        .enumerate()
        .map(|(i, (&id, payload))| ArchiveRecord {
            topic: if i <= 1 {
                topic.clone()
            } else {
                TopicName::new(format!("fixture/{i}")).unwrap()
            },
            payload: payload.clone(),
            meta: MessageMeta {
                id,
                connection_id: connection.id,
                topic_id: TopicId(1),
                received_at: now + Duration::from_millis(i as u64),
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: payload.len() as u64,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
        })
        .collect();
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&records)
        .unwrap();
    let core = CoreHandle::open(path.clone()).unwrap();
    let mut settings = core.settings().await.unwrap();
    settings.auto_expand_limit = 10;
    core.set_settings(settings).await.unwrap();
    let snapshot = core
        .snapshot(Some(connection.id), None, String::new())
        .await
        .unwrap();
    let row = snapshot
        .topics
        .iter()
        .find(|row| row.name == topic.as_str())
        .unwrap();
    assert_eq!(row.preview_message, Some(ids[1]));
    assert!(row.preview.as_deref().unwrap().starts_with("[binary:"));
    let history = core.history(connection.id, row.id, None, 10).await.unwrap();
    assert_eq!(
        history
            .messages
            .iter()
            .map(|meta| meta.id)
            .collect::<Vec<_>>(),
        [ids[1], ids[0]]
    );

    let key = |message, compression| ListPreviewKey {
        message,
        compression,
    };
    let auto = Compression::Auto;
    let block = Compression::Codec(Codec::Lz4Block);
    let keys = vec![
        key(ids[1], auto),
        key(ids[0], auto),
        key(ids[1], Compression::Original),
        key(ids[2], auto),
        key(ids[2], block),
        key(ids[3], auto),
        key(ids[4], auto),
        key(ids[5], block),
        key(MessageId::new(), auto),
    ];
    let previews = core.decoded_list_previews(keys.clone()).await.unwrap();
    let latest = previews[0].as_deref().unwrap();
    assert!(latest.starts_with("{\"seq\": 8, \"label\": \"界"));
    assert!(latest.ends_with('…') && latest.len() <= 131);
    assert_eq!(
        &previews[1..],
        [
            Some("{ \"seq\": 7 }".into()),
            row.preview.clone(),
            Some(format!("[binary: {} B]", payloads[2].len())),
            Some("two lines".into()),
            Some("normal text".into()),
            Some("[binary: 2 B]".into()),
            Some(format!("[binary: {} B]", payloads[5].len())),
            None,
        ]
    );
    assert!(matches!(
        core.decoded_list_previews(vec![keys[0]; LIST_PREVIEW_BATCH + 1])
            .await,
        Err(CoreError::Configuration)
    ));
    assert!(
        matches!(core.payload(ids[1]).await.unwrap(), PayloadLookup::Present(bytes) if bytes == payloads[1])
    );
    let large = snapshot
        .topics
        .iter()
        .find(|row| row.name == "fixture/6")
        .unwrap();
    assert_eq!(large.preview_message, Some(ids[6]));
    let wide = core
        .wide_topic_previews(vec![
            keys[0],
            key(ids[6], auto),
            key(ids[6], Compression::Original),
        ])
        .await
        .unwrap();
    let decoded = wide[0].as_deref().unwrap();
    assert!(decoded.starts_with("{\"seq\": 8, \"label\": \"界"));
    assert_eq!(decoded.chars().count(), 513);
    assert!(decoded.ends_with('…'));
    let large_summary = format!("{}…", "界".repeat(512));
    assert_eq!(wide[1].as_deref(), Some(large_summary.as_str()));
    assert_eq!(wide[1], wide[2]);
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn windows_merge_disjoint_edits_and_reject_stale_writes_after_reopen() {
    use app_core::{CoreError, ThemeMode};
    let path = temp_path();
    let owner = CoreHandle::open(path.clone()).unwrap();
    assert!(matches!(
        CoreHandle::open(path.join(".")),
        Err(CoreError::DirectoryInUse)
    ));
    let a = owner.for_window();
    let b = owner.for_window();
    let base = a.settings().await.unwrap();
    let mut activity = base.clone();
    activity.show_activity = false;
    a.save_preferences(base.clone(), activity).await.unwrap();
    let mut preview = base.clone();
    preview.quick_preview = true;
    let merged = b.save_preferences(base, preview).await.unwrap();
    assert!(!merged.show_activity && merged.quick_preview);
    let mut dark = merged.clone();
    dark.theme = ThemeMode::Dark;
    let mut light = merged.clone();
    light.theme = ThemeMode::Light;
    let expected = b.save_preferences(merged.clone(), dark).await.unwrap();
    assert!(matches!(
        a.save_preferences(merged, light).await,
        Err(CoreError::PreferenceConflict)
    ));
    let original = profile();
    let id = original.id;
    a.upsert_profile_with_password(original.clone(), None)
        .await
        .unwrap();
    let mut edited = original.clone();
    edited.name = "First window".into();
    let saved = a
        .save_profile_edit(edited.clone(), None, Some(original.clone()), vec![], vec![])
        .await
        .unwrap();
    assert!(matches!(
        b.save_profile_edit(original.clone(), None, Some(original), vec![], vec![])
            .await,
        Err(CoreError::ProfileConflict)
    ));
    let filter = domain::Subscription {
        filter: domain::TopicFilter::new("#").unwrap(),
        qos: QoS::AtMostOnce,
    };
    edited.name = "Must not persist".into();
    assert!(
        b.save_profile_edit(
            edited,
            None,
            Some(saved.clone()),
            vec![],
            vec![filter.clone(), filter]
        )
        .await
        .is_err()
    );
    owner.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    assert_eq!(reopened.settings().await.unwrap(), expected);
    assert_eq!(reopened.profiles().await.unwrap(), [saved]);
    assert!(reopened.subscriptions(id).await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
    std::fs::remove_dir_all(path).unwrap();
}

#[tokio::test]
async fn restored_tree_applies_preferences_and_preserves_manual_collapse() {
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let profile = profile();
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let records: Vec<_> = ["z/one", "z/two", "a/branch/leaf"]
            .into_iter()
            .map(|name| ArchiveRecord {
                topic: TopicName::new(name).unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: profile.id,
                    topic_id: TopicId(1),
                    received_at: SystemTime::now(),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: 1,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from_static(b"x"),
            })
            .collect();
        archive.append_batch(&records).unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    let mut settings = core.settings().await.unwrap();
    settings.topic_order = TopicOrder::Topics;
    settings.auto_expand_limit = 2;
    core.set_settings(settings.clone()).await.unwrap();
    let snapshot = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    let names: Vec<_> = snapshot.topics.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        ["z", "z/one", "z/two", "a", "a/branch", "a/branch/leaf"]
    );
    let a = &snapshot.topics[3];
    assert_eq!(a.subtopics, 1);
    assert!(a.expanded);
    assert_eq!(snapshot.topics[5].count, 1);
    core.expand_topic(profile.id, a.id, false).await.unwrap();
    let collapsed = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    assert!(!collapsed.topics.iter().any(|r| r.name == "a/branch"));
    settings.topic_order = TopicOrder::Alphabetical;
    core.set_settings(settings.clone()).await.unwrap();
    let collapsed = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    assert!(!collapsed.topics.iter().any(|r| r.name == "a/branch"));
    settings.auto_expand_limit = 1;
    core.set_settings(settings.clone()).await.unwrap();
    let changed = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    assert!(changed.topics.iter().any(|r| r.name == "a/branch/leaf"));
    assert!(!changed.topics.iter().any(|r| r.name == "z/one"));
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    assert_eq!(reopened.settings().await.unwrap(), settings);
    let restored = reopened
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    assert!(restored.topics.iter().any(|r| r.name == "a/branch/leaf"));
    assert!(!restored.topics.iter().any(|r| r.name == "z/one"));
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn restored_message_aggregates_include_descendants_and_order_siblings() {
    use std::time::Duration;
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let connection = profile();
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let records: Vec<_> = [("a/child", 1), ("z/one", 2), ("z/one", 3), ("z/two", 4)]
            .into_iter()
            .map(|(name, seconds)| ArchiveRecord {
                topic: TopicName::new(name).unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: connection.id,
                    topic_id: TopicId(1),
                    received_at: base + Duration::from_secs(seconds),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: 1,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from_static(b"x"),
            })
            .collect();
        archive.append_batch(&records).unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    let mut settings = core.settings().await.unwrap();
    settings.topic_order = TopicOrder::Messages;
    core.set_settings(settings).await.unwrap();
    let snapshot = core
        .snapshot(Some(connection.id), None, String::new())
        .await
        .unwrap();
    let root = &snapshot.topics[0];
    assert_eq!(root.name, "z");
    assert_eq!(root.count, 0);
    assert_eq!(root.subtopics, 2);
    assert_eq!(root.subtree_messages, 3);
    assert_eq!(root.last_received_at, Some(base + Duration::from_secs(4)));
    let expanded = core
        .expand_topic_rows(connection.id, root.id, None)
        .await
        .unwrap();
    let one = expanded
        .rows
        .iter()
        .find(|row| row.name == "z/one")
        .unwrap();
    assert_eq!(one.count, 2);
    assert_eq!(one.subtree_messages, 2);
    assert_eq!(one.last_received_at, Some(base + Duration::from_secs(3)));
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn filtered_tree_keeps_shared_ancestors_and_searches_only_latest_text() {
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let connection = profile();
    let branch = "70:B3:D5:6F:3A:89/energy-dsmr4/538d72d9";
    let leaf = format!("{branch}/L1Pimp");
    let meter = format!("{branch}/meter");
    let base = SystemTime::now();
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let data = [
            (leaf.as_str(), Bytes::from_static(b"0.608")),
            (
                meter.as_str(),
                Bytes::from(format!("{}L1P", "x".repeat(256))),
            ),
            ("stale", Bytes::from_static(b"l1p")),
            ("stale", Bytes::from_static(b"gone")),
            ("binary", Bytes::from_static(b"l1p\xff")),
        ];
        let records: Vec<_> = data
            .into_iter()
            .enumerate()
            .map(|(index, (name, payload))| ArchiveRecord {
                topic: TopicName::new(name).unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: connection.id,
                    topic_id: TopicId(1),
                    received_at: base + std::time::Duration::from_secs(index as u64),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: payload.len() as u64,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload,
            })
            .collect();
        archive.append_batch(&records).unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    let read = |query: &str| core.topic_window(connection.id, query.to_owned(), 0);
    let original = read("").await.unwrap();
    let mut found = read("L1p").await.unwrap();
    while found.searching_values {
        found = read("L1p").await.unwrap();
    }
    assert_eq!(
        found
            .rows
            .iter()
            .map(|row| (
                row.name.rsplit('/').next().unwrap(),
                row.depth,
                row.expanded
            ))
            .collect::<Vec<_>>(),
        [
            ("70:B3:D5:6F:3A:89", 0, true),
            ("energy-dsmr4", 1, true),
            ("538d72d9", 2, true),
            ("L1Pimp", 3, false),
            ("meter", 3, false)
        ]
    );
    let parent = found.rows[2].id;
    let other_window = core.for_window();
    assert!(
        other_window
            .topic_window(connection.id, String::new(), 0)
            .await
            .unwrap()
            .total
            > 0
    );
    let toggle =
        || core.expand_filtered_topic_rows_at(connection.id, parent, None, 0, "L1p".into());
    assert_eq!(toggle().await.unwrap().total, 3);
    assert!(!read("L1p").await.unwrap().rows[2].expanded);
    assert_eq!(toggle().await.unwrap().total, 5);
    let crossed = read("72D9/l1").await.unwrap();
    assert_eq!(crossed.rows.last().unwrap().name, leaf);
    assert_eq!(crossed.total, 4);
    let cleared = read("").await.unwrap();
    let layout = |rows: &app_core::TopicRows| {
        rows.rows
            .iter()
            .map(|r| (r.id, r.depth, r.expanded))
            .collect::<Vec<_>>()
    };
    assert_eq!(layout(&cleared), layout(&original));

    // Clearing the filter after choosing a deep result reveals its ancestors
    // without leaking that change into a different window's collapsed tree.
    let selected = crossed.rows.last().unwrap().id;
    assert!(!cleared.rows.iter().any(|row| row.id == selected));
    let (index, revealed) = core.reveal_topic(connection.id, selected).await.unwrap();
    assert_eq!(revealed.rows[index - revealed.start].name, leaf);
    assert_eq!(revealed.rows[index - revealed.start].depth, 3);
    assert!(revealed.rows.iter().any(|row| row.name == meter));
    let unchanged = other_window
        .topic_window(connection.id, String::new(), 0)
        .await
        .unwrap();
    assert_eq!(layout(&unchanged), layout(&original));
    core.shutdown().await.unwrap();
    std::fs::remove_dir_all(path).unwrap();
}

#[tokio::test]
async fn tree_expansion_returns_only_open_levels_and_counts_topics_with_values() {
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let connection = profile();
    let base = SystemTime::now();
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let fixtures: &[(&str, &[u8])] = &[
            ("site", b"online"),
            ("site/area/sensor", b"on"),
            ("site/area/sensor", b"off"),
            ("site/area/empty", b"old"),
            ("site/area/empty", b""),
        ];
        let records: Vec<_> = fixtures
            .iter()
            .enumerate()
            .map(|(index, &(name, payload))| ArchiveRecord {
                topic: TopicName::new(name).unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: connection.id,
                    topic_id: TopicId(1),
                    received_at: base + std::time::Duration::from_millis(index as u64),
                    qos: QoS::AtMostOnce,
                    retain: true,
                    duplicate: false,
                    payload_len: payload.len() as u64,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from_static(payload),
            })
            .collect();
        archive.append_batch(&records).unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    let initial = core
        .snapshot(Some(connection.id), None, String::new())
        .await
        .unwrap();
    assert_eq!(initial.topics.len(), 1);
    let site = &initial.topics[0];
    assert_eq!(
        (site.name.as_str(), site.depth, site.expanded),
        ("site", 0, false)
    );
    assert_eq!((site.subtopics, site.subtree_messages), (2, 5));
    // Both windows initially show a closed branch. Their row clicks must each
    // open it, even if the other window clicked before the next snapshot.
    let other = core.for_window();
    let before = other
        .topic_window(connection.id, String::new(), 0)
        .await
        .unwrap();
    assert!(!before.rows[0].expanded);
    let expanded = core
        .expand_topic_rows(connection.id, site.id, None)
        .await
        .unwrap();
    assert_eq!(expanded.rows.len(), 2);
    assert!(expanded.rows[0].expanded);
    let second_click = other
        .expand_topic_rows(connection.id, site.id, None)
        .await
        .unwrap();
    assert!(
        second_click.rows[0].expanded,
        "the second window must open its own branch"
    );
    other
        .expand_topic(connection.id, site.id, false)
        .await
        .unwrap();
    let area = &expanded.rows[1];
    assert_eq!(
        (area.name.as_str(), area.depth, area.expanded),
        ("site/area", 1, false)
    );
    assert_eq!((area.subtopics, area.subtree_messages), (1, 4));
    let deep = core
        .expand_topic_rows(connection.id, area.id, Some(true))
        .await
        .unwrap();
    assert_eq!(deep.rows.len(), 4);
    assert_eq!(
        other
            .snapshot(Some(connection.id), None, String::new())
            .await
            .unwrap()
            .topic_total,
        1
    );
    assert_eq!(
        core.snapshot(Some(connection.id), None, String::new())
            .await
            .unwrap()
            .topic_total,
        4
    );
    let collapsed = core
        .expand_topic_rows(connection.id, site.id, None)
        .await
        .unwrap();
    assert_eq!(collapsed.rows.len(), 1);
    assert!(!collapsed.rows[0].expanded);
    assert_eq!(
        (
            collapsed.rows[0].subtopics,
            collapsed.rows[0].subtree_messages
        ),
        (2, 5)
    );
    let search = core
        .snapshot(Some(connection.id), None, "site".into())
        .await
        .unwrap();
    assert_eq!(search.topics.len(), 4);
    assert_eq!(
        search
            .topics
            .iter()
            .map(|row| row.depth)
            .collect::<Vec<_>>(),
        [0, 1, 2, 2]
    );
    assert!(search.topics[0].expanded && search.topics[1].expanded);
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn restored_previews_use_latest_direct_payload_and_are_bounded() {
    use std::time::Duration;
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let connection = profile();
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let ids: Vec<_> = {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let fixtures: Vec<(&str, u64, Vec<u8>)> = vec![
            ("root/status", 1, b"old".to_vec()),
            ("root/status", 2, b"online\nnow".to_vec()),
            ("root/binary", 3, vec![0, 255, 1]),
            ("root/long", 4, "界".repeat(128 * 1024).into_bytes()),
        ];
        let records: Vec<_> = fixtures
            .into_iter()
            .map(|(name, seconds, data)| ArchiveRecord {
                topic: TopicName::new(name).unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: connection.id,
                    topic_id: TopicId(1),
                    received_at: base + Duration::from_secs(seconds),
                    qos: QoS::AtMostOnce,
                    retain: true,
                    duplicate: false,
                    payload_len: data.len() as u64,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from(data),
            })
            .collect();
        archive.append_batch(&records).unwrap();
        records.iter().map(|record| record.meta.id).collect()
    };
    let core = CoreHandle::open(path.clone()).unwrap();
    let mut settings = core.settings().await.unwrap();
    settings.auto_expand_limit = 10;
    core.set_settings(settings).await.unwrap();
    let snapshot = core
        .snapshot(Some(connection.id), None, String::new())
        .await
        .unwrap();
    let preview = |name: &str| {
        snapshot
            .topics
            .iter()
            .find(|row| row.name == name)
            .unwrap()
            .preview
            .as_deref()
    };
    assert_eq!(preview("root"), None);
    assert_eq!(preview("root/status"), Some("online now"));
    assert_eq!(preview("root/binary"), Some("[binary: 3 B]"));
    let long = preview("root/long").unwrap();
    assert!(long.ends_with('…'));
    assert!(long.len() <= 131);
    assert!(long.chars().count() <= 97);

    // History requests arbitrary visible records rather than the latest value
    // for each topic. Results preserve order, including missing and repeated IDs.
    let missing = MessageId::new();
    let summaries = core
        .message_previews(vec![ids[0], missing, ids[3], ids[2], ids[0]])
        .await
        .unwrap();
    assert_eq!(
        summaries,
        [
            Some("old".into()),
            None,
            Some(long.into()),
            Some("[binary: 3 B]".into()),
            Some("old".into()),
        ]
    );
    assert!(matches!(
        core.message_previews(vec![missing; 33]).await,
        Err(app_core::CoreError::Configuration)
    ));
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn visual_settings_keep_existing_session() {
    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    let profile = profile();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    core.connect(profile.id).await.unwrap();
    let mut settings = core.settings().await.unwrap();
    settings.topic_order = TopicOrder::Alphabetical;
    settings.auto_expand_limit = 4;
    settings.saved_charts.push(app_core::config::SavedChart {
        connection_id: profile.id,
        topic: "sensors/temp".into(),
        path: None,
        compression: Default::default(),
        interpolation: Default::default(),
        color: None,
        y_min: None,
        y_max: None,
        time_range_seconds: None,
        width: Default::default(),
    });
    core.set_settings(settings.clone()).await.unwrap();
    let snapshot = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    assert!(
        snapshot
            .connections
            .iter()
            .any(|connection| connection.id == profile.id)
    );
    assert!(matches!(
        core.disconnect(profile.id).await,
        Ok(()) | Err(app_core::CoreError::Connection)
    ));
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    assert_eq!(
        reopened.settings().await.unwrap().saved_charts,
        settings.saved_charts
    );
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn deleting_profile_updates_worker_settings_and_stays_deleted_after_resave() {
    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    let deleted = profile();
    let retained = profile();
    core.upsert_profile_with_password(deleted.clone(), None)
        .await
        .unwrap();
    core.upsert_profile_with_password(retained.clone(), None)
        .await
        .unwrap();
    let chart = |connection_id| app_core::config::SavedChart {
        connection_id,
        topic: "sensor/value".into(),
        path: None,
        compression: Default::default(),
        interpolation: Default::default(),
        color: None,
        y_min: None,
        y_max: None,
        time_range_seconds: None,
        width: Default::default(),
    };
    let mut settings = core.settings().await.unwrap();
    settings.saved_charts = vec![chart(deleted.id), chart(retained.id)];
    core.set_settings(settings).await.unwrap();
    core.delete_profile(deleted.id).await.unwrap();
    let filtered = core.settings().await.unwrap();
    assert_eq!(filtered.saved_charts, vec![chart(retained.id)]);
    core.set_settings(filtered.clone()).await.unwrap();
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    assert_eq!(reopened.settings().await.unwrap(), filtered);
    assert_eq!(reopened.profiles().await.unwrap(), vec![retained]);
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn stale_settings_save_referencing_deleted_profile_is_rejected_atomically() {
    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    let deleted = profile();
    let retained = profile();
    core.upsert_profile_with_password(deleted.clone(), None)
        .await
        .unwrap();
    core.upsert_profile_with_password(retained.clone(), None)
        .await
        .unwrap();
    let chart = app_core::config::SavedChart {
        connection_id: deleted.id,
        topic: "sensor/value".into(),
        path: None,
        compression: Default::default(),
        interpolation: Default::default(),
        color: None,
        y_min: None,
        y_max: None,
        time_range_seconds: None,
        width: Default::default(),
    };
    let mut settings = core.settings().await.unwrap();
    settings.saved_charts = vec![chart];
    core.set_settings(settings.clone()).await.unwrap();
    core.delete_profile(deleted.id).await.unwrap();
    let filtered = core.settings().await.unwrap();
    assert!(filtered.saved_charts.is_empty());
    assert!(matches!(
        core.set_settings(settings).await,
        Err(app_core::CoreError::Configuration)
    ));
    assert_eq!(core.settings().await.unwrap(), filtered);
    assert_eq!(core.profiles().await.unwrap(), vec![retained]);
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    assert!(reopened.settings().await.unwrap().saved_charts.is_empty());
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn leading_empty_level_is_browsable_after_restore() {
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let profile = profile();
    let message_id = MessageId::new();
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        archive
            .append_batch(&[ArchiveRecord {
                topic: TopicName::new("/sensors/temp").unwrap(),
                meta: MessageMeta {
                    id: message_id,
                    connection_id: profile.id,
                    topic_id: TopicId(1),
                    received_at: SystemTime::now(),
                    qos: QoS::AtLeastOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: 1,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from_static(b"1"),
            }])
            .unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    let resolved = core
        .topic_id(profile.id, TopicName::new("/sensors/temp").unwrap())
        .await
        .unwrap();
    assert!(matches!(
        core.topic_id(profile.id, TopicName::new("missing/topic").unwrap())
            .await,
        Err(app_core::CoreError::NotFound)
    ));
    let snapshot = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    let root = snapshot
        .topics
        .iter()
        .find(|row| row.name.is_empty())
        .unwrap();
    assert_eq!(root.count, 0);
    assert!(root.has_children);
    assert_eq!(
        core.topic_node(profile.id, String::new()).await.unwrap(),
        root.id
    );
    let ancestor = core
        .topic_node(profile.id, "/sensors".into())
        .await
        .unwrap();
    assert!(matches!(
        core.topic_id(profile.id, TopicName::new("/sensors").unwrap())
            .await,
        Err(app_core::CoreError::NotFound)
    ));
    let filtered = core
        .snapshot(Some(profile.id), Some(ancestor), "temp".into())
        .await
        .unwrap();
    assert_eq!(
        filtered
            .topics
            .iter()
            .map(|row| (row.id, row.depth))
            .collect::<Vec<_>>(),
        [(root.id, 0), (ancestor, 1), (resolved, 2)]
    );
    assert_eq!(
        filtered.selected_topic_stats,
        Some(app_core::TopicStats {
            messages: 0,
            topics_with_payload: 1,
            subtree_messages: 1
        })
    );
    assert!(filtered.messages.is_empty());
    assert!(
        core.snapshot(Some(profile.id), Some(root.id), String::new())
            .await
            .unwrap()
            .messages
            .is_empty()
    );
    core.expand_topic(profile.id, root.id, true).await.unwrap();
    let snapshot = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    let sensors = snapshot
        .topics
        .iter()
        .find(|row| row.name == "/sensors")
        .unwrap();
    core.expand_topic(profile.id, sensors.id, true)
        .await
        .unwrap();
    let snapshot = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    let leaf = snapshot
        .topics
        .iter()
        .find(|row| row.name == "/sensors/temp")
        .unwrap();
    assert_eq!(leaf.id, resolved);
    assert_eq!(leaf.count, 1);
    let selected = core
        .snapshot(Some(profile.id), Some(leaf.id), String::new())
        .await
        .unwrap();
    assert_eq!(selected.messages[0].id, message_id);
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn topic_windows_reach_the_end_without_materializing_hidden_descendants() {
    use app_core::TOPIC_WINDOW_SIZE;

    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let profile = profile();
    let roots = TOPIC_WINDOW_SIZE * 2 + 3;
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let records: Vec<_> = (0..roots)
            .map(|i| ArchiveRecord {
                topic: TopicName::new(format!("viewport-{i:04}/reading")).unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: profile.id,
                    topic_id: TopicId(1),
                    received_at: SystemTime::now(),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: 1,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from_static(b"7"),
            })
            .collect();
        for batch in records.chunks(500) {
            archive.append_batch(batch).unwrap();
        }
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    let initial = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    assert_eq!((initial.topic_start, initial.topic_total), (0, roots));
    assert_eq!(initial.topics.len(), TOPIC_WINDOW_SIZE);
    assert!(!initial.topics_truncated);

    let bottom = core
        .topic_window(profile.id, String::new(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(
        (bottom.start, bottom.total),
        (roots - TOPIC_WINDOW_SIZE, roots)
    );
    assert!(
        bottom
            .rows
            .iter()
            .all(|row| row.depth == 0 && !row.expanded)
    );
    let branch = bottom.rows.last().unwrap();
    assert_eq!(branch.name, format!("viewport-{:04}", roots - 1));
    assert!(initial.topics.iter().all(|row| row.id != branch.id));
    let selected_outside_window = core
        .snapshot_at(Some(profile.id), Some(branch.id), String::new(), 0)
        .await
        .unwrap();
    assert_eq!(
        selected_outside_window.selected_topic_stats,
        Some(branch.into())
    );
    let expanded = core
        .expand_topic_rows_at(profile.id, branch.id, Some(true), bottom.start)
        .await
        .unwrap();
    assert_eq!((expanded.start, expanded.total), (bottom.start, roots + 1));
    let refreshed = core
        .snapshot_at(Some(profile.id), None, String::new(), usize::MAX)
        .await
        .unwrap();
    let leaf = refreshed.topics.last().unwrap();
    assert_eq!(leaf.name, format!("{}/reading", branch.name));
    assert_eq!(leaf.preview.as_deref(), Some("7"));
    let collapsed = core
        .expand_topic_rows_at(profile.id, branch.id, Some(false), refreshed.topic_start)
        .await
        .unwrap();
    assert_eq!((collapsed.start, collapsed.total), (bottom.start, roots));
    assert_eq!(collapsed.rows.last().unwrap().id, branch.id);

    let search = core
        .topic_window(profile.id, "reading".into(), usize::MAX)
        .await
        .unwrap();
    // Ancestors do not consume the match budget. Page through the filtered
    // hierarchy just like the ordinary tree, including its final leaf.
    assert_eq!(
        (search.start, search.total),
        (TOPIC_WINDOW_SIZE, 2 * TOPIC_WINDOW_SIZE)
    );
    assert!(search.truncated);
    assert_eq!(search.rows.len(), TOPIC_WINDOW_SIZE);
    let (pairs, remainder) = search.rows.as_chunks::<2>();
    assert!(remainder.is_empty());
    assert!(pairs.iter().all(|pair| pair[0].expanded
        && pair[0].depth == 0
        && pair[1].depth == 1
        && pair[1].name == format!("{}/reading", pair[0].name)));
    let narrow = core
        .topic_window(profile.id, branch.name.clone(), 0)
        .await
        .unwrap();
    assert_eq!(narrow.total, 2);
    assert!(!narrow.truncated);
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn deleting_profile_removes_its_committed_archive_and_keeps_other_profiles() {
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let deleted = profile();
    let retained = profile();
    let deleted_message = MessageId::new();
    let retained_message = MessageId::new();
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let record = |connection_id, id, payload: &'static [u8]| ArchiveRecord {
            topic: TopicName::new("delete/check").unwrap(),
            meta: MessageMeta {
                id,
                connection_id,
                topic_id: TopicId(1),
                received_at: SystemTime::now(),
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: payload.len() as u64,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
            payload: Bytes::from_static(payload),
        };
        archive
            .append_batch(&[
                record(deleted.id, deleted_message, b"deleted"),
                record(retained.id, retained_message, b"retained"),
            ])
            .unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    core.upsert_profile_with_password(deleted.clone(), None)
        .await
        .unwrap();
    core.upsert_profile_with_password(retained.clone(), None)
        .await
        .unwrap();
    core.delete_profile(deleted.id).await.unwrap();
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    assert_eq!(reopened.profiles().await.unwrap(), vec![retained.clone()]);
    assert!(matches!(
        reopened.payload(deleted_message).await.unwrap(),
        app_core::PayloadLookup::Unknown
    ));
    assert!(matches!(
        reopened.payload(retained_message).await.unwrap(),
        app_core::PayloadLookup::Present(payload) if payload.as_ref() == b"retained"
    ));
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn failed_profile_deletion_preserves_config_and_history_after_reopen() {
    use archive_sqlite::repository::RetentionPolicy;
    use std::time::Duration;

    for database in ["config.sqlite", "history.sqlite"] {
        let path = temp_path();
        let target = profile();
        let unrelated = profile();
        let core = CoreHandle::open(path.clone()).unwrap();
        core.upsert_profile_with_password(target.clone(), None)
            .await
            .unwrap();
        core.upsert_profile_with_password(unrelated.clone(), None)
            .await
            .unwrap();
        core.shutdown().await.unwrap();
        let target_message = MessageId::new();
        let unrelated_message = MessageId::new();
        let expired_message = MessageId::new();
        let target_payload = Bytes::from_static(b"target\0\xff");
        let unrelated_payload = Bytes::from_static(b"unrelated\0\x80");
        let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let record = |connection_id, id, received_at, payload: Bytes| ArchiveRecord {
            topic: TopicName::new("deletion/test").unwrap(),
            meta: MessageMeta {
                id,
                connection_id,
                topic_id: TopicId(1),
                received_at,
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: payload.len() as u64,
                properties: None,
                payload_state: PayloadState::PendingArchive,
            },
            payload,
        };
        {
            let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
            archive
                .append_batch(&[
                    record(target.id, target_message, at(3), target_payload.clone()),
                    record(
                        unrelated.id,
                        unrelated_message,
                        at(3),
                        unrelated_payload.clone(),
                    ),
                    record(
                        target.id,
                        expired_message,
                        at(1),
                        Bytes::from_static(b"expired"),
                    ),
                ])
                .unwrap();
            let pruned = archive
                .prune(RetentionPolicy {
                    max_logical_bytes: None,
                    max_messages: None,
                    before: Some(at(2)),
                    max_tombstones: 10,
                })
                .unwrap();
            assert_eq!(pruned.messages, 1);
        }
        rusqlite::Connection::open(path.join(database))
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_delete BEFORE DELETE ON profiles WHEN OLD.id = '{}' \
                 BEGIN SELECT RAISE(ABORT,'test refusal'); END;",
                target.id.0
            ))
            .unwrap();
        let core = CoreHandle::open(path.clone()).unwrap();
        assert!(core.delete_profile(target.id).await.is_err());
        core.shutdown().await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        let profiles = reopened.profiles().await.unwrap();
        assert_eq!(
            profiles.len(),
            2,
            "profile count after {database} refused deletion"
        );
        assert!(profiles.contains(&target));
        assert!(profiles.contains(&unrelated));
        for (id, payload) in [
            (target_message, target_payload),
            (unrelated_message, unrelated_payload),
        ] {
            assert_eq!(
                reopened.payload(id).await.unwrap(),
                app_core::PayloadLookup::Present(payload)
            );
        }
        assert_eq!(
            reopened.payload(expired_message).await.unwrap(),
            app_core::PayloadLookup::Expired
        );
        reopened.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    }
}

#[tokio::test]
async fn clearing_all_history_rolls_back_on_refusal_and_keeps_profile_settings() {
    use app_core::{CoreError, PayloadLookup, config::SavedChart};
    use archive_sqlite::repository::RetentionPolicy;
    use domain::{Subscription, TopicFilter};

    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    let a = profile();
    let mut b = profile();
    b.name = "other broker".into();
    for profile in [&a, &b] {
        core.upsert_profile_with_password(profile.clone(), None)
            .await
            .unwrap();
    }
    let filters = vec![Subscription {
        filter: TopicFilter::new("sensor/#").unwrap(),
        qos: QoS::AtLeastOnce,
    }];
    core.replace_subscriptions(b.id, filters.clone())
        .await
        .unwrap();
    let mut settings = core.settings().await.unwrap();
    // Use the saved chart format so the fixture exercises the profile settings
    // that a user already has on disk when clearing history.
    let chart: SavedChart = serde_json::from_value(serde_json::json!({
        "connection_id": a.id,
        "topic": "sensor/value",
        "interpolation": app_core::config::ChartInterpolation::default(),
        "width": app_core::config::ChartWidth::default(),
    }))
    .unwrap();
    settings.saved_charts.push(chart);
    core.set_settings(settings.clone()).await.unwrap();
    core.shutdown().await.unwrap();

    let archive_path = path.join("history.sqlite");
    let record = |connection_id, payload: &'static [u8]| ArchiveRecord {
        topic: TopicName::new("sensor/value").unwrap(),
        meta: MessageMeta {
            id: MessageId::new(),
            connection_id,
            topic_id: TopicId(1),
            received_at: SystemTime::now(),
            qos: QoS::AtMostOnce,
            retain: false,
            duplicate: false,
            payload_len: payload.len() as u64,
            properties: None,
            payload_state: PayloadState::PendingArchive,
        },
        payload: Bytes::from_static(payload),
    };
    let expired = record(a.id, b"expired");
    let archived = [record(a.id, b"123"), record(b.id, &[0, 255, 1])];
    {
        let mut archive = Repository::open(&archive_path).unwrap();
        archive
            .append_batch(std::slice::from_ref(&expired))
            .unwrap();
        archive
            .prune(RetentionPolicy {
                max_logical_bytes: None,
                max_messages: Some(0),
                before: None,
                max_tombstones: 10,
            })
            .unwrap();
        archive.append_batch(&archived).unwrap();
    }
    // Refuse deleting one profile after the transaction has cleared the
    // messages and tombstones. Rollback must also restore the aggregate trigger.
    rusqlite::Connection::open(&archive_path).unwrap().execute_batch(&format!(
        "CREATE TRIGGER refuse_clear BEFORE DELETE ON profiles WHEN OLD.id = '{}'\n         BEGIN SELECT RAISE(ABORT, 'test refusal'); END;", b.id.0
    )).unwrap();

    let core = CoreHandle::open(path.clone()).unwrap();
    let window = core.for_window();
    let selected = window
        .topic_id(a.id, archived[0].topic.clone())
        .await
        .unwrap();
    assert!(matches!(
        core.clear_all_history().await,
        Err(CoreError::Storage)
    ));
    let snapshot = window
        .snapshot(Some(a.id), Some(selected), String::new())
        .await
        .unwrap();
    assert_eq!(snapshot.history_generation, 0);
    assert_eq!(snapshot.messages[0].id, archived[0].meta.id);
    drop(window);
    core.shutdown().await.unwrap();

    let core = CoreHandle::open(path.clone()).unwrap();
    for item in &archived {
        assert_eq!(
            core.payload(item.meta.id).await.unwrap(),
            PayloadLookup::Present(item.payload.clone())
        );
    }
    assert_eq!(
        core.payload(expired.meta.id).await.unwrap(),
        PayloadLookup::Expired
    );
    assert!(core.profiles().await.unwrap().contains(&b));
    {
        let db = rusqlite::Connection::open(&archive_path).unwrap();
        let has_trigger: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='archived_aggregate_delete')",
            [],
            |row| row.get(0),
        ).unwrap();
        assert!(has_trigger);
        db.execute_batch("DROP TRIGGER refuse_clear;").unwrap();
    }
    let window = core.for_window();
    let selected = window
        .topic_id(a.id, archived[0].topic.clone())
        .await
        .unwrap();
    let generation = core.clear_all_history().await.unwrap();
    let snapshot = window
        .snapshot(Some(a.id), Some(selected), String::new())
        .await
        .unwrap();
    assert_eq!(snapshot.history_generation, generation);
    assert!(snapshot.topics.is_empty() && snapshot.messages.is_empty());
    assert!(snapshot.selected_topic_stats.is_none());
    drop(window);
    core.shutdown().await.unwrap();

    let reopened = CoreHandle::open(path.clone()).unwrap();
    let saved = reopened.profiles().await.unwrap();
    assert_eq!(saved.len(), 2);
    assert!(saved.contains(&a) && saved.contains(&b));
    assert_eq!(reopened.subscriptions(b.id).await.unwrap(), filters);
    assert_eq!(reopened.settings().await.unwrap(), settings);
    for item in archived.iter().chain([&expired]) {
        assert_eq!(
            reopened.payload(item.meta.id).await.unwrap(),
            PayloadLookup::Unknown
        );
        let snapshot = reopened
            .snapshot(Some(item.meta.connection_id), None, String::new())
            .await
            .unwrap();
        assert!(snapshot.topics.is_empty() && snapshot.messages.is_empty());
    }
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn decoding_retained_tombstone_reports_expired_payload() {
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let connection = profile();
    let message = MessageId::new();
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        archive
            .append_batch(&[ArchiveRecord {
                topic: TopicName::new("retention/check").unwrap(),
                meta: MessageMeta {
                    id: message,
                    connection_id: connection.id,
                    topic_id: TopicId(1),
                    received_at: SystemTime::now(),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: 1,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload: Bytes::from_static(b"x"),
            }])
            .unwrap();
        archive
            .prune(archive_sqlite::repository::RetentionPolicy {
                max_logical_bytes: Some(0),
                max_messages: None,
                before: None,
                max_tombstones: 10,
            })
            .unwrap();
    }
    let core = CoreHandle::open(path.clone()).unwrap();
    assert!(matches!(
        core.decode(message, app_core::Format::Utf8).await,
        Err(app_core::CoreError::PayloadExpired)
    ));
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn idle_topic_indexes_are_reclaimed_for_other_profiles() {
    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    let mut profiles = Vec::new();
    for _ in 0..11 {
        let profile = profile();
        core.upsert_profile_with_password(profile.clone(), None)
            .await
            .unwrap();
        core.snapshot(Some(profile.id), None, String::new())
            .await
            .unwrap();
        profiles.push(profile);
    }
    for profile in profiles {
        core.snapshot(Some(profile.id), None, String::new())
            .await
            .unwrap();
    }
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn reconnect_immediately_after_confirmed_disconnect() {
    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    let profile = profile();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    core.connect(profile.id).await.unwrap();
    // No broker accepts this fixture profile. A queued connect can be stopped
    // before any MQTT DISCONNECT is sent, which must remain visible as an error.
    assert!(matches!(
        core.disconnect(profile.id).await,
        Ok(()) | Err(app_core::CoreError::Connection)
    ));
    core.connect(profile.id).await.unwrap();
    assert!(matches!(
        core.disconnect(profile.id).await,
        Ok(()) | Err(app_core::CoreError::Connection)
    ));
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

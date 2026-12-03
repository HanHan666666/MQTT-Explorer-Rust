use app_core::{ConnectionState, CoreHandle, PayloadLookup, PublishOutcome, ShutdownProgress};
use bytes::Bytes;
use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, TopicFilter, TopicName, Transport,
};
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

async fn packet(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let header = stream.read_u8().await.unwrap();
    let mut length = 0usize;
    let mut multiplier = 1usize;
    loop {
        let b = stream.read_u8().await.unwrap();
        length += usize::from(b & 127) * multiplier;
        if b & 128 == 0 {
            break;
        }
        multiplier *= 128;
        assert!(multiplier <= 128 * 128 * 128);
    }
    let mut data = vec![0; length];
    stream.read_exact(&mut data).await.unwrap();
    (header, data)
}

fn profile(port: u16) -> ConnectionProfile {
    ConnectionProfile {
        id: ConnectionId::new(),
        name: "loopback".into(),
        protocol: ProtocolVersion::V311,
        client_id: "core-workflow".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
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
    std::env::temp_dir().join(format!("mqtt-core-workflow-{}", uuid::Uuid::new_v4()))
}

#[tokio::test]
async fn agent_pages_survive_archiving_and_reopen_without_replaying_rows() {
    use agent_api::{Code, Decode, Format, Request};
    let result = timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let profile = profile(listener.local_addr().unwrap().port());
        let connection = profile.id;
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        core.upsert_profile_with_password(profile, None)
            .await
            .unwrap();
        let mut settings = core.settings().await.unwrap();
        settings.agent_enabled = true;
        core.set_settings(settings).await.unwrap();
        let topic = TopicName::new("agent/demo").unwrap();
        let history = |cursor| Request::History {
            connection,
            topic: topic.clone(),
            limit: 1,
            max_bytes: 4096,
            since_ns: None,
            until_ns: None,
            cursor,
            decode: Decode::Auto,
        };
        core.connect(connection).await.unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(packet(&mut stream).await.0, 0x10);
        stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();

        async fn send(stream: &mut TcpStream, bytes: &[u8]) {
            let mut data = vec![
                0x30,
                (2 + b"agent/demo".len() + bytes.len()) as u8,
                0,
                b"agent/demo".len() as u8,
            ];
            data.extend(b"agent/demo");
            data.extend(bytes);
            stream.write_all(&data).await.unwrap();
        }
        let filter = TopicFilter::new("agent/+").unwrap();
        while !app_core::agent::connections(&core)
            .await
            .unwrap()
            .iter()
            .any(|profile| profile.state == "connected")
        {
            sleep(Duration::from_millis(10)).await;
        }
        let watch = app_core::agent::watch(&core, connection, filter, 1, 2000);
        let (watched, ()) = tokio::join!(watch, async {
            sleep(Duration::from_millis(50)).await;
            send(&mut stream, b"cold").await;
        });
        assert_eq!(watched.unwrap()["messages"][0]["payload"], "cold");
        core.flush().await.unwrap();

        let gzip = [
            31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 203, 200, 47, 1, 0, 199, 129, 136, 12, 3, 0, 0, 0,
        ];
        send(&mut stream, &gzip).await;
        let first = loop {
            let page = app_core::agent::online_read(&core, history(None))
                .await
                .unwrap();
            if page["next_cursor"].is_string() {
                break page;
            }
            sleep(Duration::from_millis(10)).await;
        };
        assert_eq!(first["messages"][0]["payload"], "hot");
        assert_eq!(first["messages"][0]["decoded_from"], "Gzip");
        let topics = || Request::Topics {
            connection,
            prefix: Some("agent/".into()),
            limit: 100,
            after: None,
            depth: Some(1),
        };
        let pending = app_core::agent::online_read(&core, topics()).await.unwrap();
        assert_eq!(pending["topics"][0]["message_count"], 2);
        assert_eq!(pending["branches"][0]["prefix"], "agent");
        assert_eq!(pending["branches"][0]["message_count"], 2);
        assert_eq!(
            pending["topics"][0]["last_received_at_ns"],
            first["messages"][0]["received_at_ns_exact"]
        );
        let cursor = first["next_cursor"].as_str().unwrap().to_owned();
        core.flush().await.unwrap();
        assert_eq!(
            app_core::agent::online_read(&core, topics()).await.unwrap(),
            pending
        );
        let next = app_core::agent::online_read(&core, history(Some(cursor.clone())))
            .await
            .unwrap();
        assert_eq!(next["messages"][0]["payload"], "cold");
        assert!(next["next_cursor"].is_null());

        let export = |format, out: &std::path::Path| Request::Export {
            connection,
            topic: topic.clone(),
            format,
            out: out.to_str().unwrap().into(),
            decode: Decode::Original,
        };
        let online = [(Format::Jsonl, "jsonl"), (Format::Csv, "csv")];
        for (format, extension) in online {
            let file = path.join(format!("online.{extension}"));
            let stats = app_core::agent::online_read(&core, export(format, &file))
                .await
                .unwrap();
            assert_eq!(stats["messages"], 2);
        }
        core.disconnect(connection).await.unwrap();
        core.shutdown().await.unwrap();
        for (format, extension) in online {
            let file = path.join(format!("offline.{extension}"));
            let stats = app_core::agent::offline_read(&path, export(format, &file)).unwrap();
            assert_eq!(stats["messages"], 2);
            let bytes = std::fs::read(&file).unwrap();
            assert_eq!(
                bytes,
                std::fs::read(path.join(format!("online.{extension}"))).unwrap()
            );
            assert_eq!(
                app_core::agent::offline_read(&path, export(format, &file))
                    .unwrap_err()
                    .code,
                Code::Io
            );
            assert_eq!(std::fs::read(file).unwrap(), bytes);
        }
        let saved = path.join("wire.bin");
        let message_id =
            serde_json::from_value(first["messages"][0]["message_id"].clone()).unwrap();
        app_core::agent::offline_read(
            &path,
            Request::Message {
                message_id,
                decode: Decode::Original,
                save_to: Some(saved.to_str().unwrap().into()),
                save_decoded_to: None,
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(saved).unwrap(), gzip);
        let decoded = path.join("decoded.txt");
        let saved = app_core::agent::offline_read(
            &path,
            Request::Message {
                message_id,
                decode: Decode::Auto,
                save_to: None,
                save_decoded_to: Some(decoded.to_str().unwrap().into()),
            },
        )
        .unwrap();
        assert_eq!(saved["saved_original"], false);
        assert_eq!(saved["bytes_written"], 3);
        assert_eq!(std::fs::read(decoded).unwrap(), b"hot");
        assert_eq!(
            app_core::agent::offline_read(&path, history(Some(cursor)))
                .unwrap_err()
                .code,
            Code::HistoryInvalidated
        );
        assert_eq!(
            app_core::agent::offline_read(&path, Request::Connect { connection })
                .unwrap_err()
                .code,
            Code::AppNotRunning
        );
        path
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(result);
}

#[tokio::test]
async fn agent_control_rechecks_permission_and_saved_target_before_connecting() {
    use agent_api::{Code, Permission, Request};
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut profile = profile(listener.local_addr().unwrap().port());
    let connection = profile.id;
    let path = temp_path();
    let core = CoreHandle::open(path.clone()).unwrap();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    let mut settings = core.settings().await.unwrap();
    settings.agent_enabled = true;
    core.set_settings(settings.clone()).await.unwrap();
    assert!(
        matches!(app_core::agent::target(&core, connection).await, Err(err) if err.code == Code::PermissionDenied)
    );
    settings.agent_permission = Permission::Confirm;
    core.set_settings(settings.clone()).await.unwrap();
    let previous = app_core::agent::target(&core, connection).await.unwrap();
    profile.name = "edited after confirmation".into();
    core.upsert_profile_with_password(profile, None)
        .await
        .unwrap();
    assert_eq!(
        app_core::agent::execute_control(&core, previous, Request::Connect { connection })
            .await
            .unwrap_err()
            .code,
        Code::PermissionDenied
    );
    let previous = app_core::agent::target(&core, connection).await.unwrap();
    settings.agent_permission = Permission::ReadOnly;
    core.set_settings(settings).await.unwrap();
    assert_eq!(
        app_core::agent::execute_control(&core, previous, Request::Connect { connection })
            .await
            .unwrap_err()
            .code,
        Code::PermissionDenied
    );
    assert!(
        timeout(Duration::from_millis(150), listener.accept())
            .await
            .is_err()
    );
    core.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn approved_binary_agent_publish_preserves_wire_bytes() {
    use agent_api::{Permission, Request};

    let path = timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let config = profile(listener.local_addr().unwrap().port());
        let connection = config.id;
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        core.upsert_profile_with_password(config, None)
            .await
            .unwrap();
        let mut settings = core.settings().await.unwrap();
        settings.agent_enabled = true;
        settings.agent_permission = Permission::Confirm;
        core.set_settings(settings).await.unwrap();
        core.connect(connection).await.unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(packet(&mut stream).await.0, 0x10);
        stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
        while app_core::agent::connections(&core).await.unwrap()[0].state != "connected" {
            sleep(Duration::from_millis(10)).await;
        }

        let topic = b"test/raw";
        let bytes = [0xff, 0x80, 0, 0x04, 0x22, 0x4d, 0x18];
        let request = Request::PublishBytes {
            connection,
            topic: TopicName::new(std::str::from_utf8(topic).unwrap()).unwrap(),
            payload: bytes.to_vec(),
            qos: 1,
            retain: false,
        };
        let target = app_core::agent::target(&core, connection).await.unwrap();
        let (result, ()) = tokio::join!(
            app_core::agent::execute_control(&core, target, request),
            async {
                let (header, body) = packet(&mut stream).await;
                assert_eq!(header, 0x32);
                assert_eq!(u16::from_be_bytes([body[0], body[1]]) as usize, topic.len());
                let packet_id = 2 + topic.len();
                assert_eq!(&body[2..packet_id], topic);
                assert_eq!(&body[packet_id + 2..], bytes);
                stream
                    .write_all(&[0x40, 2, body[packet_id], body[packet_id + 1]])
                    .await
                    .unwrap();
            }
        );
        assert_eq!(result.unwrap()["broker_acknowledged"], true);
        let (closed, ()) = tokio::join!(core.shutdown(), async {
            assert_eq!(packet(&mut stream).await, (0xe0, vec![]));
        });
        closed.unwrap();
        path
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(path);
}

#[tokio::test]
async fn interactive_first_failure_stops_but_established_sessions_reconnect() {
    timeout(Duration::from_secs(15), async {
        for (protocol, refused, success) in [
            (
                ProtocolVersion::V311,
                &[0x20, 2, 0, 3][..],
                &[0x20, 2, 0, 0][..],
            ),
            (
                ProtocolVersion::V5,
                &[0x20, 3, 0, 0x88, 0][..],
                &[0x20, 3, 0, 0, 0][..],
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut profile = profile(listener.local_addr().unwrap().port());
            profile.protocol = protocol;
            let id = profile.id;
            let path = temp_path();
            let core = CoreHandle::open(path.clone()).unwrap();
            core.upsert_profile_with_password(profile, None)
                .await
                .unwrap();

            core.connect_interactive(id).await.unwrap();
            let (mut first, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut first).await.0, 0x10);
            first.write_all(refused).await.unwrap();
            drop(first);
            loop {
                let snapshot = core
                    .workspace_snapshot_at(Some(id), None, String::new(), 0)
                    .await
                    .unwrap();
                let connection = snapshot
                    .connections
                    .iter()
                    .find(|connection| connection.id == id)
                    .unwrap();
                if connection.state == ConnectionState::Stopped {
                    assert!(!connection.authentication_rejected);
                    break;
                }
                assert_eq!(
                    connection.state,
                    ConnectionState::Connecting,
                    "first failure must not enter backoff"
                );
                sleep(Duration::from_millis(10)).await;
            }
            assert!(
                timeout(Duration::from_millis(1200), listener.accept())
                    .await
                    .is_err()
            );

            core.connect_interactive(id).await.unwrap();
            let (mut second, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut second).await.0, 0x10);
            second.write_all(success).await.unwrap();
            loop {
                let snapshot = core
                    .workspace_snapshot_at(Some(id), None, String::new(), 0)
                    .await
                    .unwrap();
                if snapshot.connections.iter().any(|connection| {
                    connection.id == id && connection.state == ConnectionState::Connected
                }) {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            drop(second);
            let (mut reconnected, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut reconnected).await.0, 0x10);
            reconnected.write_all(success).await.unwrap();
            loop {
                let snapshot = core
                    .workspace_snapshot_at(Some(id), None, String::new(), 0)
                    .await
                    .unwrap();
                if snapshot.connections.iter().any(|connection| {
                    connection.id == id
                        && connection.state == ConnectionState::Connected
                        && connection.reconnects == 1
                }) {
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            core.disconnect(id).await.unwrap();
            assert_eq!(packet(&mut reconnected).await.0, 0xe0);
            core.shutdown().await.unwrap();
            let _ = std::fs::remove_dir_all(path);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn retained_clear_sends_an_empty_qos1_publish_and_reports_the_broker_result() {
    timeout(Duration::from_secs(10), async {
        for (protocol, response, expected) in [
            (ProtocolVersion::V311, None, PublishOutcome::Acknowledged),
            (
                ProtocolVersion::V5,
                Some(0x87), // Not authorized.
                PublishOutcome::BrokerRejected(0x87),
            ),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (release_ack, wait_for_release) = tokio::sync::oneshot::channel();
            let (disconnected, finish_broker) = tokio::sync::oneshot::channel();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                let connack: &[u8] = if protocol == ProtocolVersion::V5 {
                    &[0x20, 3, 0, 0, 0]
                } else {
                    &[0x20, 2, 0, 0]
                };
                stream.write_all(connack).await.unwrap();

                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x33); // PUBLISH, QoS 1, RETAIN.
                let topic = b"clear/exact";
                let end = 2 + topic.len();
                assert_eq!(&data[..2], &(topic.len() as u16).to_be_bytes());
                assert_eq!(&data[2..end], topic);
                let [hi, lo] = [data[end], data[end + 1]];
                assert_eq!(
                    &data[end + 2..],
                    if response.is_some() { &[0][..] } else { &[] }
                );
                wait_for_release.await.unwrap();
                let ack = if let Some(reason) = response {
                    vec![0x40, 4, hi, lo, reason, 0]
                } else {
                    vec![0x40, 2, hi, lo]
                };
                stream.write_all(&ack).await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0xe0);
                finish_broker.await.unwrap();
            });

            let path = temp_path();
            let core = CoreHandle::open(path.clone()).unwrap();
            let mut connection = profile(port);
            connection.protocol = protocol;
            let id = connection.id;
            core.upsert_profile_with_password(connection, None)
                .await
                .unwrap();
            core.connect(id).await.unwrap();
            let receipt = core
                .clear_retained(id, TopicName::new("clear/exact").unwrap())
                .await
                .unwrap();
            let mut outcome = std::pin::pin!(receipt.wait());
            assert!(
                futures_lite::future::poll_once(outcome.as_mut())
                    .await
                    .is_none()
            );
            release_ack.send(()).unwrap();
            assert_eq!(outcome.await, expected);
            let result = core.disconnect(id).await;
            disconnected.send(()).unwrap();
            broker.await.unwrap();
            result.unwrap();
            core.shutdown().await.unwrap();
            let _ = std::fs::remove_dir_all(path);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn tracked_publish_reports_wire_outcomes_instead_of_queue_admission() {
    timeout(Duration::from_secs(20), async {
        for protocol in [ProtocolVersion::V311, ProtocolVersion::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (release_ack, wait_for_release) = tokio::sync::oneshot::channel();
            let (release_late_ack, wait_for_timeout) = tokio::sync::oneshot::channel();
            let (disconnected, finish_broker) = tokio::sync::oneshot::channel();
            let v5 = protocol == ProtocolVersion::V5;
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                let connack: &[u8] = if v5 {
                    &[0x20, 3, 0, 0, 0]
                } else {
                    &[0x20, 2, 0, 0]
                };
                stream.write_all(connack).await.unwrap();

                let (header, body) = packet(&mut stream).await;
                assert_eq!(header, 0x30);
                assert!(body.ends_with(b"qos0"));

                let (header, body) = packet(&mut stream).await;
                assert_eq!(header, 0x32);
                assert!(body.ends_with(b"qos1"));
                wait_for_release.await.unwrap();
                let first_id = [body[3], body[4]];

                if v5 {
                    let (header, body) = packet(&mut stream).await;
                    assert_eq!(header, 0x32);
                    assert!(body.ends_with(b"rejected"));
                    // A newer publish can finish first. Match each receipt to its own packet ID.
                    stream
                        .write_all(&[0x40, 4, body[3], body[4], 0x87, 0])
                        .await
                        .unwrap();
                    stream
                        .write_all(&[0x40, 4, first_id[0], first_id[1], 0x10, 0])
                        .await
                        .unwrap();
                } else {
                    stream
                        .write_all(&[0x40, 2, first_id[0], first_id[1]])
                        .await
                        .unwrap();
                }

                let (header, body) = packet(&mut stream).await;
                assert_eq!(header, 0x34);
                assert!(body.ends_with(b"qos2"));
                let packet_id = [body[3], body[4]];
                stream
                    .write_all(&[0x50, 2, packet_id[0], packet_id[1]])
                    .await
                    .unwrap();
                assert_eq!(packet(&mut stream).await, (0x62, packet_id.to_vec()));
                stream
                    .write_all(&[0x70, 2, packet_id[0], packet_id[1]])
                    .await
                    .unwrap();

                if v5 {
                    let (header, body) = packet(&mut stream).await;
                    assert_eq!(header, 0x32);
                    assert!(body.ends_with(b"no-ack"));
                    wait_for_timeout.await.unwrap();
                    // Timing out locally does not cancel protocol work. Let the
                    // client finish the publish so graceful disconnect can drain.
                    stream
                        .write_all(&[0x40, 2, body[3], body[4]])
                        .await
                        .unwrap();
                }
                assert_eq!(packet(&mut stream).await.0, 0xe0);
                // Keep the peer open while the client observes its DISCONNECT flush.
                finish_broker.await.unwrap();
            });
            let path = temp_path();
            let core = CoreHandle::open(path.clone()).unwrap();
            let mut connection = profile(port);
            connection.protocol = protocol;
            let id = connection.id;
            core.upsert_profile_with_password(connection, None)
                .await
                .unwrap();
            core.connect(id).await.unwrap();
            let publish = |payload: &'static [u8], qos| {
                core.publish_tracked(
                    id,
                    TopicName::new("t").unwrap(),
                    Bytes::from_static(payload),
                    qos,
                    false,
                    None,
                )
            };
            let receipt = publish(b"qos0", QoS::AtMostOnce).await.unwrap();
            let sent =
                tokio::task::spawn_blocking(move || futures_lite::future::block_on(receipt.wait()))
                    .await
                    .unwrap();
            assert_eq!(sent, PublishOutcome::Sent);

            let mut first =
                std::pin::pin!(publish(b"qos1", QoS::AtLeastOnce).await.unwrap().wait());
            assert!(
                futures_lite::future::poll_once(first.as_mut())
                    .await
                    .is_none()
            );
            release_ack.send(()).unwrap();
            if v5 {
                let rejected = publish(b"rejected", QoS::AtLeastOnce).await.unwrap();
                assert_eq!(rejected.wait().await, PublishOutcome::BrokerRejected(0x87));
            }
            assert_eq!(
                first.await,
                if v5 {
                    PublishOutcome::NoMatchingSubscribers
                } else {
                    PublishOutcome::Acknowledged
                }
            );

            let completed = publish(b"qos2", QoS::ExactlyOnce).await.unwrap();
            assert_eq!(completed.wait().await, PublishOutcome::Acknowledged);
            if v5 {
                let missing = publish(b"no-ack", QoS::AtLeastOnce).await.unwrap();
                assert_eq!(missing.wait().await, PublishOutcome::TimedOut);
                release_late_ack.send(()).unwrap();
            }
            let result = core.disconnect(id).await;
            disconnected.send(()).unwrap();
            broker.await.unwrap();
            result.unwrap();
            core.shutdown().await.unwrap();
            let _ = std::fs::remove_dir_all(path);
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn publish_ingest_archive_and_restart() {
    timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (suback_tx, suback_rx) = tokio::sync::oneshot::channel::<()>();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            let (header, data) = packet(&mut stream).await;
            assert_eq!(header, 0x82);
            stream.write_all(&[0x90, 3, data[0], data[1], 1]).await.unwrap();
            suback_tx.send(()).unwrap();
            let (header, data) = packet(&mut stream).await;
            assert_eq!(header, 0x32);
            let len = usize::from(u16::from_be_bytes([data[0], data[1]]));
            let pkid = [data[2 + len], data[3 + len]];
            assert_eq!(&data[4 + len..], br#"{"value":42}"#);
            stream.write_all(&[0x40, 2, pkid[0], pkid[1]]).await.unwrap();
            // Echo on a distinct broker packet ID to test inbound ingestion and ACK.
            let mut frame = vec![0x32, data.len() as u8, data[0], data[1]];
            frame.extend_from_slice(&data[2..2+len]); frame.extend_from_slice(&[0, 44]); frame.extend_from_slice(&data[4+len..]);
            stream.write_all(&frame).await.unwrap();
            let (header, data) = packet(&mut stream).await;
            assert_eq!(header, 0x40); assert_eq!(&data[..2], &[0, 44]);
        });
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        let p = profile(port); let id = p.id;
        core.upsert_profile_with_password(p.clone(), None).await.unwrap();
        core.connect(id).await.unwrap();
        loop {
            let s = core.snapshot(Some(id), None, String::new()).await.unwrap();
            if s.connections.iter().any(|c| c.id == id && c.state == ConnectionState::Connected) { break; }
            sleep(Duration::from_millis(20)).await;
        }
        core.subscribe(id, TopicFilter::new("test/+").unwrap(), QoS::AtLeastOnce).await.unwrap();
        let other_window = core.for_window();
        other_window.connect(id).await.unwrap();
        timeout(Duration::from_secs(5), suback_rx).await.expect("broker did not receive subscribe").unwrap();
        core.publish(id, TopicName::new("test/topic").unwrap(), Bytes::from_static(br#"{"value":42}"#), QoS::AtLeastOnce, false).await.unwrap();
        let message = timeout(Duration::from_secs(5), async { loop {
            let s = core.snapshot(Some(id), None, String::new()).await.unwrap();
            if let Some(m) = s.messages.first() { break m.clone(); }
            sleep(Duration::from_millis(20)).await;
        }}).await.expect("ingested message did not appear");
        let hot_snapshot = other_window.snapshot(Some(id), None, String::new()).await.unwrap();
        assert_eq!(hot_snapshot.connections.len(), 1);
        assert_eq!(hot_snapshot.messages[0].id, message.id);
        drop(other_window);
        let hot_root = hot_snapshot.topics.iter().find(|row| row.name == "test").unwrap();
        assert!(!hot_root.expanded);
        assert_eq!((hot_root.subtopics, hot_root.subtree_messages), (1, 1));
        let hot_rows = core.expand_topic_rows(id, hot_root.id, Some(true)).await.unwrap();
        let hot_topic = hot_rows.rows.iter().find(|row| row.name == "test/topic").unwrap();
        assert_eq!(hot_topic.preview.as_deref(), Some(r#"{"value":42}"#));
        assert_eq!(hot_snapshot.topics.iter().find(|row| row.name == "test").unwrap().preview, None);
        let held1 = match core.payload(message.id).await.unwrap() { PayloadLookup::Present(b) => b, _ => panic!("missing first payload") };
        let held2 = match core.payload(message.id).await.unwrap() { PayloadLookup::Present(b) => b, _ => panic!("missing second payload") };
        let clone = held1.clone();
        assert!(matches!(core.payload(message.id).await, Err(app_core::CoreError::Busy)));
        drop(held1);
        assert!(matches!(core.payload(message.id).await, Err(app_core::CoreError::Busy)));
        drop(clone);
        assert!(matches!(core.payload(message.id).await.unwrap(), PayloadLookup::Present(_)));
        drop(held2);
        assert!(matches!(core.payload(message.id).await.unwrap(), PayloadLookup::Present(b) if b.as_ref() == br#"{"value":42}"#));
        // Exercise decoding from a non-Tokio GUI-style executor using actual data.
        let external_core = core.clone();
        let message_id = message.id;
        let preview = tokio::task::spawn_blocking(move || futures_lite::future::block_on(external_core.decode(message_id, app_core::Format::Json))).await.unwrap().unwrap();
        assert!(matches!(preview.content, app_core::Content::Text(ref text) if text.contains("42")));
        core.flush().await.unwrap();
        let metrics = core.snapshot(Some(id), None, String::new()).await.unwrap().archive_metrics;
        assert_eq!(metrics.batches, 1);
        assert_eq!(metrics.failed_batches, 0);
        assert_eq!(metrics.records, 1);
        assert!(metrics.total_micros >= metrics.max_micros);
        core.flush().await.unwrap();
        assert_eq!(core.snapshot(Some(id), None, String::new()).await.unwrap().archive_metrics.batches, 1);
        core.shutdown().await.unwrap();
        broker.await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        assert_eq!(reopened.profiles().await.unwrap(), vec![p]);
        assert!(matches!(reopened.payload(message.id).await.unwrap(), PayloadLookup::Present(b) if b.as_ref() == br#"{"value":42}"#));
        let restored = reopened.snapshot(Some(id), None, String::new()).await.unwrap();
        let root = restored.topics.iter().find(|topic| topic.name == "test").expect("archived root is browsable without reconnecting");
        assert!(root.has_children);
        reopened.expand_topic(id, root.id, true).await.unwrap();
        let restored = reopened.snapshot(Some(id), None, String::new()).await.unwrap();
        let topic = restored.topics.iter().find(|topic| topic.name == "test/topic").expect("archived topic is browsable after expansion");
        assert_eq!(topic.count, 1);
        assert_eq!(topic.preview.as_deref(), Some(r#"{"value":42}"#));
        let selected = reopened.snapshot(Some(id), Some(topic.id), String::new()).await.unwrap();
        assert!(selected.messages.iter().any(|m| m.id == message.id));
        reopened.shutdown().await.unwrap();
        // Each test owns a unique directory and removes it after all workers shut down.
        let _ = std::fs::remove_dir_all(path);
    }).await.unwrap();
}

#[test]
fn core_futures_work_without_a_tokio_runtime_on_caller_thread() {
    // A GUI executor need not enter Tokio. Guard the whole workflow with a
    // channel deadline so a stopped worker cannot hang the test indefinitely.
    let (done, result) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        futures_lite::future::block_on(async {
            assert!(core.profiles().await.unwrap().is_empty());
            // An unknown message should be reported without requiring the
            // caller thread to own a Tokio reactor.
            assert!(
                core.decode(domain::MessageId::new(), app_core::Format::Json)
                    .await
                    .is_err()
            );
            core.shutdown().await.unwrap();
        });
        let _ = std::fs::remove_dir_all(path);
        done.send(()).unwrap();
    });
    result.recv_timeout(Duration::from_secs(10)).unwrap();
    worker.join().unwrap();
}

#[tokio::test]
async fn clearing_all_history_discards_hot_messages_and_keeps_ingesting() {
    timeout(Duration::from_secs(15), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (send_next, wait_for_clear) = tokio::sync::oneshot::channel();
        let (disconnected, finish_broker) = tokio::sync::oneshot::channel();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            stream.write_all(b"\x30\x06\x00\x01told").await.unwrap();
            wait_for_clear.await.unwrap();
            stream.write_all(b"\x30\x06\x00\x01tnew").await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
            finish_broker.await.unwrap();
        });
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        let profile = profile(port);
        let id = profile.id;
        let observer = core.for_window();
        core.upsert_profile_with_password(profile, None)
            .await
            .unwrap();
        core.connect(id).await.unwrap();
        let wait_for_message = || async {
            loop {
                let snapshot = observer
                    .snapshot(Some(id), None, String::new())
                    .await
                    .unwrap();
                if let Some(message) = snapshot.messages.first() {
                    return (message.id, snapshot.hot_bytes);
                }
                sleep(Duration::from_millis(20)).await;
            }
        };
        let (old, hot_bytes) = wait_for_message().await;
        assert_eq!(hot_bytes, 3);
        let generation = core.clear_all_history().await.unwrap();
        let cleared = observer
            .snapshot(Some(id), None, String::new())
            .await
            .unwrap();
        assert_eq!(cleared.history_generation, generation);
        assert!(cleared.messages.is_empty() && cleared.topics.is_empty());
        assert_eq!(cleared.hot_bytes, 0);
        assert!(
            cleared
                .connections
                .iter()
                .any(|c| c.id == id && c.state == ConnectionState::Connected)
        );
        send_next.send(()).unwrap();
        let (new, _) = wait_for_message().await;
        assert_ne!(old, new);
        assert_eq!(
            core.payload(new).await.unwrap(),
            PayloadLookup::Present(Bytes::from_static(b"new"))
        );
        assert_eq!(core.payload(old).await.unwrap(), PayloadLookup::Unknown);
        let result = core.disconnect(id).await;
        disconnected.send(()).unwrap();
        broker.await.unwrap();
        result.unwrap();
        drop(observer);
        core.shutdown().await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        assert_eq!(
            reopened.payload(new).await.unwrap(),
            PayloadLookup::Present(Bytes::from_static(b"new"))
        );
        assert_eq!(reopened.payload(old).await.unwrap(), PayloadLookup::Unknown);
        reopened.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn small_hot_budget_archives_messages_without_truncating() {
    timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap(); packet(&mut stream).await;
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            for i in 0..3u8 {
                // Broker sends exactly one message at a time and waits for its
                // manual ACK, so the test exercises accepted storage in order.
                stream.write_all(&[0x32, 9, 0, 1, b't', 0, i + 1, i, 0, 255, i]).await.unwrap();
                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x40); assert_eq!(&data[..2], &[0, i + 1]);
            }
        });
        let path = temp_path(); let core = CoreHandle::open(path.clone()).unwrap();
        let settings = app_core::config::AppSettings { hot_bytes: 8, max_payload_bytes: 4, metadata_count: 10, archive_bytes: 1024 * 1024, read_cache_bytes: 8, ..Default::default() };
        core.set_settings(settings).await.unwrap();
        let p = profile(port); let id = p.id;
        core.upsert_profile_with_password(p, None).await.unwrap(); core.connect(id).await.unwrap();
        timeout(Duration::from_secs(10), broker).await.unwrap().unwrap();
        let snapshot = core.snapshot(Some(id), None, String::new()).await.unwrap();
        assert_eq!(snapshot.messages.len(), 3);
        assert!(snapshot.hot_bytes <= 8);
        for message in &snapshot.messages {
            assert!(matches!(core.payload(message.id).await.unwrap(), PayloadLookup::Present(ref b) if b.len() == 4 && b[1] == 0 && b[2] == 255 && b[0] == b[3]));
        }
        assert!(snapshot.messages.iter().any(|m| m.payload_state == domain::PayloadState::Archived));
        for (format, filename) in [(app_core::ExportFormat::Jsonl, "messages.jsonl"), (app_core::ExportFormat::Csv, "messages.csv")] {
            let destination = path.join(filename);
            let stats = core.export_messages(id, None, destination.clone(), format).await.unwrap();
            assert_eq!(stats.messages, 3);
            let content = std::fs::read_to_string(&destination).unwrap();
            assert_eq!(stats.bytes as usize, content.len());
            assert!(content.contains("AAD/AA=="));
            assert!(content.contains("AQD/AQ=="));
            assert!(content.contains("AgD/Ag=="));
            assert!(core.export_messages(id, None, destination.clone(), format).await.is_err());
            assert_eq!(std::fs::read_to_string(destination).unwrap(), content);
        }
        core.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_size_payload_can_displace_more_than_one_archive_batch() {
    timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let profile = profile(listener.local_addr().unwrap().port());
        let connection = profile.id;
        let (ack, acknowledged) = tokio::sync::oneshot::channel();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            let mut frames = Vec::new();
            for seq in 0..501u16 {
                frames.extend_from_slice(&[0x30, 5, 0, 1, b't']);
                frames.extend_from_slice(&seq.to_be_bytes());
            }
            // The 2,048-byte QoS 1 publish needs all 501 small records to
            // leave hot storage. One archive transaction holds at most 500.
            frames.extend_from_slice(&[0x32, 0x85, 0x10, 0, 1, b't', 0, 7]);
            frames.resize(frames.len() + 2048, 0xa5);
            stream.write_all(&frames).await.unwrap();
            assert_eq!(packet(&mut stream).await, (0x40, vec![0, 7]));
            ack.send(()).unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        core.set_settings(app_core::AppSettings {
            hot_bytes: 2048,
            max_payload_bytes: 2048,
            ..Default::default()
        })
        .await
        .unwrap();
        core.upsert_profile_with_password(profile, None)
            .await
            .unwrap();
        core.connect(connection).await.unwrap();
        acknowledged.await.unwrap();
        core.disconnect(connection).await.unwrap();
        broker.await.unwrap();
        core.shutdown().await.unwrap();
        {
            let db = rusqlite::Connection::open(path.join("history.sqlite")).unwrap();
            let mut query = db
                .prepare("SELECT payload FROM archived_messages ORDER BY rowid")
                .unwrap();
            let mut saved = query.query_map([], |row| row.get::<_, Vec<u8>>(0)).unwrap();
            for seq in 0..501u16 {
                assert_eq!(saved.next().unwrap().unwrap(), seq.to_be_bytes());
            }
            assert_eq!(saved.next().unwrap().unwrap(), vec![0xa5; 2048]);
            assert!(saved.next().is_none());
        }
        std::fs::remove_dir_all(path).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_metadata_cache_reclaims_committed_entries_before_flushing() {
    timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (first_done, first_acked) = tokio::sync::oneshot::channel();
        let (send_next, wait_for_flush) = tokio::sync::oneshot::channel();
        let (last_done, last_acked) = tokio::sync::oneshot::channel();
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        let p = profile(listener.local_addr().unwrap().port());
        let connection = p.id;
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            async fn send(stream: &mut TcpStream, seq: u8) {
                stream
                    .write_all(&[0x32, 6, 0, 1, b't', 0, seq, seq])
                    .await
                    .unwrap();
                assert_eq!(packet(stream).await, (0x40, vec![0, seq]));
            }
            send(&mut stream, 1).await;
            send(&mut stream, 2).await;
            first_done.send(()).unwrap();
            wait_for_flush.await.unwrap();
            send(&mut stream, 3).await;
            send(&mut stream, 4).await;
            last_done.send(()).unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });
        core.set_settings(app_core::AppSettings {
            metadata_count: 3,
            ..Default::default()
        })
        .await
        .unwrap();
        core.upsert_profile_with_password(p, None).await.unwrap();
        core.connect(connection).await.unwrap();
        first_acked.await.unwrap();
        core.flush().await.unwrap();
        send_next.send(()).unwrap();
        last_acked.await.unwrap();

        let topic = core.topic_id(connection, TopicName::new("t").unwrap()).await.unwrap();
        let snapshot = core.snapshot(Some(connection), Some(topic), String::new()).await.unwrap();
        assert_eq!(snapshot.archive_metrics.batches, 1, "the metadata limit must not force another SQLite transaction");
        assert_eq!(snapshot.archive_metrics.records, 2);
        assert_eq!(snapshot.hot_bytes, 2);
        let ids: Vec<_> = snapshot.messages.iter().map(|meta| meta.id).collect();
        assert_eq!(ids.len(), 4);
        core.flush().await.unwrap();
        core.disconnect(connection).await.unwrap();
        broker.await.unwrap();
        core.shutdown().await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        for (id, value) in ids.into_iter().zip([4, 3, 2, 1]) {
            assert!(matches!(reopened.payload(id).await.unwrap(), PayloadLookup::Present(bytes) if bytes.as_ref() == [value]));
        }
        reopened.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_archive_write_refusal_keeps_pending_history_until_retry() {
    timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (accepted, ready) = tokio::sync::oneshot::channel();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut stream).await.0, 0x10);
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            for seq in 1..=3 {
                stream
                    .write_all(&[0x32, 9, 0, 1, b't', 0, seq, seq, 0, 255, seq])
                    .await
                    .unwrap();
                assert_eq!(packet(&mut stream).await, (0x40, vec![0, seq]));
            }
            accepted.send(()).unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });

        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        core.set_settings(app_core::AppSettings {
            hot_bytes: 12,
            max_payload_bytes: 4,
            ..Default::default()
        })
        .await
        .unwrap();
        let other = profile(port);
        core.upsert_profile_with_password(other.clone(), None).await.unwrap();
        let unrelated = domain::MessageId::new();
        let mut archive = archive_sqlite::repository::Repository::open(path.join("history.sqlite")).unwrap();
        archive.append_batch(&[archive_sqlite::repository::ArchiveRecord {
            topic: TopicName::new("unrelated").unwrap(),
            meta: domain::MessageMeta {
                id: unrelated,
                connection_id: other.id,
                topic_id: domain::TopicId(1),
                received_at: std::time::SystemTime::UNIX_EPOCH,
                qos: QoS::AtMostOnce,
                retain: false,
                duplicate: false,
                payload_len: 4,
                properties: None,
                payload_state: domain::PayloadState::Hot,
            },
            payload: Bytes::from_static(b"keep"),
        }]).unwrap();
        drop(archive);
        {
            let db = rusqlite::Connection::open(path.join("history.sqlite")).unwrap();
            db.execute_batch("CREATE TRIGGER refuse_live_write BEFORE INSERT ON archived_messages BEGIN SELECT RAISE(ABORT, 'test refusal'); END;").unwrap();
        }
        let active = profile(port);
        core.upsert_profile_with_password(active.clone(), None).await.unwrap();
        core.connect(active.id).await.unwrap();
        ready.await.unwrap();
        let snapshot = core.workspace_snapshot_at(Some(active.id), None, String::new(), 0).await.unwrap();
        assert!(snapshot.degraded);
        assert_eq!(snapshot.archive_metrics.failed_batches, 1);
        assert_eq!(snapshot.archive_metrics.records, 0);
        let topic = snapshot.topics.iter().find(|r| r.name == "t").unwrap().id;
        let page = core.history(active.id, topic, None, 2).await.unwrap();
        let older = core.history(active.id, topic, page.next, 2).await.unwrap();
        assert_eq!(page.messages.len(), 2);
        assert_eq!(older.messages.len(), 1);
        assert!(older.next.is_none());
        let ids: Vec<_> = page.messages.into_iter().chain(older.messages).map(|m| m.id).collect();
        // A failed close must leave the same worker alive for a second attempt.
        let (progress, updates) = tokio::sync::watch::channel(None);
        let error = core.shutdown_with_progress(progress).await.unwrap_err();
        assert!(matches!(error, app_core::CoreError::ArchiveWrite {
            sqlite_code: rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER,
            pending: 3,
            ..
        }));
        assert_eq!(*updates.borrow(), Some(ShutdownProgress { saved: 0, total: 3 }));
        assert!(!error.to_string().contains("test refusal"));
        for (id, seq) in ids.iter().zip([3, 2, 1]) {
            assert!(matches!(core.payload(*id).await.unwrap(), PayloadLookup::Present(b) if b.as_ref() == [seq, 0, 255, seq]));
        }
        {
            let db = rusqlite::Connection::open(path.join("history.sqlite")).unwrap();
            assert_eq!(db.query_row("SELECT count(*) FROM archived_messages", [], |r| r.get::<_, u32>(0)).unwrap(), 1);
            db.execute_batch("DROP TRIGGER refuse_live_write;").unwrap();
        }
        let (progress, updates) = tokio::sync::watch::channel(None);
        core.shutdown_with_progress(progress).await.unwrap();
        assert_eq!(*updates.borrow(), Some(ShutdownProgress { saved: 3, total: 3 }));
        broker.await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        assert_eq!(reopened.profiles().await.unwrap().len(), 2);
        let topic = reopened.topic_id(active.id, TopicName::new("t").unwrap()).await.unwrap();
        assert_eq!(reopened.history(active.id, topic, None, 4).await.unwrap().messages.len(), 3);
        for (id, seq) in ids.into_iter().zip([3, 2, 1]) {
            assert!(matches!(reopened.payload(id).await.unwrap(), PayloadLookup::Present(b) if b.as_ref() == [seq, 0, 255, seq]));
        }
        assert_eq!(reopened.payload(unrelated).await.unwrap(), PayloadLookup::Present(Bytes::from_static(b"keep")));
        reopened.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_cursor_stays_stable_during_new_arrivals() {
    timeout(Duration::from_secs(30), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (advance, advance_rx) = tokio::sync::oneshot::channel::<()>();
        let (first_done, first_rx) = tokio::sync::oneshot::channel::<()>();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            for i in 0..205u16 {
                let id = (i + 1).to_be_bytes();
                let value = i.to_be_bytes();
                stream
                    .write_all(&[
                        0x32, 9, 0, 1, b't', id[0], id[1], value[0], value[1], 0, 255,
                    ])
                    .await
                    .unwrap();
                let (header, ack) = packet(&mut stream).await;
                assert_eq!(header, 0x40);
                assert_eq!(&ack[..2], &id);
            }
            first_done.send(()).unwrap();
            advance_rx.await.unwrap();
            stream
                .write_all(&[0x32, 9, 0, 1, b't', 0, 206, 0, 205, 0, 255])
                .await
                .unwrap();
            let (header, ack) = packet(&mut stream).await;
            assert_eq!(header, 0x40);
            assert_eq!(&ack[..2], &[0, 206]);
        });
        let path = temp_path();
        let core = CoreHandle::open(path.clone()).unwrap();
        core.set_settings(app_core::config::AppSettings {
            hot_bytes: 32,
            max_payload_bytes: 4,
            metadata_count: 1000,
            archive_bytes: 2 * 1024 * 1024,
            read_cache_bytes: 8,
            ..Default::default()
        })
        .await
        .unwrap();
        let p = profile(port);
        let id = p.id;
        core.upsert_profile_with_password(p, None).await.unwrap();
        core.connect(id).await.unwrap();
        first_rx.await.unwrap();
        let snapshot = core.snapshot(Some(id), None, String::new()).await.unwrap();
        let topic = snapshot.topics.iter().find(|t| t.name == "t").unwrap();
        assert_eq!(topic.count, 205);
        let page1 = core.history(id, topic.id, None, 200).await.unwrap();
        assert_eq!(page1.messages.len(), 200);
        let cursor = page1.next.expect("older history must have a cursor");
        advance.send(()).unwrap();
        broker.await.unwrap();
        let page2 = core.history(id, topic.id, Some(cursor), 200).await.unwrap();
        assert_eq!(page2.messages.len(), 5);
        assert!(page2.next.is_none());
        let unique: std::collections::HashSet<_> = page1
            .messages
            .iter()
            .chain(&page2.messages)
            .map(|m| m.id)
            .collect();
        assert_eq!(unique.len(), 205);
        let newest = core.history(id, topic.id, None, 200).await.unwrap();
        assert_eq!(newest.messages.len(), 200);
        assert!(newest.messages.iter().any(|m| !unique.contains(&m.id)));
        assert!(
            core.snapshot(Some(id), None, String::new())
                .await
                .unwrap()
                .hot_bytes
                <= 32
        );
        core.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_archive_quota_does_not_prune_history_or_block_shutdown() {
    timeout(Duration::from_secs(30), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (first_tx, first_rx) = tokio::sync::oneshot::channel::<()>();
        let (advance_tx, advance_rx) = tokio::sync::oneshot::channel::<()>();
        let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel::<()>();
        let broker = tokio::spawn(async move {
            let mut first_tx = Some(first_tx);
            let mut advance_rx = Some(advance_rx);
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            for i in 0..160u16 {
                let id = (i + 1).to_be_bytes();
                // Remaining length 1029 = topic prefix + packet ID + 1 KiB.
                let mut frame = vec![0x32, 0x85, 0x08, 0, 1, b't', id[0], id[1]];
                frame.extend(std::iter::repeat_n((i % 251) as u8, 1024));
                stream.write_all(&frame).await.unwrap();
                let (header, ack) = packet(&mut stream).await;
                assert_eq!((header, ack.as_slice()), (0x40, id.as_slice()));
                if i == 0 {
                    first_tx.take().unwrap().send(()).unwrap();
                    advance_rx.take().unwrap().await.unwrap();
                }
            }
            accepted_tx.send(()).unwrap();
            assert_eq!(packet(&mut stream).await.0, 0xe0);
        });
        let path = temp_path();
        std::fs::create_dir(&path).unwrap();
        const OLD_QUOTA: u64 = 128 * 1024;
        app_core::config::ConfigStore::open(path.join("config.sqlite"))
            .unwrap()
            .set_settings(&app_core::AppSettings {
                hot_bytes: 2048,
                max_payload_bytes: 1024,
                metadata_count: 500,
                archive_bytes: OLD_QUOTA,
                read_cache_bytes: 1024,
                ..Default::default()
            })
            .unwrap();
        let core = CoreHandle::open(path.clone()).unwrap();
        let p = profile(port);
        let id = p.id;
        core.upsert_profile_with_password(p, None).await.unwrap();
        let other = profile(port);
        core.upsert_profile_with_password(other.clone(), None)
            .await
            .unwrap();
        let unrelated = domain::MessageId::new();
        let mut archive =
            archive_sqlite::repository::Repository::open(path.join("history.sqlite")).unwrap();
        archive
            .append_batch(&[archive_sqlite::repository::ArchiveRecord {
                topic: TopicName::new("unrelated").unwrap(),
                meta: domain::MessageMeta {
                    id: unrelated,
                    connection_id: other.id,
                    topic_id: domain::TopicId(1),
                    received_at: std::time::SystemTime::UNIX_EPOCH,
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: 4,
                    properties: None,
                    payload_state: domain::PayloadState::Hot,
                },
                payload: Bytes::from_static(b"keep"),
            }])
            .unwrap();
        drop(archive);
        core.connect(id).await.unwrap();
        first_rx.await.unwrap();
        let initial = core.snapshot(Some(id), None, String::new()).await.unwrap();
        let oldest = initial.messages.first().expect("first accepted message").id;
        core.flush().await.unwrap();
        advance_tx.send(()).unwrap();
        accepted_rx.await.unwrap();
        let snapshot = core.snapshot(Some(id), None, String::new()).await.unwrap();
        assert!(!snapshot.degraded);
        assert_eq!(snapshot.archive_metrics.failed_batches, 0);
        assert!(snapshot.archive_bytes > OLD_QUOTA);
        let latest = snapshot.messages[0].id;
        core.shutdown().await.unwrap();
        broker.await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        assert_eq!(reopened.settings().await.unwrap().archive_bytes, OLD_QUOTA);
        assert_eq!(reopened.profiles().await.unwrap().len(), 2);
        let topic = reopened
            .topic_id(id, TopicName::new("t").unwrap())
            .await
            .unwrap();
        let history = reopened.history(id, topic, None, 200).await.unwrap();
        assert_eq!(history.messages.len(), 160);
        for (message, value) in [(oldest, 0), (latest, 159)] {
            assert_eq!(
                reopened.payload(message).await.unwrap(),
                PayloadLookup::Present(Bytes::from(vec![value; 1024]))
            );
        }
        assert_eq!(
            reopened.payload(unrelated).await.unwrap(),
            PayloadLookup::Present(Bytes::from_static(b"keep"))
        );
        reopened.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(path);
    })
    .await
    .unwrap();
}

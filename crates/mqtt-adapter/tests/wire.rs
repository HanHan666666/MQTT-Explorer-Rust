use bytes::Bytes;
use mqtt_adapter::{Event, Options, Protocol, QoS, Transport, build};
use std::{num::NonZeroUsize, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};

async fn packet(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let header = stream.read_u8().await.unwrap();
    let mut length = 0usize;
    let mut multiplier = 1usize;
    loop {
        let byte = stream.read_u8().await.unwrap();
        length += usize::from(byte & 127) * multiplier;
        if byte & 128 == 0 {
            break;
        }
        multiplier *= 128;
        assert!(multiplier <= 128 * 128 * 128);
    }
    let mut data = vec![0; length];
    stream.read_exact(&mut data).await.unwrap();
    (header, data)
}

async fn exercise(protocol: Protocol) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let v5 = protocol == Protocol::V5;
    let (sent, mut received) = mpsc::channel::<()>(1);
    let broker = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (header, data) = packet(&mut stream).await;
        assert_eq!(header, 0x10);
        assert_eq!(data[6], if v5 { 5 } else { 4 });
        stream
            .write_all(if v5 {
                &[0x20, 3, 0, 0, 0][..]
            } else {
                &[0x20, 2, 0, 0][..]
            })
            .await
            .unwrap();
        let (mut saw_subscribe, mut saw_publish) = (false, false);
        for _ in 0..2 {
            let (header, data) = packet(&mut stream).await;
            match header >> 4 {
                8 => {
                    assert!(!saw_subscribe);
                    saw_subscribe = true;
                    let mut suback = vec![0x90, if v5 { 4 } else { 3 }, data[0], data[1]];
                    if v5 {
                        suback.push(0);
                    }
                    suback.push(1);
                    stream.write_all(&suback).await.unwrap();
                }
                3 => {
                    assert!(!saw_publish);
                    saw_publish = true;
                    let topic_len = usize::from(u16::from_be_bytes([data[0], data[1]]));
                    let pk = 2 + topic_len;
                    stream
                        .write_all(&[0x40, 2, data[pk], data[pk + 1]])
                        .await
                        .unwrap();
                }
                _ => panic!("unexpected packet header {header:#x}"),
            }
        }
        assert!(saw_subscribe && saw_publish);
        let mut incoming = vec![0x32, if v5 { 9 } else { 8 }, 0, 1, b't', 0, 42];
        if v5 {
            incoming.push(0);
        }
        incoming.extend_from_slice(b"abc");
        stream.write_all(&incoming).await.unwrap();
        // Manual acknowledgement must not be emitted before the caller approves it.
        assert!(
            timeout(Duration::from_millis(150), stream.read_u8())
                .await
                .is_err()
        );
        sent.send(()).await.unwrap();
        let (header, data) = packet(&mut stream).await;
        assert_eq!(header, 0x40);
        assert_eq!(&data[..2], &[0, 42]);
    });

    let (client, mut driver) = build(Options {
        protocol,
        client_id: "spike".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        credentials: None,
        proxy: None,
        keep_alive_seconds: 30,
        capacity: NonZeroUsize::new(4).unwrap(),
        max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
        manual_ack: true,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    })
    .unwrap();
    let (events, mut incoming) = mpsc::channel(16);
    let poller = tokio::spawn(async move {
        loop {
            match driver.poll().await {
                Ok(Event::Publish(p)) => {
                    if events.try_send(p).is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });
    client.subscribe("t", QoS::AtLeastOnce).await.unwrap();
    client
        .publish("t", Bytes::from_static(b"out"), QoS::AtLeastOnce, false)
        .await
        .unwrap();
    let received_publish = timeout(Duration::from_secs(5), incoming.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&received_publish.topic[..], b"t");
    assert_eq!(&received_publish.payload[..], b"abc");
    timeout(Duration::from_secs(5), received.recv())
        .await
        .unwrap()
        .unwrap();
    client
        .acknowledge(received_publish.acknowledgement.unwrap())
        .await
        .unwrap();
    timeout(Duration::from_secs(5), broker)
        .await
        .unwrap()
        .unwrap();
    poller.abort();
}

#[tokio::test]
async fn mqtt311_subscribe_publish_and_manual_ack() {
    timeout(Duration::from_secs(10), exercise(Protocol::V311))
        .await
        .unwrap();
}

#[tokio::test]
async fn mqtt5_subscribe_publish_and_manual_ack() {
    timeout(Duration::from_secs(10), exercise(Protocol::V5))
        .await
        .unwrap();
}

#[tokio::test]
async fn mqtt5_properties_round_trip_on_wire() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done, finished) = tokio::sync::oneshot::channel::<()>();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 3, 0, 0, 0]).await.unwrap();
            let (header, data) = packet(&mut stream).await;
            assert_eq!(header, 0x30);
            // Topic 't', property length 9, Content Type = "json".
            assert_eq!(
                &data[..],
                &[0, 1, b't', 7, 3, 0, 4, b'j', b's', b'o', b'n', b'x']
            );
            stream
                .write_all(&[
                    0x30, 12, 0, 1, b't', 7, 3, 0, 4, b'j', b's', b'o', b'n', b'y',
                ])
                .await
                .unwrap();
            let _ = finished.await;
        });
        let (client, mut driver) = build(Options {
            protocol: Protocol::V5,
            client_id: "properties".into(),
            transport: Transport::Tcp {
                host: "127.0.0.1".into(),
                port,
            },
            credentials: None,
            proxy: None,
            keep_alive_seconds: 30,
            capacity: NonZeroUsize::new(2).unwrap(),
            max_packet_bytes: NonZeroUsize::new(1024).unwrap(),
            manual_ack: true,
            clean_start: true,
            session_expiry_seconds: None,
            will: None,
        })
        .unwrap();
        let (tx, mut rx) = mpsc::channel(1);
        let poller = tokio::spawn(async move {
            loop {
                match driver.poll().await {
                    Ok(Event::Publish(p)) => {
                        let _ = tx.try_send(p);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
        let props = domain::PublishProperties {
            content_type: Some("json".into()),
            ..Default::default()
        };
        client
            .publish_with_properties(
                "t",
                Bytes::from_static(b"x"),
                QoS::AtMostOnce,
                false,
                Some(props),
            )
            .await
            .unwrap();
        let publish = rx.recv().await.unwrap();
        assert_eq!(
            publish.properties.unwrap().content_type.as_deref(),
            Some("json")
        );
        assert_eq!(&publish.payload[..], b"y");
        done.send(()).unwrap();
        broker.await.unwrap();
        poller.abort();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn qos2_manual_ack_delays_pubrec_until_application_approval() {
    timeout(Duration::from_secs(10), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (ready, mut ready_rx) = mpsc::channel(1);
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                packet(&mut stream).await;
                let v5 = protocol == Protocol::V5;
                stream
                    .write_all(if v5 {
                        &[0x20, 3, 0, 0, 0][..]
                    } else {
                        &[0x20, 2, 0, 0][..]
                    })
                    .await
                    .unwrap();
                let mut publish = vec![0x34, if v5 { 7 } else { 6 }, 0, 1, b't', 0, 42];
                if v5 {
                    publish.push(0);
                }
                publish.push(b'x');
                stream.write_all(&publish).await.unwrap();
                // Hold application approval until absence of early PUBREC is observed.
                assert!(
                    timeout(Duration::from_millis(150), stream.read_u8())
                        .await
                        .is_err()
                );
                ready.send(()).await.unwrap();
                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x50);
                assert_eq!(&data[..2], &[0, 42]);
                stream.write_all(&[0x62, 2, 0, 42]).await.unwrap();
                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x70);
                assert_eq!(&data[..2], &[0, 42]);
            });
            let (client, mut driver) = build(Options {
                protocol,
                client_id: "manual-qos2".into(),
                transport: Transport::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                credentials: None,
                proxy: None,
                keep_alive_seconds: 30,
                capacity: NonZeroUsize::new(2).unwrap(),
                max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
                manual_ack: true,
                clean_start: true,
                session_expiry_seconds: None,
                will: None,
            })
            .unwrap();
            let (events, mut rx) = mpsc::channel(1);
            let poller = tokio::spawn(async move {
                loop {
                    match driver.poll().await {
                        Ok(Event::Publish(p)) => {
                            if events.try_send(p).is_err() {
                                break;
                            }
                        }
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            });
            let message = rx.recv().await.unwrap();
            assert_eq!(message.qos, QoS::ExactlyOnce);
            ready_rx.recv().await.unwrap();
            client
                .acknowledge(message.acknowledgement.unwrap())
                .await
                .unwrap();
            broker.await.unwrap();
            poller.abort();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn bounded_request_queue_waits_until_driver_polls() {
    timeout(Duration::from_secs(10), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                stream
                    .write_all(if protocol == Protocol::V5 {
                        &[0x20, 3, 0, 0, 0][..]
                    } else {
                        &[0x20, 2, 0, 0][..]
                    })
                    .await
                    .unwrap();
                // Keep the connection open until the poller has drained the queue.
                let _ = packet(&mut stream).await;
            });
            let (client, mut driver) = build(Options {
                protocol,
                client_id: "queue-spike".into(),
                transport: Transport::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                credentials: None,
                proxy: None,
                keep_alive_seconds: 30,
                capacity: NonZeroUsize::new(1).unwrap(),
                max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
                manual_ack: true,
                clean_start: true,
                session_expiry_seconds: None,
                will: None,
            })
            .unwrap();
            // With the driver paused, one request occupies the only slot.
            client.subscribe("first", QoS::AtMostOnce).await.unwrap();
            let sender = client.clone();
            let mut waiting =
                tokio::spawn(async move { sender.subscribe("second", QoS::AtMostOnce).await });
            assert!(
                timeout(Duration::from_millis(100), &mut waiting)
                    .await
                    .is_err()
            );
            let poller = tokio::spawn(async move { while driver.poll().await.is_ok() {} });
            timeout(Duration::from_secs(3), waiting)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            broker.await.unwrap();
            poller.abort();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejects_acknowledgement_from_another_session() {
    timeout(Duration::from_secs(10), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                let v5 = protocol == Protocol::V5;
                stream
                    .write_all(if v5 {
                        &[0x20, 3, 0, 0, 0][..]
                    } else {
                        &[0x20, 2, 0, 0][..]
                    })
                    .await
                    .unwrap();
                let mut data = vec![0x32, if v5 { 7 } else { 6 }, 0, 1, b't', 0, 12];
                if v5 {
                    data.push(0);
                }
                data.push(b'x');
                stream.write_all(&data).await.unwrap();
                assert!(
                    timeout(Duration::from_millis(150), stream.read_u8())
                        .await
                        .is_err()
                );
            });
            let opts = || Options {
                protocol,
                client_id: "ack-test".into(),
                transport: Transport::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                credentials: None,
                proxy: None,
                keep_alive_seconds: 30,
                capacity: NonZeroUsize::new(4).unwrap(),
                max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
                manual_ack: true,
                clean_start: true,
                session_expiry_seconds: None,
                will: None,
            };
            let (_client, mut driver) = build(opts()).unwrap();
            let (other, _other_driver) = build(opts()).unwrap();
            let ack = loop {
                if let Event::Publish(p) = driver.poll().await.unwrap() {
                    break p.acknowledgement.unwrap();
                }
            };
            assert!(matches!(
                other.acknowledge(ack).await,
                Err(mqtt_adapter::Error::WrongSession)
            ));
            broker.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn packet_limit_rejects_outbound_overhead() {
    for protocol in [Protocol::V311, Protocol::V5] {
        let (client, _driver) = build(Options {
            protocol,
            client_id: "size-test".into(),
            transport: Transport::Tcp {
                host: "127.0.0.1".into(),
                port: 1883,
            },
            credentials: None,
            proxy: None,
            keep_alive_seconds: 30,
            capacity: NonZeroUsize::new(2).unwrap(),
            max_packet_bytes: NonZeroUsize::new(12_000).unwrap(),
            manual_ack: false,
            clean_start: true,
            session_expiry_seconds: None,
            will: None,
        })
        .unwrap();
        assert!(matches!(
            client
                .publish(
                    "topic",
                    Bytes::from(vec![0; 12_000]),
                    QoS::AtMostOnce,
                    false
                )
                .await,
            Err(mqtt_adapter::Error::PacketTooLarge)
        ));
        client
            .publish(
                "topic",
                Bytes::from(vec![0; 11_000]),
                QoS::AtMostOnce,
                false,
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn receives_binary_payload_above_default_limit() {
    timeout(Duration::from_secs(10), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (done, finished) = tokio::sync::oneshot::channel::<()>();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                packet(&mut stream).await;
                let v5 = protocol == Protocol::V5;
                stream
                    .write_all(if v5 {
                        &[0x20, 3, 0, 0, 0][..]
                    } else {
                        &[0x20, 2, 0, 0][..]
                    })
                    .await
                    .unwrap();
                let len = 11_000 + 3 + usize::from(v5);
                let mut frame = vec![
                    0x30,
                    ((len % 128) as u8) | 0x80,
                    (len / 128) as u8,
                    0,
                    1,
                    b't',
                ];
                if v5 {
                    frame.push(0);
                }
                frame.extend((0..11_000).map(|i| (i % 256) as u8));
                stream.write_all(&frame).await.unwrap();
                let _ = finished.await;
            });
            let (_client, mut driver) = build(Options {
                protocol,
                client_id: "large".into(),
                transport: Transport::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                credentials: None,
                proxy: None,
                keep_alive_seconds: 30,
                capacity: NonZeroUsize::new(1).unwrap(),
                max_packet_bytes: NonZeroUsize::new(12_000).unwrap(),
                manual_ack: false,
                clean_start: true,
                session_expiry_seconds: None,
                will: None,
            })
            .unwrap();
            loop {
                if let Event::Publish(p) = driver.poll().await.unwrap() {
                    assert_eq!(p.payload.len(), 11_000);
                    assert!(
                        p.payload
                            .iter()
                            .enumerate()
                            .all(|(i, b)| *b == (i % 256) as u8)
                    );
                    done.send(()).unwrap();
                    break;
                }
            }
            broker.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn rejects_oversized_incoming_packet() {
    timeout(Duration::from_secs(10), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let (done, finished) = tokio::sync::oneshot::channel::<()>();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                packet(&mut stream).await;
                let v5 = protocol == Protocol::V5;
                stream
                    .write_all(if v5 {
                        &[0x20, 3, 0, 0, 0][..]
                    } else {
                        &[0x20, 2, 0, 0][..]
                    })
                    .await
                    .unwrap();
                // Advertise a 200-byte remaining length, exceeding the 100-byte
                // limit. The client can reject from the fixed header alone.
                stream.write_all(&[0x30, 0xc8, 0x01]).await.unwrap();
                let _ = finished.await;
            });
            let (_client, mut driver) = build(Options {
                protocol,
                client_id: "inbound-limit".into(),
                transport: Transport::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                credentials: None,
                proxy: None,
                keep_alive_seconds: 30,
                capacity: NonZeroUsize::new(1).unwrap(),
                max_packet_bytes: NonZeroUsize::new(100).unwrap(),
                manual_ack: false,
                clean_start: true,
                session_expiry_seconds: None,
                will: None,
            })
            .unwrap();
            loop {
                match driver.poll().await {
                    Err(mqtt_adapter::Error::Connection(_)) => break,
                    Ok(Event::Publish(_)) => panic!("oversized packet was delivered"),
                    Ok(_) => {}
                    Err(error) => panic!("unexpected error: {error}"),
                }
            }
            done.send(()).unwrap();
            broker.await.unwrap();
        }
    })
    .await
    .unwrap();
}

#[test]
fn constructs_transports_and_rejects_mismatched_websocket_schemes() {
    use mqtt_adapter::Tls;
    for protocol in [Protocol::V311, Protocol::V5] {
        let options = |transport| Options {
            protocol,
            client_id: "transport-spike".into(),
            transport,
            credentials: None,
            proxy: None,
            keep_alive_seconds: 0,
            capacity: NonZeroUsize::new(1).unwrap(),
            max_packet_bytes: NonZeroUsize::new(17 * 1024 * 1024).unwrap(),
            manual_ack: false,
            clean_start: true,
            session_expiry_seconds: None,
            will: None,
        };
        // Construction checks routing and URL types only. Placeholder PEM is
        // not evidence of a TLS handshake or certificate validation.
        let tls = Tls::Custom {
            ca_pem: b"placeholder".to_vec(),
            client_identity_pem: None,
        };
        assert!(
            build(options(Transport::Tls {
                host: "localhost".into(),
                port: 8883,
                tls: tls.clone()
            }))
            .is_ok()
        );
        assert!(
            build(options(Transport::WebSocket {
                url: "ws://localhost:8080/mqtt".into()
            }))
            .is_ok()
        );
        assert!(
            build(options(Transport::SecureWebSocket {
                url: "wss://localhost:8081/mqtt".into(),
                tls: tls.clone()
            }))
            .is_ok()
        );
        assert!(
            build(options(Transport::WebSocket {
                url: "wss://localhost/mqtt".into()
            }))
            .is_err()
        );
        assert!(
            build(options(Transport::SecureWebSocket {
                url: "ws://localhost/mqtt".into(),
                tls
            }))
            .is_err()
        );
    }
}

#[tokio::test]
async fn last_will_is_encoded_in_connect_for_both_protocols() {
    timeout(Duration::from_secs(10), async {
        for protocol in [Protocol::V311, Protocol::V5] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            let broker = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x10);
                assert_eq!(data[6], if protocol == Protocol::V5 { 5 } else { 4 });
                assert_eq!(data[7] & 0x3c, 0x2c); // Will, QoS 1, retained.
                let mut expected = vec![];
                if protocol == Protocol::V5 {
                    expected.push(0);
                } // Will properties.
                expected.extend_from_slice(&[
                    0, 6, b's', b't', b'a', b't', b'u', b's', 0, 3, b'b', b'y', b'e',
                ]);
                assert!(data.ends_with(&expected));
            });
            let (_client, mut driver) = build(Options {
                protocol,
                client_id: "will-test".into(),
                transport: Transport::Tcp {
                    host: "127.0.0.1".into(),
                    port,
                },
                credentials: None,
                proxy: None,
                keep_alive_seconds: 30,
                capacity: NonZeroUsize::new(2).unwrap(),
                max_packet_bytes: NonZeroUsize::new(4096).unwrap(),
                manual_ack: false,
                clean_start: true,
                session_expiry_seconds: None,
                will: Some(mqtt_adapter::Will {
                    topic: "status".into(),
                    payload: Bytes::from_static(b"bye"),
                    qos: QoS::AtLeastOnce,
                    retain: true,
                }),
            })
            .unwrap();
            let poller = tokio::spawn(async move {
                let _ = driver.poll().await;
            });
            broker.await.unwrap();
            poller.abort();
        }
    })
    .await
    .unwrap();
}

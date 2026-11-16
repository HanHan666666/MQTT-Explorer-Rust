use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, Subscription, TopicFilter, Transport,
};
use session_manager::{Limits, SecretConnectOptions, SessionManager, State};
use std::{num::NonZeroUsize, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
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
        name: "test".into(),
        protocol: ProtocolVersion::V311,
        client_id: "session-test".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 30,
        clean_start: true,
        session_expiry_seconds: None,
    }
}
fn limits() -> Limits {
    Limits {
        commands: NonZeroUsize::new(4).unwrap(),
        messages: NonZeroUsize::new(1).unwrap(),
        payload_bytes: NonZeroUsize::new(16).unwrap(),
        max_subscriptions: NonZeroUsize::new(4).unwrap(),
        max_payload_bytes: NonZeroUsize::new(8).unwrap(),
        mqtt_requests: NonZeroUsize::new(4).unwrap(),
        max_packet_bytes: NonZeroUsize::new(1024).unwrap(),
        retry_initial: Duration::from_millis(20),
        retry_max: Duration::from_millis(100),
    }
}

#[tokio::test]
async fn reconnect_resubscribes_and_ack_waits_for_acceptance() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (first_done, mut first_rx) = tokio::sync::mpsc::channel(1);
        let broker = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                assert_eq!(packet(&mut stream).await.0, 0x10);
                stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
                let (header, data) = packet(&mut stream).await;
                assert_eq!(header, 0x82);
                stream
                    .write_all(&[0x90, 3, data[0], data[1], 1])
                    .await
                    .unwrap();
                if attempt == 0 {
                    stream
                        .write_all(&[0x32, 6, 0, 1, b't', 0, 7, b'x'])
                        .await
                        .unwrap();
                    assert!(
                        timeout(Duration::from_millis(150), stream.read_u8())
                            .await
                            .is_err()
                    );
                    first_done.send(()).await.unwrap();
                    let (header, data) = packet(&mut stream).await;
                    assert_eq!(header, 0x40);
                    assert_eq!(&data[..2], &[0, 7]);
                }
            }
        });
        let p = profile(port);
        let id = p.id;
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (handle, mut rx) = manager
            .start(
                p,
                SecretConnectOptions::default(),
                limits(),
                vec![Subscription {
                    filter: TopicFilter::new("t").unwrap(),
                    qos: QoS::AtLeastOnce,
                }],
            )
            .unwrap();
        let message = rx.recv().await.unwrap();
        assert_eq!(message.message.payload.as_ref(), b"x");
        first_rx.recv().await.unwrap();
        message.acknowledge().await.unwrap();
        broker.await.unwrap();
        manager.stop(id).await.unwrap();
        assert_eq!(handle.status.borrow().state, State::Stopped);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn payload_budget_overflow_is_visible_and_unacknowledged() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            // Payload exceeds the configured per-message bound; no PUBACK should be sent.
            stream
                .write_all(&[0x32, 14, 0, 1, b't', 0, 9, 0, 1, 2, 3, 4, 5, 6, 7, 8])
                .await
                .unwrap();
            let _ = timeout(Duration::from_secs(2), stream.read_u8()).await;
        });
        let p = profile(port);
        let id = p.id;
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (mut handle, mut rx) = manager
            .start(p, SecretConnectOptions::default(), limits(), vec![])
            .unwrap();
        loop {
            if handle.status.borrow().oversized > 0 {
                break;
            }
            handle.status.changed().await.unwrap();
        }
        assert!(rx.try_recv().is_err());
        assert_eq!(handle.status.borrow().unacknowledged_rejected, 1);
        manager.stop(id).await.unwrap();
        broker.await.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn mqtt5_properties_reach_session_consumer() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done, done_rx) = tokio::sync::oneshot::channel::<()>();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            packet(&mut stream).await;
            stream.write_all(&[0x20, 3, 0, 0, 0]).await.unwrap();
            stream
                .write_all(&[
                    0x30, 12, 0, 1, b't', 7, 3, 0, 4, b'j', b's', b'o', b'n', b'y',
                ])
                .await
                .unwrap();
            let _ = done_rx.await;
        });
        let mut p = profile(port);
        p.protocol = ProtocolVersion::V5;
        let id = p.id;
        let mut l = limits();
        l.payload_bytes = NonZeroUsize::new(1024).unwrap();
        let mut manager = SessionManager::new(NonZeroUsize::new(1).unwrap());
        let (handle, mut rx) = manager
            .start(p, SecretConnectOptions::default(), l, vec![])
            .unwrap();
        let msg = rx.recv().await.unwrap();
        assert_eq!(
            msg.message
                .properties
                .as_ref()
                .unwrap()
                .content_type
                .as_deref(),
            Some("json")
        );
        assert_eq!(msg.message.payload.as_ref(), b"y");
        assert_eq!(handle.status.borrow().received_messages, 1);
        assert_eq!(handle.status.borrow().received_bytes, 1);
        assert_eq!(handle.status.borrow().reconnects, 0);
        msg.acknowledge().await.unwrap();
        done.send(()).unwrap();
        broker.await.unwrap();
        manager.stop(id).await.unwrap();
    })
    .await
    .unwrap();
}

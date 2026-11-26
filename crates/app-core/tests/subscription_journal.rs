use app_core::{CoreError, CoreHandle};
use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, Subscription, TopicFilter, Transport,
};
use std::time::Duration;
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
        let byte = stream.read_u8().await.unwrap();
        length += usize::from(byte & 127) * multiplier;
        if byte & 128 == 0 {
            break;
        }
        multiplier *= 128;
        assert!(multiplier <= 128 * 128 * 128);
    }
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    (header, body)
}

async fn wait_for_journal(path: &std::path::Path, filter: &str) {
    timeout(Duration::from_secs(5), async {
        loop {
            let connection = rusqlite::Connection::open(path).unwrap();
            let json: Option<String> = connection
                .query_row(
                    "SELECT subscriptions FROM subscription_ownership",
                    [],
                    |row| row.get(0),
                )
                .ok();
            if let Some(json) = json {
                let entries: Vec<(String, QoS, bool)> = serde_json::from_str(&json).unwrap();
                if entries.len() == 1 && entries[0].0 == filter && entries[0].2 {
                    break;
                }
            }
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_filters_reconcile_after_persistent_session_reopen() {
    timeout(Duration::from_secs(20), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let broker = tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut first).await.0, 0x10);
            first.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            let (header, sub) = packet(&mut first).await;
            assert_eq!(header, 0x82);
            assert_eq!(&sub[4..sub.len() - 1], b"old/#");
            first
                .write_all(&[0x90, 3, sub[0], sub[1], 1])
                .await
                .unwrap();
            assert_eq!(packet(&mut first).await.0, 0xe0);

            let (mut second, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut second).await.0, 0x10);
            second.write_all(&[0x20, 2, 1, 0]).await.unwrap();
            let (header, unsub) = packet(&mut second).await;
            assert_eq!(header, 0xa2);
            assert_eq!(&unsub[4..], b"old/#");
            second
                .write_all(&[0xb0, 2, unsub[0], unsub[1]])
                .await
                .unwrap();
            let (header, sub) = packet(&mut second).await;
            assert_eq!(header, 0x82);
            assert_eq!(&sub[4..sub.len() - 1], b"new/#");
            second
                .write_all(&[0x90, 3, sub[0], sub[1], 1])
                .await
                .unwrap();
            assert_eq!(packet(&mut second).await.0, 0xe0);
        });
        let path = std::env::temp_dir().join(format!("mqtt-owned-{}", uuid::Uuid::new_v4()));
        let profile = ConnectionProfile {
            id: ConnectionId::new(),
            name: "persistent".into(),
            protocol: ProtocolVersion::V311,
            client_id: "persistent-fixture".into(),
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
            clean_start: false,
            session_expiry_seconds: None,
            will: None,
        };
        let sub = |filter| Subscription {
            filter: TopicFilter::new(filter).unwrap(),
            qos: QoS::AtLeastOnce,
        };
        let core = CoreHandle::open(path.clone()).unwrap();
        core.upsert_profile_with_password(profile.clone(), None)
            .await
            .unwrap();
        core.replace_subscriptions(profile.id, vec![sub("old/#")])
            .await
            .unwrap();
        core.connect(profile.id).await.unwrap();
        wait_for_journal(&path.join("config.sqlite"), "old/#").await;
        core.disconnect(profile.id).await.unwrap();
        core.replace_subscriptions(profile.id, vec![sub("new/#")])
            .await
            .unwrap();
        core.shutdown().await.unwrap();
        let reopened = CoreHandle::open(path.clone()).unwrap();
        reopened.connect(profile.id).await.unwrap();
        wait_for_journal(&path.join("config.sqlite"), "new/#").await;
        reopened.disconnect(profile.id).await.unwrap();
        broker.await.unwrap();
        reopened.shutdown().await.unwrap();
        std::fs::remove_dir_all(path).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_session_only_adds_desired_filters_and_does_not_block_publish() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let profile = ConnectionProfile {
            id: ConnectionId::new(),
            name: "resumed".into(),
            protocol: ProtocolVersion::V311,
            client_id: "unknown-fixture".into(),
            transport: Transport::Tcp {
                host: "127.0.0.1".into(),
                port: listener.local_addr().unwrap().port(),
            },
            username: None,
            password: None,
            proxy: None,
            keep_alive_seconds: 30,
            validate_certificate: true,
            inactive_tls: None,
            clean_start: false,
            session_expiry_seconds: None,
            will: None,
        };
        let id = profile.id;
        let path = std::env::temp_dir().join(format!("mqtt-unknown-{}", uuid::Uuid::new_v4()));
        let core = CoreHandle::open(path.clone()).unwrap();
        core.upsert_profile_with_password(profile, None)
            .await
            .unwrap();
        core.replace_subscriptions(
            id,
            vec![Subscription {
                filter: TopicFilter::new("desired/#").unwrap(),
                qos: QoS::AtLeastOnce,
            }],
        )
        .await
        .unwrap();
        core.connect(id).await.unwrap();
        let (mut socket, _) = listener.accept().await.unwrap();
        assert_eq!(packet(&mut socket).await.0, 0x10);
        socket.write_all(&[0x20, 2, 1, 0]).await.unwrap();
        let (header, sub) = packet(&mut socket).await;
        assert_eq!(header, 0x82);
        assert_eq!(&sub[4..sub.len() - 1], b"desired/#");

        // No SUBACK yet. Publishing must still progress, and an explicit filter
        // edit reports that it was saved locally without confirming a wire change.
        let busy = core
            .unsubscribe(id, TopicFilter::new("unknown/#").unwrap())
            .await;
        assert!(matches!(
            busy,
            Err(CoreError::FilterUpdate(
                session_manager::Error::SubscriptionSyncBusy
            ))
        ));
        core.publish(
            id,
            domain::TopicName::new("fixture/out").unwrap(),
            bytes::Bytes::from_static(b"ok"),
            QoS::AtMostOnce,
            false,
        )
        .await
        .unwrap();
        let (header, body) = packet(&mut socket).await;
        assert_eq!(header, 0x30);
        assert_eq!(&body[2..], b"fixture/outok");

        socket
            .write_all(&[0x90, 3, sub[0], sub[1], 1])
            .await
            .unwrap();
        wait_for_journal(&path.join("config.sqlite"), "desired/#").await;
        let (stopped, disconnect) = tokio::join!(core.disconnect(id), packet(&mut socket));
        assert_eq!(disconnect.0, 0xe0);
        stopped.unwrap();
        core.shutdown().await.unwrap();
        std::fs::remove_dir_all(path).unwrap();
    })
    .await
    .unwrap();
}

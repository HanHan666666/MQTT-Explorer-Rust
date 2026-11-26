use app_core::CoreHandle;
use domain::{ConnectionId, ConnectionProfile, CredentialReference, ProtocolVersion, Transport};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    time::timeout,
};

fn profile(port: u16, name: &str) -> ConnectionProfile {
    ConnectionProfile {
        id: ConnectionId::new(),
        name: name.into(),
        protocol: ProtocolVersion::V311,
        client_id: name.into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port,
        },
        username: Some("user".into()),
        password: Some(CredentialReference(format!("dummy-{name}"))),
        proxy: None,
        keep_alive_seconds: 30,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}

#[tokio::test]
async fn explicit_clear_survives_reopen_and_connects_anonymously() {
    timeout(Duration::from_secs(10), async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (connected, wait_connected) = tokio::sync::oneshot::channel();
        let broker = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), 0x10);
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
            assert_eq!(body[7] & 0xc0, 0, "CONNECT must omit both credential flags");
            assert_eq!(
                &body[10..],
                b"\0\x06target",
                "CONNECT must use the configured client ID"
            );
            stream.write_all(&[0x20, 2, 0, 0]).await.unwrap();
            connected.send(()).unwrap();
            assert_eq!(stream.read_u8().await.unwrap(), 0xe0);
        });
        let path = std::env::temp_dir().join(format!("mqtt-credentials-{}", uuid::Uuid::new_v4()));
        let core = CoreHandle::open(path.clone()).unwrap();
        let original = profile(port, "target");
        let unrelated = profile(port, "unrelated");
        core.upsert_profile_with_password(original.clone(), None)
            .await
            .unwrap();
        core.upsert_profile_with_password(unrelated.clone(), None)
            .await
            .unwrap();
        let mut edited = original.clone();
        edited.name = "renamed".into();
        let preserved = core
            .save_profile_edit(edited, None, Some(original), vec![], vec![])
            .await
            .unwrap();
        assert!(preserved.password.is_some());
        let mut anonymous = preserved.clone();
        anonymous.username = None;
        let cleared = core
            .save_profile_edit_with_password_clear(
                anonymous,
                None,
                Some(preserved),
                vec![],
                vec![],
                true,
            )
            .await
            .unwrap();
        assert!(cleared.password.is_none());
        core.shutdown().await.unwrap();

        let reopened = CoreHandle::open(path.clone()).unwrap();
        let profiles = reopened.profiles().await.unwrap();
        assert_eq!(profiles.iter().find(|p| p.id == cleared.id), Some(&cleared));
        assert_eq!(
            profiles.iter().find(|p| p.id == unrelated.id),
            Some(&unrelated)
        );
        reopened.connect(cleared.id).await.unwrap();
        wait_connected.await.unwrap();
        reopened.disconnect(cleared.id).await.unwrap();
        broker.await.unwrap();
        reopened.shutdown().await.unwrap();
        std::fs::remove_dir_all(path).unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn refused_clear_keeps_profiles_and_payloads_after_reopen() {
    use archive_sqlite::repository::{ArchiveRecord, Repository};
    use bytes::Bytes;
    use domain::{MessageId, MessageMeta, PayloadState, QoS, TopicId, TopicName};
    use std::time::SystemTime;

    let path = std::env::temp_dir().join(format!("mqtt-clear-refusal-{}", uuid::Uuid::new_v4()));
    let core = CoreHandle::open(path.clone()).unwrap();
    let target = profile(1883, "target");
    let other = profile(1883, "other");
    core.upsert_profile_with_password(target.clone(), None)
        .await
        .unwrap();
    core.upsert_profile_with_password(other.clone(), None)
        .await
        .unwrap();
    core.shutdown().await.unwrap();
    let records: Vec<_> = [&target, &other]
        .into_iter()
        .map(|profile| {
            let payload = Bytes::copy_from_slice(profile.name.as_bytes());
            ArchiveRecord {
                topic: TopicName::new("credential/test").unwrap(),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: profile.id,
                    topic_id: TopicId(1),
                    received_at: SystemTime::now(),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: payload.len() as u64,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
                payload,
            }
        })
        .collect();
    Repository::open(path.join("history.sqlite"))
        .unwrap()
        .append_batch(&records)
        .unwrap();
    rusqlite::Connection::open(path.join("config.sqlite")).unwrap().execute_batch(
        "CREATE TRIGGER refuse_clear BEFORE UPDATE ON profiles BEGIN SELECT RAISE(ABORT,'test refusal'); END;"
    ).unwrap();
    let core = CoreHandle::open(path.clone()).unwrap();
    let mut edited = target.clone();
    edited.username = None;
    assert!(
        core.save_profile_edit_with_password_clear(
            edited,
            None,
            Some(target.clone()),
            vec![],
            vec![],
            true
        )
        .await
        .is_err()
    );
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(path.clone()).unwrap();
    let profiles = reopened.profiles().await.unwrap();
    assert!(profiles.contains(&target));
    assert!(profiles.contains(&other));
    for record in records {
        assert!(
            matches!(reopened.payload(record.meta.id).await.unwrap(), app_core::PayloadLookup::Present(bytes) if bytes == record.payload)
        );
    }
    reopened.shutdown().await.unwrap();
    std::fs::remove_dir_all(path).unwrap();
}

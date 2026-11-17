use app_core::CoreHandle;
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
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}

fn temp_path() -> PathBuf {
    std::env::temp_dir().join(format!("mqtt-core-recovery-{}", uuid::Uuid::new_v4()))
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

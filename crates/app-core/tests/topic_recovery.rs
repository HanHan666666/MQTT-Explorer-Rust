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
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}

fn temp_path() -> PathBuf {
    std::env::temp_dir().join(format!("mqtt-core-recovery-{}", uuid::Uuid::new_v4()))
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
    core.set_settings(settings.clone()).await.unwrap();
    let snapshot = core
        .snapshot(Some(profile.id), None, String::new())
        .await
        .unwrap();
    let names: Vec<_> = snapshot.topics.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        ["a", "a/branch", "a/branch/leaf", "z", "z/one", "z/two"]
    );
    let a = &snapshot.topics[0];
    assert_eq!(a.subtopics, 2);
    assert!(a.expanded);
    assert_eq!(snapshot.topics[2].count, 1);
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
    let one = snapshot
        .topics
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
async fn restored_previews_use_latest_direct_payload_and_are_bounded() {
    use std::time::Duration;
    let path = temp_path();
    std::fs::create_dir_all(&path).unwrap();
    let connection = profile();
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    {
        let mut archive = Repository::open(path.join("history.sqlite")).unwrap();
        let fixtures: Vec<(&str, u64, Vec<u8>)> = vec![
            ("root/status", 1, b"old".to_vec()),
            ("root/status", 2, b"online\nnow".to_vec()),
            ("root/binary", 3, vec![0, 255, 1]),
            ("root/long", 4, "界".repeat(100).into_bytes()),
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
    }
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
        interpolation: Default::default(),
        color: None,
        y_min: None,
        y_max: None,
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
        interpolation: Default::default(),
        color: None,
        y_min: None,
        y_max: None,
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
        interpolation: Default::default(),
        color: None,
        y_min: None,
        y_max: None,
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

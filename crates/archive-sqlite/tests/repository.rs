use archive_sqlite::repository::{ArchiveRecord, PayloadLookup, Repository, RetentionPolicy};
use bytes::Bytes;
use domain::{ConnectionId, MessageId, MessageMeta, PayloadState, QoS, TopicId, TopicName};
use std::{
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};
use uuid::Uuid;

struct Db(PathBuf);
impl Db {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("mqtt-repository-{}.db", Uuid::new_v4())))
    }
}
impl Drop for Db {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut p = self.0.as_os_str().to_os_string();
            p.push(suffix);
            let _ = std::fs::remove_file(p);
        }
    }
}
fn record(connection: ConnectionId, id: MessageId, payload: Bytes) -> ArchiveRecord {
    ArchiveRecord {
        topic: TopicName::new("a//b").unwrap(),
        meta: MessageMeta {
            id,
            connection_id: connection,
            topic_id: TopicId(99),
            received_at: UNIX_EPOCH + Duration::from_secs(42),
            qos: QoS::AtLeastOnce,
            retain: true,
            duplicate: false,
            payload_len: payload.len() as u64,
            properties: None,
            payload_state: PayloadState::PendingArchive,
        },
        payload,
    }
}
#[test]
fn empty_payload_preview_survives_reopen() {
    let db = Db::new();
    let item = record(ConnectionId::new(), MessageId::new(), Bytes::new());
    {
        let mut repo = Repository::open(&db.0).unwrap();
        repo.append_batch(std::slice::from_ref(&item)).unwrap();
    }
    let repo = Repository::open(&db.0).unwrap();
    let rows = repo.message_previews(&[item.meta.id]).unwrap();
    let preview = rows[0].as_ref().unwrap();
    assert_eq!(preview.payload_len, 0);
    assert!(preview.prefix.is_empty());
}

#[test]
fn message_previews_are_bounded_ordered_and_respect_retention() {
    let db = Db::new();
    let connection = ConnectionId::new();
    let mut repo = Repository::open(&db.0).unwrap();
    let mut older = record(
        connection,
        MessageId::new(),
        Bytes::from_static(&[0, 255, 1]),
    );
    older.meta.received_at = UNIX_EPOCH + Duration::from_secs(1);
    let mut latest = record(connection, MessageId::new(), Bytes::from(vec![b'x'; 4096]));
    latest.meta.received_at = UNIX_EPOCH + Duration::from_secs(2);
    let mut child = record(
        connection,
        MessageId::new(),
        Bytes::from_static("é".as_bytes()),
    );
    child.topic = TopicName::new("a//b/child").unwrap();
    child.meta.received_at = UNIX_EPOCH + Duration::from_secs(3);
    repo.append_batch(&[older.clone(), latest.clone(), child.clone()])
        .unwrap();
    let missing = MessageId::new();
    let rows = repo
        .message_previews(&[latest.meta.id, missing, older.meta.id, child.meta.id])
        .unwrap();
    let newest = rows[0].as_ref().unwrap();
    assert_eq!(newest.id, latest.meta.id);
    assert_eq!(newest.received_at, latest.meta.received_at);
    assert_eq!(newest.payload_len, 4096);
    assert_eq!(newest.prefix, vec![b'x'; 129]);
    assert_eq!(rows[1], None);
    assert_eq!(rows[2].as_ref().unwrap().prefix, [0, 255, 1]);
    assert_eq!(rows[3].as_ref().unwrap().prefix, "é".as_bytes());
    let ids = [latest.meta.id, missing];
    let inputs = repo.preview_inputs(&ids, 4096).unwrap();
    assert_eq!(inputs[0].as_ref().unwrap().prefix, latest.payload.as_ref());
    assert_eq!(inputs[1], None);
    let below = repo.preview_inputs(&ids, 4095).unwrap();
    assert_eq!(below[0].as_ref().unwrap().prefix, newest.prefix);
    let wide = repo.preview_inputs_with_prefix(&ids, 2048, 2048).unwrap();
    assert_eq!(wide[0].as_ref().unwrap().prefix, latest.payload[..2048]);
    assert_eq!(wide[0].as_ref().unwrap().payload_len, 4096);
    assert_eq!(wide[1], None);
    assert!(repo.preview_inputs_with_prefix(&ids, 2048, 2049).is_err());
    assert!(repo.preview_inputs(&ids, 16 * 1024 + 1).is_err());
    assert!(repo.message_previews(&vec![missing; 501]).is_err());
    repo.prune(RetentionPolicy {
        max_messages: Some(1),
        max_logical_bytes: None,
        before: None,
        max_tombstones: 10,
    })
    .unwrap();
    assert_eq!(
        repo.message_previews(&[latest.meta.id]).unwrap(),
        vec![None]
    );
    assert!(repo.message_previews(&[child.meta.id]).unwrap()[0].is_some());
}
#[test]
fn equal_timestamp_pages_and_binary_payload_survive_restart() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let a = record(conn, MessageId::new(), Bytes::from_static(&[0, 255, 1]));
    let b = record(conn, MessageId::new(), Bytes::from_static(b"second"));
    {
        let mut r = Repository::open(&db.0).unwrap();
        r.append_batch(&[a.clone(), b.clone()]).unwrap();
    }
    let r = Repository::open(&db.0).unwrap();
    let first = r.query_page(conn, &a.topic, TopicId(99), None, 1).unwrap();
    let second = r
        .query_page(conn, &a.topic, TopicId(99), first.next.as_ref(), 1)
        .unwrap();
    assert_eq!(first.messages.len(), 1);
    assert_eq!(second.messages.len(), 1);
    assert_ne!(first.messages[0].meta.id, second.messages[0].meta.id);
    assert!(second.next.is_none());
    assert_eq!(
        r.payload(a.meta.id).unwrap(),
        PayloadLookup::Present(a.payload)
    );
    assert_eq!(first.messages[0].meta.payload_state, PayloadState::Archived);
}
#[test]
fn failed_transaction_keeps_inputs_and_existing_archive() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let old = record(conn, MessageId::new(), Bytes::from_static(b"old"));
    r.append_batch(std::slice::from_ref(&old)).unwrap();
    let new = record(conn, MessageId::new(), Bytes::from_static(b"retained"));
    assert!(r.append_batch(&[new.clone(), old.clone()]).is_err());
    assert_eq!(new.payload, Bytes::from_static(b"retained"));
    assert_eq!(r.payload(new.meta.id).unwrap(), PayloadLookup::Unknown);
    assert_eq!(
        r.payload(old.meta.id).unwrap(),
        PayloadLookup::Present(old.payload)
    );
    drop(r);
    // The first insert in the failed batch must not reappear from the WAL on reopen.
    let reopened = Repository::open(&db.0).unwrap();
    assert_eq!(
        reopened.payload(new.meta.id).unwrap(),
        PayloadLookup::Unknown
    );
    assert_eq!(
        reopened.payload(old.meta.id).unwrap(),
        PayloadLookup::Present(Bytes::from_static(b"old"))
    );
}

#[test]
fn mixed_profiles_and_topics_are_counted_and_preserve_binary_payloads() {
    let db = Db::new();
    let first = ConnectionId::new();
    let second = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let mut records = Vec::new();
    for (connection, topic, payload) in [
        (first, "shared", &[0, 255, 1][..]),
        (second, "shared", &[2, 0][..]),
        (first, "other", &[3][..]),
        (first, "shared", &[4, 255][..]),
        (second, "shared", &[5][..]),
        (second, "other", &[6, 0][..]),
    ] {
        let mut item = record(
            connection,
            MessageId::new(),
            Bytes::copy_from_slice(payload),
        );
        item.topic = TopicName::new(topic).unwrap();
        records.push(item);
    }
    r.append_batch(&records).unwrap();
    // A second batch also exercises topics already present in the database.
    let mut extra = record(first, MessageId::new(), Bytes::from_static(&[0, 255]));
    extra.topic = TopicName::new("shared").unwrap();
    r.append_batch(std::slice::from_ref(&extra)).unwrap();
    for item in records.iter().chain(std::iter::once(&extra)) {
        assert_eq!(
            r.payload(item.meta.id).unwrap(),
            PayloadLookup::Present(item.payload.clone())
        );
    }
    let shared = TopicName::new("shared").unwrap();
    let other = TopicName::new("other").unwrap();
    assert_eq!(r.topic_count(first, &shared).unwrap(), 3);
    assert_eq!(r.topic_count(second, &shared).unwrap(), 2);
    assert_eq!(r.topic_count(first, &other).unwrap(), 1);
    assert_eq!(r.topic_count(second, &other).unwrap(), 1);
    let page = r
        .query_page(first, &shared, TopicId(999), None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 3);
    assert!(
        page.messages
            .iter()
            .all(|m| m.meta.connection_id == first && m.meta.topic_id == TopicId(999))
    );
    assert!(
        r.query_page(
            second,
            &TopicName::new("absent").unwrap(),
            TopicId(999),
            None,
            10
        )
        .unwrap()
        .messages
        .is_empty()
    );
    assert_eq!(r.logical_bytes().unwrap(), 13);
    let connection = rusqlite::Connection::open(&db.0).unwrap();
    let profiles: i64 = connection
        .query_row("SELECT COUNT(*) FROM profiles", [], |row| row.get(0))
        .unwrap();
    let topics: i64 = connection
        .query_row("SELECT COUNT(*) FROM topics", [], |row| row.get(0))
        .unwrap();
    assert_eq!(profiles, 2);
    assert_eq!(topics, 4);
}

#[test]
fn duplicate_id_rolls_back_new_profiles_topics_and_tombstone_deletion() {
    let db = Db::new();
    let original_profile = ConnectionId::new();
    let new_profile = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let expired = record(
        original_profile,
        MessageId::new(),
        Bytes::from_static(b"old"),
    );
    r.append_batch(std::slice::from_ref(&expired)).unwrap();
    r.prune(RetentionPolicy {
        max_logical_bytes: None,
        max_messages: Some(0),
        before: None,
        max_tombstones: 10,
    })
    .unwrap();
    let existing = record(
        original_profile,
        MessageId::new(),
        Bytes::from_static(b"existing"),
    );
    r.append_batch(std::slice::from_ref(&existing)).unwrap();
    let mut restored = expired.clone();
    restored.meta.connection_id = new_profile;
    restored.topic = TopicName::new("new/topic").unwrap();
    let mut duplicate = existing.clone();
    duplicate.meta.connection_id = new_profile;
    duplicate.topic = restored.topic.clone();
    assert!(r.append_batch(&[restored.clone(), duplicate]).is_err());
    assert_eq!(r.payload(expired.meta.id).unwrap(), PayloadLookup::Expired);
    assert_eq!(
        r.payload(existing.meta.id).unwrap(),
        PayloadLookup::Present(existing.payload)
    );
    assert_eq!(r.topic_count(new_profile, &restored.topic).unwrap(), 0);
    assert!(r.list_topics(new_profile, None, 10).unwrap().is_empty());
    assert_eq!(r.logical_bytes().unwrap(), 8);
    let connection = rusqlite::Connection::open(&db.0).unwrap();
    let new_profiles: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM profiles WHERE id=?1",
            [new_profile.0.to_string()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(new_profiles, 0);
}

#[test]
fn unsupported_future_schema_is_preserved_for_a_newer_version() {
    let db = Db::new();
    {
        let connection = rusqlite::Connection::open(&db.0).unwrap();
        connection.pragma_update(None, "user_version", 3).unwrap();
        connection
            .execute_batch("CREATE TABLE future_data(value BLOB NOT NULL); INSERT INTO future_data VALUES (x'00ff');")
            .unwrap();
    }
    assert!(matches!(
        Repository::open(&db.0),
        Err(archive_sqlite::repository::Error::SchemaVersion(3))
    ));
    let connection = rusqlite::Connection::open(&db.0).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let data: Vec<u8> = connection
        .query_row("SELECT value FROM future_data", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 3);
    assert_eq!(data, [0, 255]);
}

#[test]
fn topic_aggregates_are_transactional_paginated_and_track_retention() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let mut older = record(
        conn,
        MessageId(Uuid::from_u128(1)),
        Bytes::from_static(b"a"),
    );
    older.topic = TopicName::new("a").unwrap();
    older.meta.received_at = UNIX_EPOCH + Duration::from_secs(1);
    let mut newest = older.clone();
    newest.meta.id = MessageId(Uuid::from_u128(2));
    newest.meta.received_at = UNIX_EPOCH + Duration::from_secs(2);
    let mut tied = newest.clone();
    tied.meta.id = MessageId(Uuid::from_u128(3));
    let mut other = older.clone();
    other.meta.id = MessageId(Uuid::from_u128(4));
    other.topic = TopicName::new("b").unwrap();
    r.append_batch(&[newest.clone(), older.clone(), tied.clone(), other.clone()])
        .unwrap();
    let first = r.topic_aggregates(conn, None, 1).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].topic.as_str(), "a");
    assert_eq!(first[0].count, 3);
    assert_eq!(first[0].latest, Some((tied.meta.id, tied.meta.received_at)));
    let second = r.topic_aggregates(conn, Some("a"), 1).unwrap();
    assert_eq!(second[0].topic.as_str(), "b");
    assert_eq!(second[0].count, 1);
    assert!(r.append_batch(&[older.clone()]).is_err());
    assert_eq!(r.topic_aggregates(conn, None, 1).unwrap()[0], first[0]);
    // Exercise replacement of the newest item independently of oldest-first pruning.
    let db_connection = rusqlite::Connection::open(&db.0).unwrap();
    db_connection
        .execute(
            "DELETE FROM archived_messages WHERE id=?1",
            [tied.meta.id.0.to_string()],
        )
        .unwrap();
    let aggregate = r.topic_aggregates(conn, None, 1).unwrap().remove(0);
    assert_eq!(aggregate.count, 2);
    assert_eq!(
        aggregate.latest,
        Some((newest.meta.id, newest.meta.received_at))
    );
    r.prune(RetentionPolicy {
        max_logical_bytes: None,
        max_messages: Some(0),
        before: None,
        max_tombstones: 10,
    })
    .unwrap();
    for aggregate in r.topic_aggregates(conn, None, 10).unwrap() {
        assert_eq!(aggregate.count, 0);
        assert_eq!(aggregate.latest, None);
    }
}

#[test]
fn version_one_archive_is_backfilled_from_existing_message_metadata() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let first = MessageId(Uuid::from_u128(1));
    let latest = MessageId(Uuid::from_u128(2));
    {
        let c = rusqlite::Connection::open(&db.0).unwrap();
        c.execute_batch("CREATE TABLE profiles(id TEXT PRIMARY KEY NOT NULL);
            CREATE TABLE topics(id INTEGER PRIMARY KEY, profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE, topic TEXT NOT NULL, UNIQUE(profile_id, topic), UNIQUE(profile_id, id));
            CREATE TABLE archived_messages(id TEXT PRIMARY KEY NOT NULL, profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE, topic_id INTEGER NOT NULL, received_at_ns INTEGER NOT NULL, qos INTEGER NOT NULL, retain INTEGER NOT NULL, dup INTEGER NOT NULL, payload_len INTEGER NOT NULL, properties_json TEXT, payload BLOB NOT NULL, FOREIGN KEY(profile_id,topic_id) REFERENCES topics(profile_id,id) ON DELETE CASCADE);
            CREATE INDEX archived_topic_time ON archived_messages(profile_id,topic_id,received_at_ns DESC,id DESC);
            CREATE INDEX archived_oldest ON archived_messages(received_at_ns,id);
            CREATE TABLE tombstones(id TEXT PRIMARY KEY NOT NULL, profile_id TEXT NOT NULL, received_at_ns INTEGER NOT NULL);
            CREATE INDEX tombstones_oldest ON tombstones(received_at_ns,id);
            PRAGMA user_version=1;").unwrap();
        c.execute("INSERT INTO profiles VALUES (?1)", [conn.0.to_string()])
            .unwrap();
        c.execute(
            "INSERT INTO topics(id,profile_id,topic) VALUES (1,?1,'a')",
            [conn.0.to_string()],
        )
        .unwrap();
        for (id, ns) in [(first, 10_i64), (latest, 20_i64)] {
            c.execute(
                "INSERT INTO archived_messages VALUES (?1,?2,1,?3,0,0,0,1,NULL,x'78')",
                rusqlite::params![id.0.to_string(), conn.0.to_string(), ns],
            )
            .unwrap();
        }
    }
    let r = Repository::open(&db.0).unwrap();
    let rows = r.topic_aggregates(conn, None, 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].count, 2);
    assert_eq!(
        rows[0].latest,
        Some((latest, UNIX_EPOCH + Duration::from_nanos(20)))
    );
    drop(r);
    let reopened = Repository::open(&db.0).unwrap();
    assert_eq!(reopened.topic_aggregates(conn, None, 10).unwrap(), rows);
}
#[test]
fn retention_tombstones_and_clear_are_observable() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let first = record(conn, MessageId::new(), Bytes::from_static(b"a"));
    let second = record(conn, MessageId::new(), Bytes::from_static(b"bb"));
    r.append_batch(&[first.clone(), second.clone()]).unwrap();
    let stats = r
        .prune(RetentionPolicy {
            max_logical_bytes: None,
            max_messages: Some(1),
            before: None,
            max_tombstones: 1,
        })
        .unwrap();
    assert_eq!(stats.messages, 1);
    let lookup = [
        r.payload(first.meta.id).unwrap(),
        r.payload(second.meta.id).unwrap(),
    ];
    assert_eq!(
        lookup
            .iter()
            .filter(|x| **x == PayloadLookup::Expired)
            .count(),
        1
    );
    r.clear_connection(conn).unwrap();
    assert_eq!(r.payload(first.meta.id).unwrap(), PayloadLookup::Unknown);
    assert_eq!(r.payload(second.meta.id).unwrap(), PayloadLookup::Unknown);
}

#[test]
fn bulk_clear_keeps_aggregate_maintenance_for_new_messages() {
    let db = Db::new();
    let connection = ConnectionId::new();
    let old = record(connection, MessageId::new(), Bytes::from_static(b"old"));
    let new = record(connection, MessageId::new(), Bytes::from_static(b"\0\xff"));
    let mut archive = Repository::open(&db.0).unwrap();
    archive.append_batch(std::slice::from_ref(&old)).unwrap();
    archive.clear_all().unwrap();
    // The existing writer must pick up the restored trigger after the clear.
    archive.append_batch(std::slice::from_ref(&new)).unwrap();
    assert_eq!(archive.topic_count(connection, &new.topic).unwrap(), 1);
    drop(archive);

    let mut archive = Repository::open(&db.0).unwrap();
    assert_eq!(
        archive.payload(old.meta.id).unwrap(),
        PayloadLookup::Unknown
    );
    assert_eq!(
        archive.payload(new.meta.id).unwrap(),
        PayloadLookup::Present(new.payload)
    );
    archive
        .prune(RetentionPolicy {
            max_logical_bytes: None,
            max_messages: Some(0),
            before: None,
            max_tombstones: 10,
        })
        .unwrap();
    let aggregate = archive
        .topic_aggregates(connection, None, 1)
        .unwrap()
        .remove(0);
    assert_eq!(aggregate.count, 0);
    assert_eq!(aggregate.latest, None);
}
#[test]
fn sixteen_mib_single_record_is_lossless_and_large_batch_rejected() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let data = Bytes::from(
        (0..16 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );
    let large = record(conn, MessageId::new(), data.clone());
    let other = record(conn, MessageId::new(), Bytes::from_static(b"x"));
    assert!(r.append_batch(&[large.clone(), other.clone()]).is_err());
    assert_eq!(r.payload(other.meta.id).unwrap(), PayloadLookup::Unknown);
    r.append_batch(std::slice::from_ref(&large)).unwrap();
    drop(r);
    let r = Repository::open(&db.0).unwrap();
    assert_eq!(
        r.payload(large.meta.id).unwrap(),
        PayloadLookup::Present(data)
    );
}

#[test]
fn physical_file_sizes_and_checkpoint_are_reported_separately_from_retention() {
    let db = Db::new();
    let conn = ConnectionId::new();
    let mut r = Repository::open(&db.0).unwrap();
    let item = record(conn, MessageId::new(), Bytes::from(vec![7; 32 * 1024]));
    r.append_batch(std::slice::from_ref(&item)).unwrap();
    let before = r.file_sizes().unwrap();
    assert!(before.database > 0);
    assert!(before.wal > 0);
    r.prune(RetentionPolicy {
        max_logical_bytes: Some(0),
        max_messages: None,
        before: None,
        max_tombstones: 1,
    })
    .unwrap();
    assert_eq!(r.payload(item.meta.id).unwrap(), PayloadLookup::Expired);
    let (busy, _, _) = r.checkpoint().unwrap();
    assert_eq!(busy, 0);
    let after = r.file_sizes().unwrap();
    assert!(after.database > 0);
    assert_eq!(after.wal, 0);
    // Pruning does not promise that SQLite has returned pages to the filesystem.
    assert!(after.database >= 32 * 1024);
}

fn reclaim_after_prune_preserves_data(file_budget: u64, expect_compaction: bool) {
    let db = Db::new();
    let affected = ConnectionId::new();
    let unrelated = ConnectionId::new();
    let mut deleted = record(
        affected,
        MessageId::new(),
        Bytes::from(vec![0xa5; 1024 * 1024]),
    );
    deleted.meta.received_at = UNIX_EPOCH + Duration::from_secs(1);
    let mut refused = record(affected, MessageId::new(), Bytes::from_static(b"refused\0"));
    refused.meta.received_at = UNIX_EPOCH + Duration::from_secs(2);
    let mut retained = record(affected, MessageId::new(), Bytes::from_static(&[0, 255, 1]));
    retained.meta.received_at = UNIX_EPOCH + Duration::from_secs(3);
    let mut other = record(
        unrelated,
        MessageId::new(),
        Bytes::from_static(&[255, 0, 2]),
    );
    other.meta.received_at = UNIX_EPOCH + Duration::from_secs(4);
    let policy = RetentionPolicy {
        max_logical_bytes: None,
        max_messages: None,
        before: Some(UNIX_EPOCH + Duration::from_secs(3)),
        max_tombstones: 10,
    };

    let mut repo = Repository::open(&db.0).unwrap();
    repo.append_batch(&[
        deleted.clone(),
        refused.clone(),
        retained.clone(),
        other.clone(),
    ])
    .unwrap();
    assert_eq!(repo.checkpoint().unwrap().0, 0);
    {
        let connection = rusqlite::Connection::open(&db.0).unwrap();
        connection
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_prune BEFORE DELETE ON archived_messages \
                 WHEN OLD.id = '{}' BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                refused.meta.id.0
            ))
            .unwrap();
    }
    // The second deletion fails after the first has been attempted in the same transaction.
    assert!(repo.prune(policy).is_err());
    drop(repo);
    let mut repo = Repository::open(&db.0).unwrap();
    for item in [&deleted, &refused, &retained, &other] {
        assert_eq!(
            repo.payload(item.meta.id).unwrap(),
            PayloadLookup::Present(item.payload.clone())
        );
    }
    {
        let connection = rusqlite::Connection::open(&db.0).unwrap();
        connection
            .execute_batch("DROP TRIGGER refuse_prune")
            .unwrap();
    }
    assert_eq!(repo.prune(policy).unwrap().messages, 2);
    let free_before: i64 = {
        let connection = rusqlite::Connection::open(&db.0).unwrap();
        connection
            .pragma_query_value(None, "freelist_count", |row| row.get(0))
            .unwrap()
    };
    assert!(free_before > 0);
    let size_before = repo.file_sizes().unwrap().database;
    let sizes = repo.reclaim_after_prune(file_budget).unwrap();
    assert_eq!(sizes.wal, 0);
    let free_after: i64 = {
        let connection = rusqlite::Connection::open(&db.0).unwrap();
        connection
            .pragma_query_value(None, "freelist_count", |row| row.get(0))
            .unwrap()
    };
    if expect_compaction {
        assert_eq!(free_after, 0);
        assert!(sizes.database < size_before);
    } else {
        assert_eq!(free_after, free_before);
        assert_eq!(sizes.database, size_before);
    }
    drop(repo);
    let reopened = Repository::open(&db.0).unwrap();
    assert_eq!(
        reopened.payload(deleted.meta.id).unwrap(),
        PayloadLookup::Expired
    );
    assert_eq!(
        reopened.payload(refused.meta.id).unwrap(),
        PayloadLookup::Expired
    );
    for item in [&retained, &other] {
        assert_eq!(
            reopened.payload(item.meta.id).unwrap(),
            PayloadLookup::Present(item.payload.clone())
        );
        assert_eq!(
            reopened
                .topic_count(item.meta.connection_id, &item.topic)
                .unwrap(),
            1
        );
    }
}

#[test]
fn reclaim_after_prune_keeps_free_pages_with_headroom() {
    reclaim_after_prune_preserves_data(u64::MAX, false);
}

#[test]
fn reclaim_after_prune_compacts_when_over_budget() {
    reclaim_after_prune_preserves_data(0, true);
}

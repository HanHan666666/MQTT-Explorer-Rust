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
fn unsupported_future_schema_is_preserved_for_a_newer_version() {
    let db = Db::new();
    {
        let connection = rusqlite::Connection::open(&db.0).unwrap();
        connection.pragma_update(None, "user_version", 2).unwrap();
        connection
            .execute_batch("CREATE TABLE future_data(value BLOB NOT NULL); INSERT INTO future_data VALUES (x'00ff');")
            .unwrap();
    }
    assert!(matches!(
        Repository::open(&db.0),
        Err(archive_sqlite::repository::Error::SchemaVersion(2))
    ));
    let connection = rusqlite::Connection::open(&db.0).unwrap();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    let data: Vec<u8> = connection
        .query_row("SELECT value FROM future_data", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 2);
    assert_eq!(data, [0, 255]);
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

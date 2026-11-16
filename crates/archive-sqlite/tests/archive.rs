use archive_sqlite::{Archive, Record};
use bytes::Bytes;
use std::path::PathBuf;
use uuid::Uuid;

struct TestDb(PathBuf);
impl TestDb {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("mqtt-archive-spike-{}.sqlite", Uuid::new_v4())))
    }
}
impl Drop for TestDb {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut name = self.0.as_os_str().to_os_string();
            name.push(suffix);
            let _ = std::fs::remove_file(name);
        }
    }
}

#[test]
fn binary_payloads_survive_commit_and_reopen() {
    let db = TestDb::new();
    let payload = Bytes::from_static(&[0, 255, 128, 1, 0, 42]);
    {
        let mut archive = Archive::open(&db.0).unwrap();
        archive
            .append_batch(&[
                Record {
                    id: "binary".into(),
                    payload: payload.clone(),
                },
                Record {
                    id: "empty".into(),
                    payload: Bytes::new(),
                },
            ])
            .unwrap();
        assert_eq!(archive.count().unwrap(), 2);
    }
    let archive = Archive::open(&db.0).unwrap();
    assert_eq!(archive.read("binary").unwrap(), Some(payload));
    assert_eq!(archive.read("empty").unwrap(), Some(Bytes::new()));
    assert_eq!(archive.read("missing").unwrap(), None);
}

#[test]
fn duplicate_key_rolls_back_every_insert_in_batch() {
    let db = TestDb::new();
    let mut archive = Archive::open(&db.0).unwrap();
    archive
        .append_batch(&[Record {
            id: "existing".into(),
            payload: Bytes::from_static(b"original"),
        }])
        .unwrap();
    let result = archive.append_batch(&[
        Record {
            id: "new".into(),
            payload: Bytes::from_static(b"new"),
        },
        Record {
            id: "existing".into(),
            payload: Bytes::from_static(b"replacement"),
        },
    ]);
    assert!(result.is_err());
    assert_eq!(archive.count().unwrap(), 1);
    assert_eq!(archive.read("new").unwrap(), None);
    assert_eq!(
        archive.read("existing").unwrap(),
        Some(Bytes::from_static(b"original"))
    );
    drop(archive);
    let reopened = Archive::open(&db.0).unwrap();
    assert_eq!(reopened.count().unwrap(), 1);
    assert_eq!(
        reopened.read("existing").unwrap(),
        Some(Bytes::from_static(b"original"))
    );
}

#[test]
fn sixteen_mib_binary_payload_survives_reopen_without_truncation() {
    let db = TestDb::new();
    let payload = Bytes::from(
        (0..16 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );
    {
        let mut archive = Archive::open(&db.0).unwrap();
        archive
            .append_batch(&[Record {
                id: "large".into(),
                payload: payload.clone(),
            }])
            .unwrap();
    }
    let archive = Archive::open(&db.0).unwrap();
    let restored = archive.read("large").unwrap().unwrap();
    assert_eq!(restored.len(), 16 * 1024 * 1024);
    assert_eq!(restored, payload);
}

#[test]
fn wal_checkpoint_truncates_log_and_preserves_committed_data() {
    let db = TestDb::new();
    let mut archive = Archive::open(&db.0).unwrap();
    archive
        .append_batch(&[Record {
            id: "checkpoint".into(),
            payload: Bytes::from_static(b"committed"),
        }])
        .unwrap();
    // Inspect mode through a separate connection, then close it before checkpointing
    // so it cannot hold a read transaction that prevents truncation.
    {
        let inspector = rusqlite::Connection::open(&db.0).unwrap();
        let mode: String = inspector
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_ascii_lowercase(), "wal");
    }
    let mut wal_path = db.0.as_os_str().to_os_string();
    wal_path.push("-wal");
    assert!(std::fs::metadata(&wal_path).unwrap().len() > 0);
    let (busy, _, _) = archive.checkpoint().unwrap();
    assert_eq!(busy, 0);
    assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), 0);
    drop(archive);
    let reopened = Archive::open(&db.0).unwrap();
    assert_eq!(
        reopened.read("checkpoint").unwrap(),
        Some(Bytes::from_static(b"committed"))
    );
}

#[test]
fn malformed_database_is_rejected_without_overwriting_input() {
    let db = TestDb::new();
    let invalid = b"not a SQLite database; preserve these bytes";
    std::fs::write(&db.0, invalid).unwrap();
    assert!(Archive::open(&db.0).is_err());
    assert_eq!(std::fs::read(&db.0).unwrap(), invalid);
}

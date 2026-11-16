//! SQLite WAL and BLOB feasibility spike, not the production archive.

use bytes::Bytes;
use rusqlite::{Connection, params};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ArchiveError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("SQLite returned a negative record count: {0}")]
    InvalidCount(i64),
}

#[derive(Debug, Clone)]
pub struct Record {
    pub id: String,
    pub payload: Bytes,
}

/// Single-connection spike. Production concurrency, retention and migrations are out of scope.
pub struct Archive {
    connection: Connection,
}

impl Archive {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ArchiveError> {
        let connection = Connection::open(path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        // NORMAL in WAL mode preserves database consistency, but a committed transaction
        // may be lost on power failure. This spike does not promise FULL durability.
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS records (id TEXT PRIMARY KEY NOT NULL, payload BLOB NOT NULL);")?;
        Ok(Self { connection })
    }

    /// The transaction rolls back entirely if any row cannot be inserted.
    /// The caller retains its records and payload bytes throughout this call. Only a
    /// successful return confirms commit; a production hot store must retain its copy
    /// on failure and release it only after that success. This API does not bound batches.
    pub fn append_batch(&mut self, records: &[Record]) -> Result<(), ArchiveError> {
        let transaction = self.connection.transaction()?;
        {
            let mut statement =
                transaction.prepare_cached("INSERT INTO records (id, payload) VALUES (?1, ?2)")?;
            for record in records {
                statement.execute(params![record.id, record.payload.as_ref()])?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn read(&self, id: &str) -> Result<Option<Bytes>, ArchiveError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .connection
            .query_row("SELECT payload FROM records WHERE id = ?1", [id], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
            .map(Bytes::from))
    }

    pub fn count(&self) -> Result<u64, ArchiveError> {
        let count: i64 = self
            .connection
            .query_row("SELECT COUNT(*) FROM records", [], |row| row.get(0))?;
        u64::try_from(count).map_err(|_| ArchiveError::InvalidCount(count))
    }

    /// Requests a TRUNCATE checkpoint and returns (busy, WAL pages, checkpointed pages).
    /// A nonzero busy result means another connection prevented full completion.
    pub fn checkpoint(&self) -> Result<(i64, i64, i64), ArchiveError> {
        Ok(self
            .connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?)
    }
}

#[cfg(test)]
mod tests {
    use super::{Archive, Record};
    use bytes::Bytes;
    use uuid::Uuid;

    #[test]
    fn read_only_failure_preserves_caller_payload_and_database() {
        let path =
            std::env::temp_dir().join(format!("mqtt-archive-read-only-{}.sqlite", Uuid::new_v4()));
        {
            let mut archive = Archive::open(&path).unwrap();
            archive
                .append_batch(&[Record {
                    id: "existing".into(),
                    payload: Bytes::from_static(b"original"),
                }])
                .unwrap();
            // SQLite's connection-local query_only setting injects a deterministic write
            // refusal without relying on platform-specific filesystem permissions.
            archive
                .connection
                .pragma_update(None, "query_only", true)
                .unwrap();
            let payload = Bytes::from_static(b"must remain available after failure");
            let records = [Record {
                id: "new".into(),
                payload: payload.clone(),
            }];
            assert!(archive.append_batch(&records).is_err());
            assert_eq!(records[0].payload, payload);
            assert_eq!(archive.count().unwrap(), 1);
            assert_eq!(archive.read("new").unwrap(), None);
            assert_eq!(
                archive.read("existing").unwrap(),
                Some(Bytes::from_static(b"original"))
            );
        }
        for suffix in ["", "-wal", "-shm"] {
            let mut name = path.as_os_str().to_os_string();
            name.push(suffix);
            let _ = std::fs::remove_file(name);
        }
    }
}

/// Transactional SQLite message archive; all calls are blocking.
pub mod repository;

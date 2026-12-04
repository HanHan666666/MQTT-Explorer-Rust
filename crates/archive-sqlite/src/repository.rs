//! Blocking SQLite archive. Run on a dedicated blocking worker, never the UI thread.
use bytes::Bytes;
use domain::{
    ConnectionId, MessageId, MessageMeta, PayloadState, PublishProperties, QoS, TopicId, TopicName,
};
use rusqlite::{Connection, MAIN_DB, OptionalExtension, Transaction, params};
use std::{
    collections::HashMap,
    num::NonZeroU16,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use uuid::Uuid;

const BATCH_BYTES: usize = 4 * 1024 * 1024;
const SINGLE_BYTES: usize = 16 * 1024 * 1024;
const BATCH_ROWS: usize = 500;
const PREVIEW_BYTES: usize = 129;

// Resolve the archive's topic ID first. A join on topic name alone lets SQLite
// scan the entire profile and sort it, even when the caller only wants two rows.
const TOPIC_PAGE_SQL: &str =
    "SELECT m.id,m.received_at_ns,m.qos,m.retain,m.dup,m.payload_len,m.properties_json
    FROM archived_messages m
    WHERE m.profile_id=?1 AND m.topic_id=(SELECT id FROM topics WHERE profile_id=?1 AND topic=?2)";
const TOPIC_PAGE_ORDER: &str = " ORDER BY m.received_at_ns DESC,m.id DESC LIMIT ?3";
const TOPIC_PAGE_CURSOR: &str = " AND (m.received_at_ns,m.id) < (?4,?5)";

const CREATE_AGGREGATE_DELETE_TRIGGER: &str = "CREATE TRIGGER archived_aggregate_delete AFTER DELETE ON archived_messages BEGIN
    UPDATE topics SET message_count=message_count-1,
        latest_at_ns=CASE WHEN latest_id=OLD.id THEN (SELECT received_at_ns FROM archived_messages WHERE profile_id=OLD.profile_id AND topic_id=OLD.topic_id ORDER BY received_at_ns DESC,id DESC LIMIT 1) ELSE latest_at_ns END,
        latest_id=CASE WHEN latest_id=OLD.id THEN (SELECT id FROM archived_messages WHERE profile_id=OLD.profile_id AND topic_id=OLD.topic_id ORDER BY received_at_ns DESC,id DESC LIMIT 1) ELSE latest_id END
    WHERE id=OLD.topic_id AND profile_id=OLD.profile_id;
END;";

#[derive(Debug, Error)]
pub enum Error {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Uuid(#[from] uuid::Error),
    #[error("timestamp cannot be represented as nanoseconds since the Unix epoch")]
    Timestamp,
    #[error("batch exceeds 500 rows, 4 MiB, or the 16 MiB single-payload limit")]
    BatchLimit,
    #[error("payload length does not match metadata")]
    PayloadLength,
    #[error("unsupported database schema version {0}")]
    SchemaVersion(i64),
    #[error("invalid archive data: {0}")]
    InvalidData(&'static str),
}
#[derive(Clone)]
pub struct ArchiveRecord {
    pub meta: MessageMeta,
    pub topic: TopicName,
    pub payload: Bytes,
}
/// Retained metadata for one persisted topic, without reading payloads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicAggregate {
    pub topic: TopicName,
    pub count: u64,
    pub latest: Option<(MessageId, SystemTime)>,
    pub latest_has_payload: bool,
}
/// Bounded payload prefix for a retained message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicPreview {
    pub id: MessageId,
    pub received_at: SystemTime,
    pub payload_len: u64,
    pub prefix: Vec<u8>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub received_at_ns: i64,
    pub id: MessageId,
}
#[derive(Debug)]
pub struct ArchivedMessage {
    pub meta: MessageMeta,
    pub topic: TopicName,
}
#[derive(Debug)]
pub struct Page {
    pub messages: Vec<ArchivedMessage>,
    pub next: Option<Cursor>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum PayloadLookup {
    Present(Bytes),
    Expired,
    Unknown,
}
#[derive(Clone, Copy, Debug)]
pub struct RetentionPolicy {
    pub max_logical_bytes: Option<u64>,
    pub max_messages: Option<u64>,
    pub before: Option<SystemTime>,
    pub max_tombstones: usize,
}
#[derive(Debug, Default)]
pub struct PruneStats {
    pub messages: u64,
    pub logical_bytes: u64,
}
#[derive(Debug)]
pub struct FileSizes {
    pub database: u64,
    pub wal: u64,
    pub shm: u64,
}
impl FileSizes {
    pub fn total(&self) -> u64 {
        self.database
            .saturating_add(self.wal)
            .saturating_add(self.shm)
    }
}
pub struct Repository {
    connection: Connection,
    path: PathBuf,
}

fn timestamp(value: SystemTime) -> Result<i64, Error> {
    i64::try_from(
        value
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Timestamp)?
            .as_nanos(),
    )
    .map_err(|_| Error::Timestamp)
}
fn time(ns: i64) -> Result<SystemTime, Error> {
    let ns = u64::try_from(ns).map_err(|_| Error::Timestamp)?;
    UNIX_EPOCH
        .checked_add(Duration::from_nanos(ns))
        .ok_or(Error::Timestamp)
}
fn qos(value: QoS) -> i64 {
    match value {
        QoS::AtMostOnce => 0,
        QoS::AtLeastOnce => 1,
        QoS::ExactlyOnce => 2,
    }
}
fn parse_qos(value: i64) -> Result<QoS, Error> {
    match value {
        0 => Ok(QoS::AtMostOnce),
        1 => Ok(QoS::AtLeastOnce),
        2 => Ok(QoS::ExactlyOnce),
        _ => Err(Error::InvalidData("QoS")),
    }
}

impl Repository {
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref().to_path_buf();
        let connection =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.pragma_update(None, "query_only", true)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != 2 {
            return Err(Error::SchemaVersion(version));
        }
        Ok(Self { connection, path })
    }

    pub fn message_metadata(&self, id: MessageId) -> Result<Option<ArchivedMessage>, Error> {
        self.connection.query_row(
            "SELECT t.topic,m.profile_id,m.received_at_ns,m.qos,m.retain,m.dup,m.payload_len FROM archived_messages m JOIN topics t ON t.id=m.topic_id WHERE m.id=?1",
            [id.0.to_string()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?, row.get::<_, i64>(3)?, row.get(4)?, row.get(5)?, row.get::<_, i64>(6)?)),
        ).optional()?.map(|(topic, profile, stamp, qos, retain, duplicate, len)| {
            Ok(ArchivedMessage {
                topic: TopicName::new(topic).map_err(|_| Error::InvalidData("topic"))?,
                meta: MessageMeta { id, connection_id: ConnectionId(Uuid::parse_str(&profile)?), topic_id: TopicId(0), received_at: time(stamp)?, qos: parse_qos(qos)?, retain, duplicate, payload_len: u64::try_from(len).map_err(|_| Error::InvalidData("payload length"))?, properties: None, payload_state: PayloadState::Archived },
            })
        }).transpose()
    }

    pub fn agent_topic_page(
        &self,
        connection: ConnectionId,
        prefix: &str,
        after: &str,
        limit: usize,
    ) -> Result<Vec<TopicAggregate>, Error> {
        if !(1..=101).contains(&limit) {
            return Err(Error::InvalidData("topic page size"));
        }
        let mut query = self.connection.prepare_cached("SELECT topic, message_count, latest_id, latest_at_ns FROM topics WHERE profile_id=?1 AND topic>?2 COLLATE BINARY AND topic>=?3 COLLATE BINARY ORDER BY topic COLLATE BINARY LIMIT ?4")?;
        let mut rows = query.query(params![
            connection.0.to_string(),
            after,
            prefix,
            limit as i64
        ])?;
        let mut topics = Vec::new();
        while let Some(row) = rows.next()? {
            let topic: String = row.get(0)?;
            if !topic.starts_with(prefix) {
                break;
            }
            let count = u64::try_from(row.get::<_, i64>(1)?)
                .map_err(|_| Error::InvalidData("topic count"))?;
            let latest = match (
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ) {
                (Some(id), Some(at)) if count > 0 => {
                    Some((MessageId(Uuid::parse_str(&id)?), time(at)?))
                }
                (None, None) if count == 0 => None,
                _ => return Err(Error::InvalidData("topic aggregate")),
            };
            topics.push(TopicAggregate {
                topic: TopicName::new(topic).map_err(|_| Error::InvalidData("topic"))?,
                count,
                latest,
                latest_has_payload: false,
            });
        }
        Ok(topics)
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::open_with_cache_mib(
            path,
            NonZeroU16::new(64).expect("standard page cache is nonzero"),
        )
    }

    /// SQLite interprets a negative cache size in KiB. This target applies
    /// to this writer connection and is allocated as archive pages are used.
    pub fn open_with_cache_mib(
        path: impl AsRef<Path>,
        cache_mib: NonZeroU16,
    ) -> Result<Self, Error> {
        let path = path.as_ref().to_path_buf();
        let mut connection = Connection::open(&path)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let mode: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::InvalidData("WAL unavailable"));
        }
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "cache_size", -i64::from(cache_mib.get()) * 1024)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 2 {
            return Err(Error::SchemaVersion(version));
        }
        if version == 0 {
            let tx = connection.transaction()?;
            tx.execute_batch("CREATE TABLE profiles(id TEXT PRIMARY KEY NOT NULL);
                CREATE TABLE topics(id INTEGER PRIMARY KEY, profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE, topic TEXT NOT NULL, UNIQUE(profile_id, topic), UNIQUE(profile_id, id));
                CREATE TABLE archived_messages(id TEXT PRIMARY KEY NOT NULL, profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE, topic_id INTEGER NOT NULL, received_at_ns INTEGER NOT NULL, qos INTEGER NOT NULL, retain INTEGER NOT NULL, dup INTEGER NOT NULL, payload_len INTEGER NOT NULL, properties_json TEXT, payload BLOB NOT NULL, FOREIGN KEY(profile_id,topic_id) REFERENCES topics(profile_id,id) ON DELETE CASCADE);
                CREATE INDEX archived_topic_time ON archived_messages(profile_id, topic_id, received_at_ns DESC, id DESC);
                CREATE INDEX archived_oldest ON archived_messages(received_at_ns, id);
                CREATE TABLE tombstones(id TEXT PRIMARY KEY NOT NULL, profile_id TEXT NOT NULL, received_at_ns INTEGER NOT NULL);
                CREATE INDEX tombstones_oldest ON tombstones(received_at_ns, id);
                PRAGMA user_version=1;")?;
            tx.commit()?;
        }
        if version < 2 {
            // Backfill once from the covering topic/time index. Thereafter the
            // triggers maintain aggregates in the same transaction as messages.
            let tx = connection.transaction()?;
            tx.execute_batch("ALTER TABLE topics ADD COLUMN message_count INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE topics ADD COLUMN latest_at_ns INTEGER;
                ALTER TABLE topics ADD COLUMN latest_id TEXT;
                UPDATE topics SET message_count=(SELECT COUNT(*) FROM archived_messages m WHERE m.profile_id=topics.profile_id AND m.topic_id=topics.id),
                    latest_at_ns=(SELECT received_at_ns FROM archived_messages m WHERE m.profile_id=topics.profile_id AND m.topic_id=topics.id ORDER BY received_at_ns DESC,id DESC LIMIT 1),
                    latest_id=(SELECT id FROM archived_messages m WHERE m.profile_id=topics.profile_id AND m.topic_id=topics.id ORDER BY received_at_ns DESC,id DESC LIMIT 1);
                CREATE TRIGGER archived_aggregate_insert AFTER INSERT ON archived_messages BEGIN
                    UPDATE topics SET message_count=message_count+1,
                        latest_id=CASE WHEN latest_at_ns IS NULL OR NEW.received_at_ns > latest_at_ns OR (NEW.received_at_ns = latest_at_ns AND NEW.id > latest_id) THEN NEW.id ELSE latest_id END,
                        latest_at_ns=CASE WHEN latest_at_ns IS NULL OR NEW.received_at_ns > latest_at_ns THEN NEW.received_at_ns ELSE latest_at_ns END
                    WHERE id=NEW.topic_id AND profile_id=NEW.profile_id;
                END;")?;
            tx.execute_batch(CREATE_AGGREGATE_DELETE_TRIGGER)?;
            tx.pragma_update(None, "user_version", 2)?;
            tx.commit()?;
        }
        Ok(Self { connection, path })
    }
    /// Inputs remain caller-owned on every error; success means the transaction committed.
    pub fn append_batch(&mut self, records: &[ArchiveRecord]) -> Result<(), Error> {
        let mut total = 0usize;
        for record in records {
            if record.meta.payload_len != record.payload.len() as u64 {
                return Err(Error::PayloadLength);
            }
            timestamp(record.meta.received_at)?;
            total = total
                .checked_add(record.payload.len())
                .ok_or(Error::BatchLimit)?;
        }
        if records.len() > BATCH_ROWS
            || (total > BATCH_BYTES && (records.len() != 1 || total > SINGLE_BYTES))
        {
            return Err(Error::BatchLimit);
        }
        let tx = self.connection.transaction()?;
        {
            let mut insert_profile =
                tx.prepare("INSERT OR IGNORE INTO profiles(id) VALUES (?1)")?;
            let mut insert_topic =
                tx.prepare("INSERT OR IGNORE INTO topics(profile_id, topic) VALUES (?1, ?2)")?;
            let mut find_topic =
                tx.prepare("SELECT id FROM topics WHERE profile_id=?1 AND topic=?2")?;
            let mut insert_message = tx.prepare("INSERT INTO archived_messages(id,profile_id,topic_id,received_at_ns,qos,retain,dup,payload_len,properties_json,payload) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)")?;
            let mut delete_tombstone = tx.prepare("DELETE FROM tombstones WHERE id=?1")?;
            let mut profiles = HashMap::new();
            let mut topics = HashMap::new();
            for record in records {
                let connection = record.meta.connection_id;
                let profile = match profiles.entry(connection) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let profile = connection.0.to_string();
                        insert_profile.execute([&profile])?;
                        entry.insert(profile)
                    }
                }
                .as_str();
                let topic_id = match topics.entry((connection, record.topic.as_str())) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        insert_topic.execute(params![profile, record.topic.as_str()])?;
                        let id: i64 = find_topic
                            .query_row(params![profile, record.topic.as_str()], |row| row.get(0))?;
                        *entry.insert(id)
                    }
                };
                let properties = record
                    .meta
                    .properties
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?;
                let id = record.meta.id.0.to_string();
                insert_message.execute(params![
                    id,
                    profile,
                    topic_id,
                    timestamp(record.meta.received_at)?,
                    qos(record.meta.qos),
                    record.meta.retain,
                    record.meta.duplicate,
                    i64::try_from(record.meta.payload_len).map_err(|_| Error::BatchLimit)?,
                    properties,
                    record.payload.as_ref()
                ])?;
                delete_tombstone.execute([&id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn payload(&self, id: MessageId) -> Result<PayloadLookup, Error> {
        let id = id.0.to_string();
        let bytes: Option<Vec<u8>> = self
            .connection
            .query_row(
                "SELECT payload FROM archived_messages WHERE id=?1",
                [&id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(bytes) = bytes {
            return Ok(PayloadLookup::Present(Bytes::from(bytes)));
        }
        let expired: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM tombstones WHERE id=?1)",
            [&id],
            |r| r.get(0),
        )?;
        Ok(if expired {
            PayloadLookup::Expired
        } else {
            PayloadLookup::Unknown
        })
    }
    /// Pages one connection/topic in descending (timestamp, UUID) order.
    /// The caller supplies its current runtime topic ID; database topic IDs are distinct.
    pub fn query_page(
        &self,
        connection: ConnectionId,
        topic: &TopicName,
        runtime_topic_id: TopicId,
        cursor: Option<&Cursor>,
        limit: usize,
    ) -> Result<Page, Error> {
        self.query_page_in_range(connection, topic, runtime_topic_id, cursor, limit, None)
    }

    pub fn query_page_in_range(
        &self,
        connection: ConnectionId,
        topic: &TopicName,
        runtime_topic_id: TopicId,
        cursor: Option<&Cursor>,
        limit: usize,
        since_ns: Option<i64>,
    ) -> Result<Page, Error> {
        if limit == 0 || limit > 1000 {
            return Err(Error::InvalidData("page size must be 1..=1000"));
        }
        let mut statement = self.connection.prepare_cached(&format!(
            "{TOPIC_PAGE_SQL}{TOPIC_PAGE_CURSOR} AND m.received_at_ns>=?6{TOPIC_PAGE_ORDER}",
        ))?;
        let profile = connection.0.to_string();
        let count = (limit + 1) as i64;
        let mut rows = statement.query(params![
            profile,
            topic.as_str(),
            count,
            cursor.map_or(i64::MAX, |c| c.received_at_ns),
            cursor.map_or_else(
                || Uuid::from_u128(u128::MAX).to_string(),
                |c| c.id.0.to_string()
            ),
            since_ns.unwrap_or(0)
        ])?;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let len: i64 = row.get(5)?;
            let properties: Option<String> = row.get(6)?;
            messages.push(ArchivedMessage {
                topic: topic.clone(),
                meta: MessageMeta {
                    id: MessageId(Uuid::parse_str(&id)?),
                    connection_id: connection,
                    topic_id: runtime_topic_id,
                    received_at: time(row.get(1)?)?,
                    qos: parse_qos(row.get(2)?)?,
                    retain: row.get(3)?,
                    duplicate: row.get(4)?,
                    payload_len: u64::try_from(len)
                        .map_err(|_| Error::InvalidData("payload length"))?,
                    properties: properties
                        .map(|v| serde_json::from_str::<PublishProperties>(&v))
                        .transpose()?,
                    payload_state: PayloadState::Archived,
                },
            });
        }
        let has_more = messages.len() > limit;
        messages.truncate(limit);
        let next = if has_more {
            messages
                .last()
                .map(|m| {
                    Ok::<_, Error>(Cursor {
                        received_at_ns: timestamp(m.meta.received_at)?,
                        id: m.meta.id,
                    })
                })
                .transpose()?
        } else {
            None
        };
        Ok(Page { messages, next })
    }
    /// Recent metadata across a connection, bounded and ordered newest first.
    pub fn recent(
        &self,
        connection: ConnectionId,
        limit: usize,
    ) -> Result<Vec<(TopicName, MessageMeta)>, Error> {
        if limit == 0 || limit > 1000 {
            return Err(Error::InvalidData("page size must be 1..=1000"));
        }
        let mut statement=self.connection.prepare("SELECT t.topic,m.id,m.received_at_ns,m.qos,m.retain,m.dup,m.payload_len,m.properties_json FROM archived_messages m JOIN topics t ON t.id=m.topic_id WHERE m.profile_id=?1 ORDER BY m.received_at_ns DESC,m.id DESC LIMIT ?2")?;
        let rows = statement.query_map(params![connection.0.to_string(), limit as i64], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })?;
        let mut result = Vec::new();
        for row in rows {
            let (topic, id, ns, quality, retain, duplicate, len, properties) = row?;
            result.push((
                TopicName::new(topic).map_err(|_| Error::InvalidData("topic"))?,
                MessageMeta {
                    id: MessageId(Uuid::parse_str(&id)?),
                    connection_id: connection,
                    topic_id: TopicId(0),
                    received_at: time(ns)?,
                    qos: parse_qos(quality)?,
                    retain,
                    duplicate,
                    payload_len: u64::try_from(len)
                        .map_err(|_| Error::InvalidData("payload length"))?,
                    properties: properties.map(|s| serde_json::from_str(&s)).transpose()?,
                    payload_state: PayloadState::Archived,
                },
            ));
        }
        Ok(result)
    }
    pub fn topic_count(&self, connection: ConnectionId, topic: &TopicName) -> Result<u64, Error> {
        let count: i64 = self.connection.query_row("SELECT COALESCE((SELECT message_count FROM topics WHERE profile_id=?1 AND topic=?2),0)", params![connection.0.to_string(),topic.as_str()], |r|r.get(0))?;
        u64::try_from(count).map_err(|_| Error::InvalidData("topic count"))
    }
    /// Pages materialized retained aggregates in binary topic order. Each page
    /// visits at most `limit` topic rows; payloads and message rows are not read.
    /// The one-time v1 migration backfills counts from the message metadata index.
    pub fn topic_aggregates(
        &self,
        connection: ConnectionId,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TopicAggregate>, Error> {
        if limit == 0 || limit > 1000 {
            return Err(Error::InvalidData("topic page size must be 1..=1000"));
        }
        // Keep the continuation predicate sargable: an optional OR predicate
        // makes SQLite rescan prior topics on every page of a large archive.
        let query = if after.is_some() {
            "SELECT t.topic,t.message_count,t.latest_id,t.latest_at_ns,COALESCE(m.payload_len > 0,0) FROM topics t LEFT JOIN archived_messages m ON m.id=t.latest_id WHERE t.profile_id=?1 AND t.topic > ?2 COLLATE BINARY ORDER BY t.topic COLLATE BINARY LIMIT ?3"
        } else {
            "SELECT t.topic,t.message_count,t.latest_id,t.latest_at_ns,COALESCE(m.payload_len > 0,0) FROM topics t LEFT JOIN archived_messages m ON m.id=t.latest_id WHERE t.profile_id=?1 AND ?2 IS NULL ORDER BY t.topic COLLATE BINARY LIMIT ?3"
        };
        let mut statement = self.connection.prepare(query)?;
        let rows = statement.query_map(
            params![connection.0.to_string(), after, limit as i64],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )?;
        let mut result = Vec::new();
        for row in rows {
            let (topic, count, id, ns, latest_has_payload) = row?;
            let count = u64::try_from(count).map_err(|_| Error::InvalidData("topic count"))?;
            let latest = match (id, ns) {
                (Some(id), Some(ns)) if count > 0 => {
                    Some((MessageId(Uuid::parse_str(&id)?), time(ns)?))
                }
                (None, None) if count == 0 => None,
                _ => return Err(Error::InvalidData("topic aggregate")),
            };
            result.push(TopicAggregate {
                topic: TopicName::new(topic).map_err(|_| Error::InvalidData("topic"))?,
                count,
                latest,
                latest_has_payload,
            });
        }
        Ok(result)
    }
    /// Looks up at most 500 messages, preserving input order. Each lookup uses
    /// the primary key and returns only the first 129 payload bytes.
    pub fn message_previews(&self, ids: &[MessageId]) -> Result<Vec<Option<TopicPreview>>, Error> {
        self.preview_inputs(ids, PREVIEW_BYTES)
    }

    /// Read small messages whole for decoding. Larger BLOBs still return only
    /// the ordinary prefix, without materializing the full payload in SQLite.
    pub fn preview_inputs(
        &self,
        ids: &[MessageId],
        whole_payload_limit: usize,
    ) -> Result<Vec<Option<TopicPreview>>, Error> {
        self.preview_inputs_with_prefix(ids, whole_payload_limit, PREVIEW_BYTES)
    }

    /// Read a bounded prefix of messages that exceed the whole-payload limit.
    pub fn preview_inputs_with_prefix(
        &self,
        ids: &[MessageId],
        whole_payload_limit: usize,
        prefix_bytes: usize,
    ) -> Result<Vec<Option<TopicPreview>>, Error> {
        if ids.len() > 500 {
            return Err(Error::InvalidData("preview batch exceeds 500 messages"));
        }
        if !(PREVIEW_BYTES..=16 * 1024).contains(&whole_payload_limit)
            || !(1..=whole_payload_limit).contains(&prefix_bytes)
        {
            return Err(Error::InvalidData(
                "preview read limit outside supported range",
            ));
        }
        // The CASE expression only touches the payload column for short values.
        // Using substr on a large BLOB would still materialize it inside SQLite;
        // use incremental BLOB I/O to read just the prefix of a large value.
        let mut statement = self.connection.prepare_cached(
            "SELECT rowid,received_at_ns,payload_len,CASE WHEN payload_len BETWEEN 1 AND ?2 THEN payload END
             FROM archived_messages WHERE id=?1",
        )?;
        let mut result = Vec::with_capacity(ids.len());
        for id in ids {
            // Keep the row cursor open until the prefix is read so the rowid
            // and BLOB come from the same SQLite read snapshot.
            let mut rows =
                statement.query(params![id.0.to_string(), whole_payload_limit as i64])?;
            let Some(row) = rows.next()? else {
                result.push(None);
                continue;
            };
            let len: i64 = row.get(2)?;
            let payload_len =
                u64::try_from(len).map_err(|_| Error::InvalidData("payload length"))?;
            let prefix = if payload_len > whole_payload_limit as u64 {
                let mut prefix = vec![0; prefix_bytes];
                self.connection
                    .blob_open(MAIN_DB, c"archived_messages", c"payload", row.get(0)?, true)?
                    .read_at_exact(&mut prefix, 0)?;
                prefix
            } else {
                row.get::<_, Option<Vec<u8>>>(3)?.unwrap_or_default()
            };
            result.push(Some(TopicPreview {
                id: *id,
                received_at: time(row.get(1)?)?,
                payload_len,
                prefix,
            }));
        }
        Ok(result)
    }
    /// Bounded descending keyset page across all topics in a connection.
    pub fn recent_before(
        &self,
        connection: ConnectionId,
        cursor: Option<&Cursor>,
        limit: usize,
    ) -> Result<Vec<(TopicName, MessageMeta)>, Error> {
        if limit == 0 || limit > 1000 {
            return Err(Error::InvalidData("page size must be 1..=1000"));
        }
        let mut statement=self.connection.prepare("SELECT t.topic,m.id,m.received_at_ns,m.qos,m.retain,m.dup,m.payload_len,m.properties_json FROM archived_messages m JOIN topics t ON t.id=m.topic_id WHERE m.profile_id=?1 AND (?2 IS NULL OR m.received_at_ns < ?2 OR (m.received_at_ns=?2 AND m.id < ?3)) ORDER BY m.received_at_ns DESC,m.id DESC LIMIT ?4")?;
        let rows = statement.query_map(
            params![
                connection.0.to_string(),
                cursor.map(|c| c.received_at_ns),
                cursor.map(|c| c.id.0.to_string()),
                limit as i64
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, bool>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            },
        )?;
        let mut result = Vec::new();
        for row in rows {
            let (topic, id, ns, quality, retain, duplicate, len, properties) = row?;
            result.push((
                TopicName::new(topic).map_err(|_| Error::InvalidData("topic"))?,
                MessageMeta {
                    id: MessageId(Uuid::parse_str(&id)?),
                    connection_id: connection,
                    topic_id: TopicId(0),
                    received_at: time(ns)?,
                    qos: parse_qos(quality)?,
                    retain,
                    duplicate,
                    payload_len: u64::try_from(len)
                        .map_err(|_| Error::InvalidData("payload length"))?,
                    properties: properties.map(|s| serde_json::from_str(&s)).transpose()?,
                    payload_state: PayloadState::Archived,
                },
            ));
        }
        Ok(result)
    }
    /// Enumerate persisted topic names in binary order with bounded keyset pages.
    pub fn list_topics(
        &self,
        connection: ConnectionId,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TopicName>, Error> {
        if limit == 0 || limit > 1000 {
            return Err(Error::InvalidData("topic page size must be 1..=1000"));
        }
        let query = if after.is_some() {
            "SELECT topic FROM topics WHERE profile_id=?1 AND topic > ?2 COLLATE BINARY ORDER BY topic COLLATE BINARY LIMIT ?3"
        } else {
            "SELECT topic FROM topics WHERE profile_id=?1 AND ?2 IS NULL ORDER BY topic COLLATE BINARY LIMIT ?3"
        };
        let mut statement = self.connection.prepare(query)?;
        let rows = statement.query_map(
            params![connection.0.to_string(), after, limit as i64],
            |r| r.get::<_, String>(0),
        )?;
        let mut topics = Vec::new();
        for row in rows {
            topics.push(TopicName::new(row?).map_err(|_| Error::InvalidData("topic"))?);
        }
        Ok(topics)
    }
    pub fn logical_bytes(&self) -> Result<u64, Error> {
        let n: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(payload_len),0) FROM archived_messages",
            [],
            |r| r.get(0),
        )?;
        u64::try_from(n).map_err(|_| Error::InvalidData("logical byte count"))
    }
    pub fn prune(&mut self, policy: RetentionPolicy) -> Result<PruneStats, Error> {
        let before = policy.before.map(timestamp).transpose()?;
        let tx = self.connection.transaction()?;
        let (mut count, mut bytes): (i64, i64) = tx.query_row(
            "SELECT COUNT(*),COALESCE(SUM(payload_len),0) FROM archived_messages",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut result = PruneStats::default();
        loop {
            let oldest: Option<(String,String,i64,i64)> = tx.query_row("SELECT id,profile_id,received_at_ns,payload_len FROM archived_messages ORDER BY received_at_ns,id LIMIT 1", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
            let Some((id, profile, ns, len)) = oldest else {
                break;
            };
            let over = policy.max_messages.is_some_and(|v| count as u64 > v)
                || policy.max_logical_bytes.is_some_and(|v| bytes as u64 > v)
                || before.is_some_and(|v| ns < v);
            if !over {
                break;
            }
            tx.execute(
                "INSERT OR REPLACE INTO tombstones(id,profile_id,received_at_ns) VALUES (?1,?2,?3)",
                params![id, profile, ns],
            )?;
            tx.execute("DELETE FROM archived_messages WHERE id=?1", [&id])?;
            count -= 1;
            bytes -= len;
            result.messages += 1;
            result.logical_bytes += len as u64;
        }
        tx.execute("DELETE FROM tombstones WHERE id IN (SELECT id FROM tombstones ORDER BY received_at_ns DESC,id DESC LIMIT -1 OFFSET ?1)", [i64::try_from(policy.max_tombstones).unwrap_or(i64::MAX)])?;
        tx.commit()?;
        Ok(result)
    }
    pub fn clear_connection(&mut self, id: ConnectionId) -> Result<(), Error> {
        let tx = self.connection.transaction()?;
        Self::delete_profile_rows(&tx, "main", id)?;
        tx.commit()?;
        Ok(())
    }

    /// Delete one profile's archive in the caller's transaction without
    /// committing it. The connection must have foreign keys enabled and an
    /// initialized archive attached as `history`.
    pub fn clear_attached_connection(tx: &Transaction<'_>, id: ConnectionId) -> Result<(), Error> {
        Self::delete_profile_rows(tx, "history", id)
    }

    fn delete_profile_rows(
        tx: &Transaction<'_>,
        schema: &'static str,
        id: ConnectionId,
    ) -> Result<(), Error> {
        let key = id.0.to_string();
        tx.execute(
            &format!("DELETE FROM {schema}.tombstones WHERE profile_id=?1"),
            [&key],
        )?;
        tx.execute(
            &format!("DELETE FROM {schema}.profiles WHERE id=?1"),
            [&key],
        )?;
        Ok(())
    }

    /// Clear the entire local archive in one transaction. These profile rows
    /// own archived topics and messages; connection settings are stored separately.
    pub fn clear_all(&mut self) -> Result<(), Error> {
        // SQLite can clear whole table/index trees instead of deleting records
        // individually when neither foreign keys nor triggers require per-row
        // work. Turn off foreign keys only on this short-lived connection:
        // the ordinary archive writer retains its constraint settings even
        // if opening, deleting or committing fails.
        let mut clear =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        clear.pragma_update(None, "foreign_keys", false)?;
        clear.pragma_update(None, "synchronous", "NORMAL")?;
        let tx = clear.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Aggregates are being cleared too. Recreate the aggregate trigger in
        // this transaction so rollback preserves both the archive and its schema.
        // Delete children before parents; all four tables belong to this archive.
        tx.execute_batch(
            "DROP TRIGGER archived_aggregate_delete;
            DELETE FROM tombstones;
            DELETE FROM archived_messages;
            DELETE FROM topics;
            DELETE FROM profiles;",
        )?;
        tx.execute_batch(CREATE_AGGREGATE_DELETE_TRIGGER)?;
        tx.commit()?;
        Ok(())
    }
    pub fn file_sizes(&self) -> Result<FileSizes, Error> {
        fn len(path: &Path, suffix: &str) -> Result<u64, std::io::Error> {
            let mut p = path.as_os_str().to_os_string();
            p.push(suffix);
            match std::fs::metadata(p) {
                Ok(m) => Ok(m.len()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
                Err(e) => Err(e),
            }
        }
        Ok(FileSizes {
            database: len(&self.path, "")?,
            wal: len(&self.path, "-wal")?,
            shm: len(&self.path, "-shm")?,
        })
    }
    pub fn checkpoint(&self) -> Result<(i64, i64, i64), Error> {
        Ok(self
            .connection
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?)
    }
    /// After a quota prune, keep reusable pages when the checkpoint alone
    /// leaves room to grow. Near the limit, compact to return space to the
    /// filesystem and avoid repeating maintenance on the next small write.
    pub fn reclaim_after_prune(&self, file_budget: u64) -> Result<FileSizes, Error> {
        self.checkpoint()?;
        let sizes = self.file_sizes()?;
        if sizes.total() <= file_budget - file_budget / 8 {
            return Ok(sizes);
        }
        self.vacuum()?;
        self.checkpoint()?;
        self.file_sizes()
    }
    /// Explicit, potentially expensive space reclamation; call during idle on the blocking worker.
    pub fn vacuum(&self) -> Result<(), Error> {
        self.connection.execute_batch("VACUUM")?;
        Ok(())
    }
}

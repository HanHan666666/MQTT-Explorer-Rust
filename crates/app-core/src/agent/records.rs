use super::*;

#[derive(Serialize)]
pub struct Connection {
    pub id: ConnectionId,
    pub name: String,
    pub state: &'static str,
}
impl Connection {
    pub(crate) fn new(profile: &ConnectionProfile, state: Option<crate::ConnectionState>) -> Self {
        use crate::ConnectionState;
        Self {
            id: profile.id,
            name: profile.name.clone(),
            state: match state {
                Some(ConnectionState::Connecting) => "connecting",
                Some(ConnectionState::Connected) => "connected",
                Some(ConnectionState::Backoff) => "backoff",
                Some(ConnectionState::Backpressure) => "backpressure",
                _ => "offline",
            },
        }
    }
}

#[derive(Clone)]
pub struct Record {
    pub message_id: MessageId,
    pub connection_id: ConnectionId,
    pub topic: String,
    pub received_at_ns: i64,
    pub qos: u8,
    pub retain: bool,
    pub dup: bool,
    pub payload_len: u64,
}
impl Record {
    pub(crate) fn new(topic: &str, meta: &MessageMeta) -> Self {
        let received_at_ns = timestamp(meta.received_at);
        Self {
            message_id: meta.id,
            connection_id: meta.connection_id,
            topic: topic.into(),
            received_at_ns,
            qos: match meta.qos {
                QoS::AtMostOnce => 0,
                QoS::AtLeastOnce => 1,
                QoS::ExactlyOnce => 2,
            },
            retain: meta.retain,
            dup: meta.duplicate,
            payload_len: meta.payload_len,
        }
    }
}

impl Serialize for Record {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct as _;
        let mut row = serializer.serialize_struct("Record", 10)?;
        row.serialize_field("message_id", &self.message_id)?;
        row.serialize_field("connection_id", &self.connection_id)?;
        row.serialize_field("topic", &self.topic)?;
        row.serialize_field("received_at_ns", &self.received_at_ns)?;
        row.serialize_field("received_at_ns_exact", &self.received_at_ns.to_string())?;
        row.serialize_field("received_at", &rfc3339(self.received_at_ns))?;
        row.serialize_field("qos", &self.qos)?;
        row.serialize_field("retain", &self.retain)?;
        row.serialize_field("dup", &self.dup)?;
        row.serialize_field("payload_len", &self.payload_len)?;
        row.end()
    }
}

pub(crate) fn rfc3339(ns: i64) -> String {
    chrono::DateTime::from_timestamp_nanos(ns).to_rfc3339_opts(chrono::SecondsFormat::Nanos, true)
}

#[derive(Clone, Copy)]
pub(crate) struct HistoryBounds {
    pub time_ns: i64,
    pub message: MessageId,
    pub since_ns: Option<i64>,
    pub limit: usize,
}
impl HistoryBounds {
    pub(crate) fn position(self) -> (std::time::SystemTime, MessageId) {
        (
            UNIX_EPOCH + Duration::from_nanos(self.time_ns as u64),
            self.message,
        )
    }
}
pub(crate) struct HistoryBatch {
    pub generation: Uuid,
    pub records: Vec<Record>,
}
pub(crate) struct TopicBatch {
    pub generation: Uuid,
    pub topics: Vec<TopicSummary>,
}

#[derive(Default)]
pub(crate) struct TopicSummary {
    pub topic: String,
    pub count: u64,
    pub latest: Option<(i64, MessageId)>,
}

impl From<archive_sqlite::repository::TopicAggregate> for TopicSummary {
    fn from(row: archive_sqlite::repository::TopicAggregate) -> Self {
        Self {
            topic: row.topic.as_str().into(),
            count: row.count,
            latest: row.latest.map(|(id, at)| (timestamp(at), id)),
        }
    }
}

impl TopicSummary {
    pub(super) fn as_json(&self) -> Value {
        json!({"topic": self.topic, "latest_message_id": self.latest.map(|(_, id)| id),
            "message_count": self.count, "last_received_at_ns": self.latest.map(|(at, _)| at.to_string()),
            "last_received_at": self.latest.map(|(at, _)| rfc3339(at))})
    }
}

pub(crate) fn archive_history(
    archive: &Repository,
    connection: ConnectionId,
    topic: &TopicName,
    bounds: HistoryBounds,
) -> Result<Vec<Record>, CoreError> {
    let cursor = Cursor {
        received_at_ns: bounds.time_ns,
        id: bounds.message,
    };
    Ok(archive
        .query_page_in_range(
            connection,
            topic,
            TopicId(0),
            Some(&cursor),
            bounds.limit,
            bounds.since_ns,
        )
        .map_err(|_| CoreError::Storage)?
        .messages
        .into_iter()
        .map(|row| Record::new(row.topic.as_str(), &row.meta))
        .collect())
}

pub(crate) fn archived_message(archive: &Repository, id: MessageId) -> Result<Record, CoreError> {
    let row = archive
        .message_metadata(id)
        .map_err(|_| CoreError::Storage)?
        .ok_or(CoreError::NotFound)?;
    Ok(Record::new(row.topic.as_str(), &row.meta))
}

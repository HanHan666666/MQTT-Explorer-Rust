//! Shared online/offline agent read service, with explicit, redacted records.
use crate::{CoreError, CoreHandle, config::ConfigStore, worker::Request as WorkerRequest};
use agent_api::{Code, Decode, Error, Format, Request, timestamp};
use archive_sqlite::repository::{Cursor, PayloadLookup, Repository};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use bytes::Bytes;
use domain::{ConnectionId, ConnectionProfile, MessageId, MessageMeta, QoS, TopicId, TopicName};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub(crate) profile: Box<ConnectionProfile>,
    pub(crate) session: Option<u64>,
    pub(crate) revision: Option<Uuid>,
}

impl Target {
    pub fn id(&self) -> ConnectionId {
        self.profile.id
    }
    pub fn name(&self) -> &str {
        &self.profile.name
    }
    pub fn broker(&self) -> String {
        use domain::Transport;
        match &self.profile.transport {
            Transport::Tcp { host, port } => format!("mqtt://{host}:{port}"),
            Transport::Tls { host, port, .. } => format!("mqtts://{host}:{port}"),
            Transport::WebSocket { url } | Transport::SecureWebSocket { url, .. } => {
                url::Url::parse(url).ok().map_or_else(
                    || "WebSocket".into(),
                    |url| format!("{}{}", url.origin().ascii_serialization(), url.path()),
                )
            }
        }
    }
    pub fn same_profile(&self, other: &Self) -> bool {
        self.profile == other.profile && self.revision == other.revision
    }
}

pub(crate) struct PublishOptions {
    pub topic: TopicName,
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
    pub properties: Option<domain::PublishProperties>,
}

pub async fn target(core: &CoreHandle, id: ConnectionId) -> Result<Target, Error> {
    core.agent_call(|reply| WorkerRequest::AgentTarget(id, reply))
        .await
        .map_err(error)
}

pub async fn execute_control(
    core: &CoreHandle,
    approved: Target,
    request: Request,
) -> Result<Value, Error> {
    request.validate()?;
    let id = approved.id();
    let receipt = match request {
        Request::Connect { connection } if connection == id => {
            core.connect_guarded(id, true, Some(approved)).await?;
            return Ok(json!({"status": "session_requested"}));
        }
        Request::Disconnect { connection } if connection == id => {
            core.disconnect_guarded(id, Some(approved)).await?;
            return Ok(json!({"status": "disconnected"}));
        }
        Request::Publish {
            connection,
            topic,
            payload,
            qos,
            retain,
        } if connection == id => {
            core.publish_guarded(
                id,
                PublishOptions {
                    topic,
                    payload: payload.into(),
                    qos: publish_qos(qos),
                    retain,
                    properties: None,
                },
                Some(approved),
            )
            .await?
        }
        Request::PublishBytes {
            connection,
            topic,
            payload,
            qos,
            retain,
        } if connection == id => {
            core.publish_guarded(
                id,
                PublishOptions {
                    topic,
                    payload: payload.into(),
                    qos: publish_qos(qos),
                    retain,
                    properties: None,
                },
                Some(approved),
            )
            .await?
        }
        Request::ClearRetained { connection, topic } if connection == id => {
            core.publish_guarded(
                id,
                PublishOptions {
                    topic,
                    payload: Bytes::new(),
                    qos: QoS::AtLeastOnce,
                    retain: true,
                    properties: None,
                },
                Some(approved),
            )
            .await?
        }
        _ => {
            return Err(Error::invalid(
                "Wrong control action for the approved profile.",
            ));
        }
    };
    use crate::PublishOutcome;
    match receipt.wait().await {
        PublishOutcome::Sent => Ok(json!({"status": "sent", "broker_acknowledged": false})),
        PublishOutcome::Acknowledged => {
            Ok(json!({"status": "acknowledged", "broker_acknowledged": true}))
        }
        PublishOutcome::NoMatchingSubscribers => {
            Ok(json!({"status": "no_matching_subscribers", "broker_acknowledged": true}))
        }
        PublishOutcome::BrokerRejected(reason) => Err(Error::new(
            Code::Connection,
            format!("The broker rejected the publish (reason {reason})."),
        )),
        PublishOutcome::TimedOut | PublishOutcome::Unconfirmed => Err(Error::new(
            Code::Connection,
            "The publish outcome is unknown. Do not retry automatically.",
        )),
    }
}

fn publish_qos(qos: u8) -> QoS {
    match qos {
        0 => QoS::AtMostOnce,
        1 => QoS::AtLeastOnce,
        _ => QoS::ExactlyOnce,
    }
}

pub fn read_publish_payload(path: &Path) -> Result<Vec<u8>, Error> {
    crate::publish_file::read_bounded(path, agent_api::MAX_WRITE_BYTES).map_err(|cause| {
        let code = match cause.kind() {
            std::io::ErrorKind::InvalidInput => Code::InvalidArguments,
            _ => Code::Io,
        };
        Error::new(code, format!("Cannot read --payload-file: {cause}."))
    })
}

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
    fn as_json(&self) -> Value {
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

pub fn error(error: CoreError) -> Error {
    let code = match error {
        CoreError::Busy => Code::Busy,
        CoreError::AgentDenied => Code::PermissionDenied,
        CoreError::NotFound | CoreError::PayloadExpired => Code::NotFound,
        CoreError::Decode => Code::Decode,
        CoreError::Connection | CoreError::PublishQueue => Code::Connection,
        CoreError::Export | CoreError::Storage => Code::Io,
        _ => Code::Internal,
    };
    Error::new(code, error.to_string())
}

pub async fn connections(core: &CoreHandle) -> Result<Vec<Connection>, Error> {
    core.agent_call(WorkerRequest::AgentCatalog)
        .await
        .map_err(error)
}

pub async fn watch(
    core: &CoreHandle,
    connection: ConnectionId,
    filter: domain::TopicFilter,
    count: usize,
    timeout_ms: u64,
) -> Result<Value, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    let mut receiver = core.agent_events.subscribe();
    let (profiles, subscriptions) = tokio::time::timeout_at(deadline, async {
        let profiles = connections(core).await?;
        let subscriptions = core.subscriptions(connection).await?;
        Ok::<_, Error>((profiles, subscriptions))
    })
    .await
    .map_err(|_| {
        Error::new(
            Code::Busy,
            "The connection state was not available before the watch deadline.",
        )
    })??;
    if !profiles
        .iter()
        .any(|profile| profile.id == connection && profile.state == "connected")
    {
        return Err(Error::new(
            Code::Connection,
            "The profile is not connected.",
        ));
    }
    let (subscriptions, subscription_coverage) = watch_scope(&filter, &subscriptions);
    let mut rows = Vec::new();
    let mut skipped: u64 = 0;
    let mut response_bytes = 0;
    while rows.len() < count {
        match tokio::time::timeout_at(deadline, receiver.recv()).await {
            Ok(Ok(record))
                if record.connection_id == connection
                    && topic_engine::matches_filter(&filter, &record.topic) =>
            {
                let preview = async {
                    match core.payload(record.message_id).await? {
                        PayloadLookup::Present(payload) => {
                            present(&record, payload, Decode::Auto, 1024, Some(&core.decoder)).await
                        }
                        _ => Ok(json!(record)),
                    }
                };
                let Ok(row) = tokio::time::timeout_at(deadline, preview).await else {
                    break;
                };
                let row = row?;
                if !push_row(&mut rows, &mut response_bytes, row) {
                    skipped = skipped.saturating_add(1);
                    break;
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(count))) => {
                skipped = skipped.saturating_add(count)
            }
            _ => break,
        }
    }
    Ok(
        json!({"timed_out": tokio::time::Instant::now() >= deadline, "skipped": skipped, "messages": rows,
        "configured_subscriptions": subscriptions, "subscription_coverage": subscription_coverage}),
    )
}

fn watch_scope(
    filter: &domain::TopicFilter,
    subscriptions: &[domain::Subscription],
) -> (Value, &'static str) {
    let mut filters = Vec::new();
    let mut covered = false;
    let mut used = 0;
    for subscription in subscriptions {
        covered |= covers_filter(&subscription.filter, filter);
        let row = json!(subscription);
        let size = row.to_string().len() + 1;
        if size <= (4096_usize).saturating_sub(used) {
            used += size;
            filters.push(row);
        }
    }
    let truncated = filters.len() < subscriptions.len();
    let status = if covered {
        "covered_by_configured_filter"
    } else {
        "not_covered_by_single_configured_filter"
    };
    (
        json!({"filters": filters, "truncated": truncated, "total": subscriptions.len()}),
        status,
    )
}

fn covers_filter(configured: &domain::TopicFilter, requested: &domain::TopicFilter) -> bool {
    let configured = configured.effective_filter();
    let requested = requested.effective_filter();
    if configured.starts_with('$') != requested.starts_with('$') {
        return false;
    }
    let mut configured = configured.split('/');
    let mut requested = requested.split('/');
    loop {
        match (configured.next(), requested.next()) {
            (Some("#"), _) | (None, None) => return true,
            (Some("+"), Some(level)) if level != "#" => {}
            (Some(left), Some(right)) if left == right => {}
            _ => return false,
        }
    }
}

struct Offline {
    config: Option<ConfigStore>,
    archive: Option<Repository>,
    generation: Uuid,
}
enum Source<'a> {
    Online(&'a CoreHandle),
    Offline(Box<std::sync::Mutex<Offline>>),
}
fn locked(offline: &std::sync::Mutex<Offline>) -> std::sync::MutexGuard<'_, Offline> {
    offline
        .lock()
        .expect("the read-only connection is private to one request")
}
impl Source<'_> {
    fn decoder(&self) -> Option<&decoder::DecoderPool> {
        match self {
            Self::Online(core) => Some(&core.decoder),
            Self::Offline(_) => None,
        }
    }

    async fn connections(&self) -> Result<Vec<Connection>, Error> {
        match self {
            Self::Online(core) => connections(core).await,
            Self::Offline(offline) => {
                locked(offline)
                    .config
                    .as_ref()
                    .map_or(Ok(Vec::new()), |store| {
                        store
                            .profiles()
                            .map(|profiles| {
                                profiles
                                    .iter()
                                    .map(|profile| Connection::new(profile, None))
                                    .collect()
                            })
                            .map_err(|_| error(CoreError::Storage))
                    })
            }
        }
    }
    async fn history(
        &self,
        connection: ConnectionId,
        topic: &TopicName,
        bounds: HistoryBounds,
    ) -> Result<HistoryBatch, Error> {
        match self {
            Self::Online(core) => core
                .agent_call(|reply| {
                    WorkerRequest::AgentHistory(connection, topic.clone(), bounds, reply)
                })
                .await
                .map_err(error),
            Self::Offline(offline) => {
                let offline = locked(offline);
                Ok(HistoryBatch {
                    generation: offline.generation,
                    records: offline
                        .archive
                        .as_ref()
                        .map_or(Ok(Vec::new()), |archive| {
                            archive_history(archive, connection, topic, bounds)
                        })
                        .map_err(error)?,
                })
            }
        }
    }
    async fn topics(
        &self,
        connection: ConnectionId,
        prefix: &str,
        after: &str,
        limit: usize,
    ) -> Result<TopicBatch, Error> {
        match self {
            Self::Online(core) => core
                .agent_call(|reply| {
                    WorkerRequest::AgentTopics(
                        connection,
                        prefix.into(),
                        after.into(),
                        limit,
                        reply,
                    )
                })
                .await
                .map_err(error),
            Self::Offline(offline) => {
                let offline = locked(offline);
                Ok(TopicBatch {
                    generation: offline.generation,
                    topics: offline
                        .archive
                        .as_ref()
                        .map_or(Ok(Vec::new()), |archive| {
                            archive
                                .agent_topic_page(connection, prefix, after, limit)
                                .map(|rows| rows.into_iter().map(TopicSummary::from).collect())
                        })
                        .map_err(|_| error(CoreError::Storage))?,
                })
            }
        }
    }
    async fn message(&self, id: MessageId) -> Result<Record, Error> {
        match self {
            Self::Online(core) => core
                .agent_call(|reply| WorkerRequest::AgentMessage(id, reply))
                .await
                .map_err(error),
            Self::Offline(offline) => archived_message(
                locked(offline)
                    .archive
                    .as_ref()
                    .ok_or_else(|| error(CoreError::NotFound))?,
                id,
            )
            .map_err(error),
        }
    }
    async fn payload(&self, id: MessageId) -> Result<Bytes, Error> {
        let result = match self {
            Self::Online(core) => core.payload(id).await?,
            Self::Offline(offline) => locked(offline)
                .archive
                .as_ref()
                .ok_or_else(|| error(CoreError::NotFound))?
                .payload(id)
                .map_err(|_| CoreError::Storage)?,
        };
        match result {
            PayloadLookup::Present(bytes) => Ok(bytes),
            _ => Err(error(CoreError::NotFound)),
        }
    }
    async fn present(
        &self,
        record: &Record,
        decode: Decode,
        max_bytes: usize,
    ) -> Result<Value, Error> {
        let pool = match self {
            Self::Online(core) => Some(&core.decoder),
            _ => None,
        };
        present(
            record,
            self.payload(record.message_id).await?,
            decode,
            max_bytes,
            pool,
        )
        .await
    }
}

impl From<CoreError> for Error {
    fn from(value: CoreError) -> Self {
        error(value)
    }
}

fn compression(decode: Decode) -> decoder::Compression {
    use decoder::{Codec, Compression};
    match decode {
        Decode::Auto => Compression::Auto,
        Decode::Original => Compression::Original,
        Decode::Gzip => Compression::Codec(Codec::Gzip),
        Decode::Zstd => Compression::Codec(Codec::Zstd),
        Decode::Lz4 => Compression::Codec(Codec::Lz4Frame),
        Decode::Lz4Block => Compression::Codec(Codec::Lz4Block),
    }
}

async fn present(
    record: &Record,
    payload: Bytes,
    decode: Decode,
    max_bytes: usize,
    pool: Option<&decoder::DecoderPool>,
) -> Result<Value, Error> {
    let preview = decode_preview(payload, decode, max_bytes, pool).await?;
    let (encoding, payload, returned_len) = match preview.content {
        decoder::Content::Text(text) => {
            let len = text.len();
            ("utf8", text, len)
        }
        decoder::Content::Bytes(bytes) => ("base64", STANDARD.encode(&bytes), bytes.len()),
    };
    let mut row = json!(record);
    if encoding == "base64" {
        row["payload_base64"] = json!(&payload);
    }
    row["payload"] = json!(payload);
    row["payload_encoding"] = json!(encoding);
    row["truncated"] = json!(returned_len < preview.content_len);
    row["decoded_from"] = json!(preview.decoded_from.map(decoder::Codec::label));
    row["decoded_len"] = json!(preview.decoded_len);
    row["content_len"] = json!(preview.content_len);
    row["returned_len"] = json!(returned_len);
    if let Some(error) = preview.decode_error {
        row["decode_error"] = json!(error.to_string());
    }
    Ok(row)
}

async fn decode_preview(
    payload: Bytes,
    decode: Decode,
    max_bytes: usize,
    pool: Option<&decoder::DecoderPool>,
) -> Result<decoder::PayloadPreview, Error> {
    let limits = decoder::Limits {
        max_input_bytes: 16 * 1024 * 1024,
        max_output_bytes: max_bytes,
    };
    if let Some(pool) = pool {
        pool.payload_preview(payload, compression(decode), limits)
            .await
    } else {
        decoder::payload_preview(&payload, compression(decode), limits)
    }
    .map_err(|err| {
        error(if matches!(err, decoder::DecodeError::Busy) {
            CoreError::Busy
        } else {
            CoreError::Decode
        })
    })
}

#[derive(Serialize, Deserialize)]
struct PageCursor {
    generation: Uuid,
    scope: String,
    received_at_ns: i64,
    message_id: MessageId,
    since_ns: Option<i64>,
    until_ns: Option<i64>,
}

pub async fn online_read(core: &CoreHandle, request: Request) -> Result<Value, Error> {
    read(Source::Online(core), request).await
}

pub fn offline_read(dir: &Path, request: Request) -> Result<Value, Error> {
    request.validate()?;
    if request.online_only() {
        return Err(Error::new(
            Code::AppNotRunning,
            "Open the desktop application first.",
        ));
    }
    if agent_api::ipc::desktop_running(dir).map_err(|_| error(CoreError::Storage))? {
        return Err(Error::new(Code::Busy, "The desktop is starting; retry."));
    }
    let lock_path = dir.join("core.lock");
    let lock = match std::fs::File::options()
        .read(true)
        .write(true)
        .open(lock_path)
    {
        Ok(lock) => {
            lock.try_lock_shared()
                .map_err(|_| Error::new(Code::Busy, "The workspace is open; retry."))?;
            Some(lock)
        }
        Err(err)
            if err.kind() == std::io::ErrorKind::NotFound
                && !dir.join("config.sqlite").exists()
                && !dir.join("history.sqlite").exists() =>
        {
            None
        }
        Err(_) => return Err(error(CoreError::Storage)),
    };
    let config = read_if_present(&dir.join("config.sqlite"), |path| {
        ConfigStore::open_read_only(path)
    })?;
    if !config
        .as_ref()
        .map(|store| store.settings().map(|value| value.agent_enabled))
        .transpose()
        .map_err(|_| error(CoreError::Storage))?
        .unwrap_or(false)
    {
        return Err(Error::new(
            Code::AgentDisabled,
            "Enable Agent Integration in desktop Settings first.",
        ));
    }
    let archive_path = dir.join("history.sqlite");
    let archive = read_if_present(&archive_path, |path| Repository::open_read_only(path))?;
    let modified = std::fs::metadata(&archive_path)
        .and_then(|meta| meta.modified())
        .map(timestamp)
        .unwrap_or(0);
    let generation = Uuid::from_u128(modified as u128);
    let result = futures_lite::future::block_on(read(
        Source::Offline(Box::new(std::sync::Mutex::new(Offline {
            config,
            archive,
            generation,
        }))),
        request,
    ));
    drop(lock);
    result
}

fn read_if_present<T, E>(
    path: &Path,
    open: impl FnOnce(&Path) -> Result<T, E>,
) -> Result<Option<T>, Error> {
    match path.try_exists() {
        Ok(true) => open(path).map(Some).map_err(|_| error(CoreError::Storage)),
        Ok(false) => Ok(None),
        Err(_) => Err(error(CoreError::Storage)),
    }
}

fn push_row(rows: &mut Vec<Value>, used: &mut usize, row: Value) -> bool {
    let size = row.to_string().len() + 1;
    if size > (agent_api::FRAME_LIMIT - 8 * 1024).saturating_sub(*used) {
        return false;
    }
    *used += size;
    rows.push(row);
    true
}

async fn read(source: Source<'_>, request: Request) -> Result<Value, Error> {
    request.validate()?;
    match request {
        Request::Context => Ok(
            json!({ "active_window_id": null, "last_focused_window_id": null, "context_window_id": null, "windows": [] }),
        ),
        Request::Connections => {
            let mut rows = Vec::new();
            let mut used = 0;
            let mut truncated = false;
            for profile in source.connections().await? {
                if !push_row(&mut rows, &mut used, json!(profile)) {
                    truncated = true;
                    break;
                }
            }
            Ok(json!({ "connections": rows, "truncated": truncated }))
        }
        Request::Topics {
            connection,
            prefix,
            limit,
            after,
            depth,
        } => {
            topic_query(
                &source,
                connection,
                prefix.as_deref().unwrap_or(""),
                after.unwrap_or_default(),
                limit,
                TopicQuery::List { depth },
            )
            .await
        }
        Request::Search {
            connection,
            query,
            limit,
            after,
        } => {
            topic_query(
                &source,
                connection,
                "",
                after.unwrap_or_default(),
                limit,
                TopicQuery::Search(query.to_lowercase()),
            )
            .await
        }
        Request::Latest {
            connection,
            filter,
            limit,
            max_bytes,
            after,
            decode,
        } => {
            let prefix = filter_prefix(&filter);
            topic_query(
                &source,
                connection,
                prefix,
                after.unwrap_or_default(),
                limit,
                TopicQuery::Latest {
                    filter: &filter,
                    max_bytes,
                    decode,
                },
            )
            .await
        }
        Request::History {
            connection,
            topic,
            limit,
            max_bytes,
            cursor,
            since_ns,
            until_ns,
            decode,
        } => {
            let scope = format!(
                "{connection_id}/{topic}",
                connection_id = connection.0,
                topic = topic.as_str()
            );
            let scope = scope_digest(&scope);
            let past = cursor
                .as_deref()
                .map(|value| {
                    let bytes = URL_SAFE_NO_PAD
                        .decode(value)
                        .map_err(|_| Error::invalid("Invalid history cursor."))?;
                    serde_json::from_slice::<PageCursor>(&bytes)
                        .map_err(|_| Error::invalid("Invalid history cursor."))
                })
                .transpose()?;
            if past.as_ref().is_some_and(|past| {
                past.scope != scope
                    || past.received_at_ns < 0
                    || until_ns.is_some_and(|value| Some(value) != past.until_ns)
            }) {
                return Err(Error::invalid(
                    "Cursor belongs to a different history query.",
                ));
            }
            let since_ns = past.as_ref().map_or(since_ns, |past| past.since_ns);
            let until_ns = past.as_ref().map_or(until_ns, |past| past.until_ns);
            let bounds = HistoryBounds {
                time_ns: past.as_ref().map_or(
                    until_ns.map_or(i64::MAX, |ns| ns.saturating_add(1)),
                    |past| past.received_at_ns,
                ),
                message: past
                    .as_ref()
                    .map_or(MessageId(Uuid::nil()), |past| past.message_id),
                since_ns,
                limit: limit + 1,
            };
            let batch = source.history(connection, &topic, bounds).await?;
            if past.is_some_and(|past| past.generation != batch.generation) {
                return Err(Error::new(
                    Code::HistoryInvalidated,
                    "History changed; start again without a cursor.",
                ));
            }
            let mut rows = Vec::new();
            let mut last = None;
            let mut used = 0;
            for record in batch.records.iter().take(limit) {
                let row = source.present(record, decode, max_bytes).await?;
                if !push_row(&mut rows, &mut used, row) {
                    break;
                }
                last = Some(record);
            }
            let next = (batch.records.len() > rows.len())
                .then_some(last)
                .flatten()
                .map(|record| {
                    URL_SAFE_NO_PAD.encode(
                        serde_json::to_vec(&PageCursor {
                            generation: batch.generation,
                            scope,
                            received_at_ns: record.received_at_ns,
                            message_id: record.message_id,
                            since_ns,
                            until_ns,
                        })
                        .expect("cursor fields are serializable"),
                    )
                });
            Ok(
                json!({ "history_generation": batch.generation, "messages": rows, "next_cursor": next }),
            )
        }
        Request::Message {
            message_id,
            decode,
            save_to,
            save_decoded_to,
        } => {
            let record = source.message(message_id).await?;
            if let Some(path) = save_decoded_to {
                let payload = source.payload(message_id).await?;
                let mode = compression(decode);
                let expanded = match source.decoder() {
                    Some(pool) => pool.expand_file_payload(payload, mode, 16 * 1024 * 1024).await,
                    None => decoder::expand_for_file(&payload, mode).map_err(Into::into),
                }
                .map_err(|cause| {
                    let code = if matches!(cause, decoder::DecodeError::Busy) {
                        Code::Busy
                    } else {
                        Code::Decode
                    };
                    Error::new(code, cause.to_string())
                })?
                .ok_or_else(|| Error::new(Code::Decode, "No supported compression detected. Select a codec or use --save-to for original bytes."))?;
                let bytes_written = expanded.bytes.len();
                let decoded_from = expanded.codec.label();
                save_payload(&source, path, expanded.bytes.into()).await?;
                Ok(
                    json!({ "message": record, "saved_original": false, "decoded_from": decoded_from, "bytes_written": bytes_written }),
                )
            } else if let Some(path) = save_to {
                let bytes = source.payload(message_id).await?;
                save_payload(&source, path, bytes).await?;
                Ok(json!({ "message": record, "saved_original": true }))
            } else {
                source
                    .present(&record, decode, agent_api::MAX_INLINE_BYTES)
                    .await
            }
        }
        Request::Export {
            connection,
            topic,
            format,
            out,
            decode,
        } => export(&source, connection, topic, format, &out, decode).await,
        _ => Err(Error::new(
            Code::AppNotRunning,
            "This operation requires the running desktop.",
        )),
    }
}

fn scope_digest(scope: &str) -> String {
    use sha2::{Digest, Sha256};
    URL_SAFE_NO_PAD.encode(Sha256::digest(scope.as_bytes()))
}

enum TopicQuery<'a> {
    List {
        depth: Option<usize>,
    },
    Search(String),
    Latest {
        filter: &'a domain::TopicFilter,
        max_bytes: usize,
        decode: Decode,
    },
}

fn filter_prefix(filter: &domain::TopicFilter) -> &str {
    let filter = filter.effective_filter();
    if let Some(parent) = filter.strip_suffix("/#")
        && !parent.contains('+')
    {
        return parent;
    }
    filter.split(['+', '#']).next().unwrap_or_default()
}

async fn topic_query(
    source: &Source<'_>,
    connection: ConnectionId,
    prefix: &str,
    after: String,
    limit: usize,
    query: TopicQuery<'_>,
) -> Result<Value, Error> {
    let batch = source.topics(connection, prefix, &after, 101).await?;
    let mut rows = Vec::new();
    let mut scanned = 0;
    let mut bytes = 0;
    let mut after = None;
    let mut branches = std::collections::BTreeMap::<&str, (usize, u64, Option<i64>)>::new();
    for topic in batch.topics.iter().take(100) {
        if rows.len() == limit {
            break;
        }
        let branch = match query {
            TopicQuery::List { depth: Some(depth) } => Some(
                topic
                    .topic
                    .match_indices('/')
                    .nth(depth - 1)
                    .map_or(topic.topic.as_str(), |(end, _)| &topic.topic[..end]),
            ),
            _ => None,
        };
        let row = match &query {
            TopicQuery::List { .. } => Some(topic.as_json()),
            TopicQuery::Search(needle) => {
                let matched = if topic.topic.to_lowercase().contains(needle) {
                    true
                } else if let Some((_, id)) = topic.latest {
                    let bytes = source.payload(id).await?;
                    let preview = decode_preview(
                        bytes,
                        Decode::Auto,
                        agent_api::MAX_INLINE_BYTES,
                        source.decoder(),
                    )
                    .await?;
                    matches!(preview.content, decoder::Content::Text(text) if text.to_lowercase().contains(needle))
                } else {
                    false
                };
                matched.then(|| topic.as_json())
            }
            TopicQuery::Latest {
                filter,
                max_bytes,
                decode,
            } => {
                if let Some((_, id)) = topic.latest
                    && topic_engine::matches_filter(filter, &topic.topic)
                {
                    let record = source.message(id).await?;
                    Some(source.present(&record, *decode, *max_bytes).await?)
                } else {
                    None
                }
            }
        };
        let branch_bytes = branch
            .filter(|key| !branches.contains_key(key))
            .map_or(0, |key| json!(key).to_string().len() + 160);
        let cursor_bytes = if batch.topics.len() > scanned + 1 {
            json!(&topic.topic).to_string().len()
        } else {
            0
        };
        let mut page_bytes = bytes + branch_bytes + cursor_bytes;
        let fits = match row {
            Some(row) => push_row(&mut rows, &mut page_bytes, row),
            None => page_bytes <= agent_api::FRAME_LIMIT - 8 * 1024,
        };
        if !fits {
            if scanned == 0 {
                return Err(Error::invalid(
                    "A topic exceeds the response budget; narrow the query, omit --depth, or reduce --max-bytes.",
                ));
            }
            break;
        }
        bytes = page_bytes - cursor_bytes;
        if let Some(branch) = branch {
            let totals = branches.entry(branch).or_default();
            totals.0 += 1;
            totals.1 = totals.1.saturating_add(topic.count);
            totals.2 = totals.2.max(topic.latest.map(|(at, _)| at));
        }
        scanned += 1;
        after = Some(topic.topic.as_str());
    }
    let next = if batch.topics.len() > scanned {
        after
    } else {
        None
    };
    let mut output = json!({"history_generation": batch.generation, "next_after": next});
    output[if matches!(query, TopicQuery::Latest { .. }) {
        "messages"
    } else {
        "topics"
    }] = json!(rows);
    if let TopicQuery::List { depth: Some(depth) } = query {
        output["branch_depth"] = json!(depth);
        output["branches_scope"] = json!("page");
        output["branches"] = json!(branches.into_iter().map(|(branch, (topics, messages, at))| json!({"prefix": branch, "topic_count": topics, "message_count": messages, "last_received_at_ns": at.map(|at| at.to_string())})).collect::<Vec<_>>());
    }
    Ok(output)
}

fn new_file(path: &str) -> Result<std::fs::File, Error> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| error(CoreError::Export))
}

async fn save_payload(source: &Source<'_>, path: String, bytes: Bytes) -> Result<(), Error> {
    if matches!(source, Source::Offline(_)) {
        return write_payload(&path, &bytes);
    }
    tokio::task::spawn_blocking(move || write_payload(&path, &bytes))
        .await
        .map_err(|_| error(CoreError::Export))?
}

fn write_payload(path: &str, bytes: &[u8]) -> Result<(), Error> {
    new_file(path)?
        .write_all(bytes)
        .map_err(|_| error(CoreError::Export))
}

async fn export(
    source: &Source<'_>,
    connection: ConnectionId,
    topic: TopicName,
    format: Format,
    out: &str,
    decode: Decode,
) -> Result<Value, Error> {
    let format = match format {
        Format::Csv => crate::ExportFormat::Csv,
        Format::Jsonl => crate::ExportFormat::Jsonl,
    };
    let compression = compression(decode);
    let stats = match source {
        Source::Online(core) => {
            let topic_id = core.topic_id(connection, topic).await?;
            core.export_history(connection, topic_id, out.into(), format, compression)
                .await?
        }
        Source::Offline(offline) => {
            let offline = locked(offline);
            let archive = offline.archive.as_ref().ok_or(CoreError::NotFound)?;
            if archive
                .topic_count(connection, &topic)
                .map_err(|_| CoreError::Storage)?
                == 0
            {
                return Err(error(CoreError::NotFound));
            }
            let mut writer = crate::worker::history_export::ExportWriter::open(
                Path::new(out),
                format,
                compression,
            )?;
            let mut cursor = None;
            loop {
                let page = archive
                    .query_page(connection, &topic, TopicId(0), cursor.as_ref(), 100)
                    .map_err(|_| CoreError::Storage)?;
                for row in page.messages {
                    let PayloadLookup::Present(bytes) = archive
                        .payload(row.meta.id)
                        .map_err(|_| CoreError::Storage)?
                    else {
                        return Err(error(CoreError::Export));
                    };
                    writer.append(row.topic.as_str(), &row.meta, &bytes)?;
                }
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            writer.finish()?
        }
    };
    Ok(
        json!({"messages": stats.export.messages, "bytes": stats.export.bytes, "decode_fallbacks": stats.decode_fallbacks}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{Subscription, TopicFilter};

    #[test]
    fn watch_reports_configured_coverage_even_when_filter_list_is_truncated() {
        let first = Subscription {
            filter: TopicFilter::new(format!("devices/{}", "a".repeat(4096))).unwrap(),
            qos: QoS::AtMostOnce,
        };
        let broad = Subscription {
            filter: TopicFilter::new("$share/group/devices/+/status/#").unwrap(),
            qos: QoS::AtLeastOnce,
        };
        let watch = first.filter.clone();
        let subscriptions = [first, broad];
        let (configured, coverage) = watch_scope(&watch, &subscriptions);
        assert_eq!(coverage, "covered_by_configured_filter");
        assert_eq!(configured["total"], 2);
        assert_eq!(configured["truncated"], true);
        assert_eq!(configured["filters"].as_array().unwrap().len(), 1);

        let unrestricted = TopicFilter::new("#").unwrap();
        let system = TopicFilter::new("$SYS/#").unwrap();
        assert!(!covers_filter(&unrestricted, &system));
        assert!(covers_filter(&system, &system));
        let parent = TopicFilter::new("devices/a/status").unwrap();
        assert!(covers_filter(&subscriptions[1].filter, &parent));
        let all_devices = TopicFilter::new("devices/#").unwrap();
        for configured in [&subscriptions[..], &[]] {
            assert_eq!(
                watch_scope(&all_devices, configured).1,
                "not_covered_by_single_configured_filter"
            );
        }
    }
}

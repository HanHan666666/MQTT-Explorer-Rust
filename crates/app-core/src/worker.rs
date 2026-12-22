use crate::MemoryProfile;
use crate::config::{AppSettings, ConfigStore, CredentialVault, OsCredentialVault, TopicOrder};
use archive_sqlite::repository::{ArchiveRecord, PayloadLookup, Repository};
use bytes::Bytes;
use domain::{
    ConnectionId, ConnectionProfile, CredentialReference, MessageId, MessageMeta, PayloadState,
    QoS, Subscription, TopicFilter, TopicId, TopicName, Transport,
};
use message_store::{HotStore, StoragePolicy};
use session_manager::{SecretConnectOptions, SessionHandle, SessionManager, State};
use std::{
    collections::{HashMap, VecDeque},
    num::NonZeroUsize,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch};
use topic_engine::{Limits as TopicLimits, RowOrder, TopicTrie};
mod agent_permissions;
mod agent_queries;
mod archive;
mod connections;
mod dispatch;
mod handle;
mod history;
pub(crate) mod history_export;
mod preferences;
mod topics;

pub const MAX_CHART_SAMPLE_BYTES: usize = 4 * 1024;
pub const LIST_PREVIEW_BATCH: usize = 32;
const LIST_PREVIEW_INPUT: usize = 16 * 1024;
const LIST_PREVIEW_EXPANDED: usize = 64 * 1024;
const PREVIEW_PREFIX: usize = 129;

#[derive(Clone, Copy)]
pub(crate) enum ListPreviewSize {
    Short,
    Wide,
}

impl ListPreviewSize {
    fn prefix_bytes(self) -> usize {
        match self {
            Self::Short => PREVIEW_PREFIX,
            Self::Wide => 2048,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ListPreviewKey {
    pub message: MessageId,
    pub compression: decoder::Compression,
}

type ListPreviewInput = Option<(Bytes, u64)>;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("MQTT_EXPLORER_RUST_MEMORY_MODE must be auto, standard or compact")]
    InvalidMemoryMode,
    #[error("this data directory is already open in another process")]
    DirectoryInUse,
    #[error("another window changed the same preference; review its latest value and retry")]
    PreferenceConflict,
    #[error(
        "the saved connection or subscriptions changed in another window; reopen the editor before saving"
    )]
    ProfileConflict,
    #[error("application worker is busy")]
    Busy,
    #[error("application worker stopped")]
    Stopped,
    #[error("Agent control is disabled, or the approved profile or session changed.")]
    AgentDenied,
    #[error("configuration operation failed")]
    Configuration,
    #[error("storage operation failed or capacity exhausted")]
    Storage,
    #[error("{reason} (SQLite code {sqlite_code}). Pending messages: {pending}.")]
    ArchiveWrite {
        reason: &'static str,
        sqlite_code: i32,
        pending: usize,
    },
    #[error("connection operation failed")]
    Connection,
    #[error("the filter was saved locally, but the broker update failed: {0}")]
    FilterUpdate(#[source] session_manager::Error),
    #[error("publish could not be queued; check the connection and try again")]
    PublishQueue,
    #[error("credential operation failed")]
    Credential,
    #[error("item not found")]
    NotFound,
    #[error("payload expired from local archive retention")]
    PayloadExpired,
    #[error("decoder operation failed")]
    Decode,
    #[error("choose a new file in a writable folder and retry; a partial file may remain")]
    Export,
    #[error("unable to read publish file; select a regular file no larger than 16 MiB")]
    Import,
}

/// Returned once the client's request queue admits a publish.
pub struct PublishReceipt {
    notice: session_manager::PublishReceipt,
    runtime: tokio::runtime::Handle,
}

impl PublishReceipt {
    /// Stop waiting after ten seconds. A timeout does not cancel the publish.
    pub async fn wait(self) -> session_manager::PublishOutcome {
        let result = {
            // The UI polls this future on GPUI rather than on a Tokio thread.
            let _entered = self.runtime.enter();
            tokio::time::timeout(Duration::from_secs(10), self.notice.wait())
        };
        result
            .await
            .unwrap_or(session_manager::PublishOutcome::TimedOut)
    }
}
#[derive(Clone, Debug)]
pub struct ConnectionSummary {
    pub id: ConnectionId,
    pub state: State,
    pub authentication_rejected: bool,
    pub persistent_session_unavailable: bool,
    pub qos0_dropped: u64,
    pub unacknowledged_rejected: u64,
    pub oversized: u64,
    pub invalid_messages: u64,
    pub subscription_errors: u64,
    pub request_errors: u64,
    pub reconnects: u64,
    pub received_messages: u64,
    pub received_bytes: u64,
    pub queue_count: usize,
    pub queue_capacity: usize,
    pub queue_high_water: usize,
    pub inflight_bytes: usize,
    pub inflight_bytes_high_water: usize,
}
#[derive(Clone, Debug)]
pub struct TopicRow {
    pub id: TopicId,
    pub name: String,
    pub count: u64,
    /// Topics with a nonempty latest value in this branch, including this node.
    pub subtopics: usize,
    /// Retained and unarchived messages at this node and all descendants.
    pub subtree_messages: u64,
    pub last_received_at: Option<SystemTime>,
    /// Bounded, single-line preview of the latest direct message payload.
    pub preview: Option<String>,
    /// Latest nonempty direct value for an on-demand list summary.
    /// Identify it by message so a delayed result cannot replace a newer value.
    pub preview_message: Option<MessageId>,
    pub depth: usize,
    pub has_children: bool,
    pub expanded: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopicStats {
    pub messages: u64,
    pub topics_with_payload: usize,
    pub subtree_messages: u64,
}
impl From<&TopicRow> for TopicStats {
    fn from(row: &TopicRow) -> Self {
        Self {
            messages: row.count,
            topics_with_payload: row.subtopics,
            subtree_messages: row.subtree_messages,
        }
    }
}
fn topic_payload_preview(prefix: &[u8], payload_len: u64) -> String {
    payload_summary(prefix, payload_len, ListPreviewSize::Short)
}

fn payload_summary(prefix: &[u8], payload_len: u64, size: ListPreviewSize) -> String {
    printable_payload_preview(prefix, payload_len, size)
        .unwrap_or_else(|| format!("[binary: {payload_len} B]"))
}

fn printable_payload_preview(
    prefix: &[u8],
    payload_len: u64,
    size: ListPreviewSize,
) -> Option<String> {
    let (max_bytes, max_chars) = match size {
        ListPreviewSize::Short => (PREVIEW_PREFIX - 1, 96),
        ListPreviewSize::Wide => (size.prefix_bytes(), 512),
    };
    let available = prefix.len().min(max_bytes);
    let visible = &prefix[..available];
    let text = match std::str::from_utf8(visible) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() && payload_len > available as u64 => {
            std::str::from_utf8(&visible[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return None,
    };
    if text
        .chars()
        .any(|ch| ch.is_control() && !ch.is_whitespace())
    {
        return None;
    }
    let mut result = String::new();
    let mut chars = text.chars();
    for ch in chars.by_ref().take(max_chars) {
        result.push(if ch.is_whitespace() { ' ' } else { ch });
    }
    if chars.next().is_some() || payload_len > available as u64 {
        result.push('…');
    }
    Some(result)
}

fn list_payload_preview(
    payload: &[u8],
    len: u64,
    mode: decoder::Compression,
    size: ListPreviewSize,
) -> String {
    // The archive may return only a prefix. Never feed a partial stream into a codec.
    if mode != decoder::Compression::Original
        && len == payload.len() as u64
        && payload.len() <= LIST_PREVIEW_INPUT
        && let Ok(value) = decoder::preview_bounded_value(
            payload,
            decoder::Format::Utf8,
            mode,
            decoder::Limits {
                max_input_bytes: LIST_PREVIEW_INPUT,
                max_output_bytes: size.prefix_bytes(),
            },
            LIST_PREVIEW_EXPANDED,
        )
        && matches!(value.source, decoder::ValueSource::Decompressed { .. })
        && value.format == decoder::Format::Utf8
        && let decoder::Content::Text(text) = value.preview.content
        && let Some(summary) = printable_payload_preview(
            text.as_bytes(),
            value.preview.total_input_bytes as u64,
            size,
        )
    {
        return summary;
    }
    payload_summary(payload, len, size)
}
fn row_order(order: TopicOrder) -> RowOrder {
    match order {
        TopicOrder::Default => RowOrder::Default,
        TopicOrder::Alphabetical => RowOrder::Alphabetical,
        TopicOrder::Messages => RowOrder::Messages,
        TopicOrder::Topics => RowOrder::Topics,
    }
}
#[derive(Clone, Debug)]
pub struct HistoryCursor {
    pub received_at: SystemTime,
    pub id: MessageId,
}
pub struct HistoryPage {
    pub messages: Vec<MessageMeta>,
    pub next: Option<HistoryCursor>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuotaLevel {
    Normal,
    Warning,
    Critical,
}
/// Cumulative archive batch attempts since the core was opened.
#[derive(Clone, Copy, Debug, Default)]
pub struct ArchiveMetrics {
    pub batches: u64,
    pub failed_batches: u64,
    pub records: u64,
    pub total_micros: u64,
    pub max_micros: u64,
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// Changes only after a committed workspace-wide history clear.
    pub history_generation: u64,
    pub preferences: Arc<AppSettings>,
    pub memory_profile: MemoryProfile,
    pub profiles: Vec<ConnectionProfile>,
    pub connections: Vec<ConnectionSummary>,
    pub topics: Arc<[TopicRow]>,
    pub topic_start: usize,
    pub topic_total: usize,
    pub topics_truncated: bool,
    pub searching_values: bool,
    /// The selected node may be outside the current topic window or search.
    pub selected_topic_stats: Option<TopicStats>,
    pub messages: Vec<MessageMeta>,
    pub messages_truncated: bool,
    /// Resolved topic names for the bounded message page, including collapsed branches.
    pub message_topics: HashMap<TopicId, String>,
    pub hot_bytes: usize,
    pub archive_bytes: u64,
    pub archive_metrics: ArchiveMetrics,
    /// Legacy diagnostic; the application no longer enforces an archive quota.
    pub quota_level: QuotaLevel,
    /// Legacy diagnostic; the application no longer prunes history automatically.
    pub evicted_messages: u64,
    pub degraded: bool,
}
pub struct TopicRows {
    pub rows: Arc<[TopicRow]>,
    pub start: usize,
    pub total: usize,
    /// Only search results can be truncated. Browsing exposes the full index.
    pub truncated: bool,
    pub searching_values: bool,
}
pub const TOPIC_WINDOW_SIZE: usize = 500;
const LIVE_ARCHIVE_ROWS: usize = 500;
const LIVE_ARCHIVE_BYTES: usize = 1024 * 1024;

// Opt-in diagnostics for local performance probes. No topic names or payloads.
fn topic_timing_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os(crate::TOPIC_TIMING_ENV).is_some())
}
#[derive(Clone, Copy, Debug)]
pub enum ExportFormat {
    Jsonl,
    Csv,
}
#[derive(Clone, Copy, Debug)]
pub struct ExportStats {
    pub messages: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct HistoryExportStats {
    pub export: ExportStats,
    /// Recognized or explicitly selected codec attempts that kept the wire bytes.
    pub decode_fallbacks: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShutdownProgress {
    pub saved: usize,
    pub total: usize,
}

type Reply<T> = oneshot::Sender<Result<T, CoreError>>;
pub(crate) struct ProfileEdit {
    original: Option<ConnectionProfile>,
    original_filters: Vec<Subscription>,
    filters: Vec<Subscription>,
    clear_password: bool,
}

fn save_profile(
    config: &mut ConfigStore,
    vault: &impl CredentialVault,
    mut profile: ConnectionProfile,
    password: Option<&str>,
    edit: Option<&ProfileEdit>,
) -> Result<ConnectionProfile, CoreError> {
    if let Some(edit) = edit {
        let current = config
            .profile(profile.id)
            .map_err(|_| CoreError::Configuration)?;
        let filters = config
            .subscriptions(profile.id)
            .map_err(|_| CoreError::Configuration)?;
        if current != edit.original || filters != edit.original_filters {
            return Err(CoreError::ProfileConflict);
        }
    }
    let staged = if edit.is_some_and(|edit| edit.clear_password) {
        profile.password = None;
        None
    } else if let Some(secret) = password.filter(|secret| !secret.is_empty()) {
        let reference = CredentialReference(uuid::Uuid::new_v4().to_string());
        vault
            .set(&reference, secret)
            .map_err(|_| CoreError::Credential)?;
        profile.password = Some(reference.clone());
        Some(reference)
    } else {
        if profile.password.is_none() {
            profile.password = config
                .profile(profile.id)
                .map_err(|_| CoreError::Configuration)?
                .and_then(|old| old.password);
        }
        None
    };
    if config
        .save_profile(&profile, edit.map(|edit| edit.filters.as_slice()))
        .is_err()
    {
        if let Some(reference) = staged
            && vault.delete(&reference).is_err()
        {
            eprintln!("Could not remove an unused broker credential after a failed profile save");
        }
        return Err(CoreError::Configuration);
    }
    Ok(profile)
}

pub(crate) enum Request {
    Profiles(Reply<Vec<ConnectionProfile>>),
    Upsert(
        ConnectionProfile,
        Option<String>,
        Option<Box<ProfileEdit>>,
        Reply<ConnectionProfile>,
    ),
    Delete(ConnectionId, Reply<()>),
    Settings(Reply<AppSettings>),
    SetSettings(Option<AppSettings>, AppSettings, Reply<AppSettings>),
    Connect(ConnectionId, bool, Option<crate::agent::Target>, Reply<()>),
    Disconnect(ConnectionId, Option<crate::agent::Target>, Reply<()>),
    Subscriptions(ConnectionId, Reply<Vec<Subscription>>),
    ReplaceSubscriptions(ConnectionId, Vec<Subscription>, Reply<()>),
    Subscribe(ConnectionId, Subscription, OwnedSemaphorePermit, Reply<()>),
    Unsubscribe(ConnectionId, TopicFilter, OwnedSemaphorePermit, Reply<()>),
    Publish(
        ConnectionId,
        TopicName,
        Bytes,
        QoS,
        bool,
        Option<domain::PublishProperties>,
        OwnedSemaphorePermit,
        OwnedSemaphorePermit,
        Option<crate::agent::Target>,
        Reply<session_manager::PublishReceipt>,
    ),
    Snapshot(
        Arc<uuid::Uuid>,
        Option<ConnectionId>,
        Option<TopicId>,
        String,
        usize,
        bool,
        Reply<Snapshot>,
    ),
    TopicWindow(
        Arc<uuid::Uuid>,
        ConnectionId,
        String,
        usize,
        Reply<TopicRows>,
    ),
    RevealTopic(
        Arc<uuid::Uuid>,
        ConnectionId,
        TopicId,
        Reply<(usize, TopicRows)>,
    ),
    Expand(Arc<uuid::Uuid>, ConnectionId, TopicId, bool, Reply<()>),
    ExpandAndRead(
        Arc<uuid::Uuid>,
        ConnectionId,
        TopicId,
        Option<bool>,
        usize,
        String,
        Option<Instant>,
        Reply<TopicRows>,
    ),
    TopicId(ConnectionId, TopicName, Reply<TopicId>),
    TopicNode(ConnectionId, String, Reply<TopicId>),
    History(
        ConnectionId,
        TopicId,
        Option<HistoryCursor>,
        usize,
        Reply<HistoryPage>,
    ),
    TopicHead(ConnectionId, TopicId, u64, Reply<HistoryPage>),
    Payload(MessageId, Reply<PayloadLookup>),
    AgentCatalog(Reply<Vec<crate::agent::Connection>>),
    AgentTarget(ConnectionId, Reply<crate::agent::Target>),
    AgentHistory(
        ConnectionId,
        TopicName,
        crate::agent::HistoryBounds,
        Reply<crate::agent::HistoryBatch>,
    ),
    AgentTopics(
        ConnectionId,
        String,
        String,
        usize,
        Reply<crate::agent::TopicBatch>,
    ),
    AgentMessage(MessageId, Reply<crate::agent::Record>),
    MessagePreviews(Vec<MessageId>, Reply<Vec<Option<String>>>),
    ListPreviewInputs(
        Vec<ListPreviewKey>,
        ListPreviewSize,
        Reply<Vec<ListPreviewInput>>,
    ),
    ExportPage(
        ConnectionId,
        Option<TopicId>,
        Option<HistoryCursor>,
        Reply<Vec<(String, MessageMeta)>>,
    ),
    Ingest(
        ConnectionId,
        u64,
        session_manager::ReceivedEnvelope,
        oneshot::Sender<(bool, session_manager::ReceivedEnvelope)>,
    ),
    Clear(ConnectionId, Reply<()>),
    ClearAllHistory(Reply<u64>),
    Flush(Reply<()>),
    Shutdown(Option<watch::Sender<Option<ShutdownProgress>>>, Reply<()>),
}
struct PayloadOwner {
    bytes: Bytes,
    _permit: OwnedSemaphorePermit,
}
impl AsRef<[u8]> for PayloadOwner {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}
struct Owner {
    stop: tokio::sync::watch::Sender<bool>,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.stop.send_replace(true);
    }
}
#[derive(Clone)]
pub struct CoreHandle {
    view: Arc<uuid::Uuid>,
    tx: mpsc::Sender<Request>,
    pub(crate) decoder: decoder::DecoderPool,
    pub(crate) agent_events: tokio::sync::broadcast::Sender<crate::agent::Record>,
    publish_budget: Arc<Semaphore>,
    runtime: tokio::runtime::Handle,
    _owner: Arc<Owner>,
    requests: Arc<Semaphore>,
    decode_slots: Arc<Semaphore>,
    chart_sample_slot: Arc<Semaphore>,
    list_preview_slot: Arc<Semaphore>,
    read_budget: Arc<Semaphore>,
    export_slot: Arc<Semaphore>,
}

struct BrowseView {
    window: std::sync::Weak<uuid::Uuid>,
    revision: Option<u64>,
    rows: topic_engine::VisibleRowIndex,
}

/// Archived payloads are immutable. Key by message so a topic's new latest value
/// never reuses its old preview. Share this bounded cache across window views.
#[derive(Default)]
struct TopicPreviews {
    values: HashMap<(ConnectionId, MessageId), (String, bool)>,
    insertion_order: VecDeque<(ConnectionId, MessageId)>,
}

impl TopicPreviews {
    const CAPACITY: usize = 8 * TOPIC_WINDOW_SIZE;

    fn get(&self, connection: ConnectionId, message: MessageId) -> Option<(&str, bool)> {
        self.values
            .get(&(connection, message))
            .map(|(text, has_payload)| (text.as_str(), *has_payload))
    }

    fn insert(&mut self, key: (ConnectionId, MessageId), preview: String, has_payload: bool) {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.values.entry(key) {
            entry.insert((preview, has_payload));
            self.insertion_order.push_back(key);
            if self.insertion_order.len() > Self::CAPACITY
                && let Some(oldest) = self.insertion_order.pop_front()
            {
                self.values.remove(&oldest);
            }
        }
    }

    fn clear_connection(&mut self, connection: ConnectionId) {
        self.values.retain(|(id, _), _| *id != connection);
        self.insertion_order.retain(|(id, _)| *id != connection);
    }
}

struct Worker {
    config: ConfigStore,
    archive: Repository,
    hot: HotStore,
    memory_profile: MemoryProfile,
    history_generation: u64,
    settings: AppSettings,
    tries: HashMap<ConnectionId, TopicTrie>,
    visible: HashMap<(uuid::Uuid, ConnectionId), BrowseView>,
    topic_previews: TopicPreviews,
    searches: HashMap<
        uuid::Uuid,
        (
            std::sync::Weak<uuid::Uuid>,
            crate::topic_search::TopicSearch,
        ),
    >,
    preferences: Arc<AppSettings>,
    sessions: SessionManager,
    handles: HashMap<ConnectionId, SessionHandle>,
    connected_profiles: HashMap<ConnectionId, ConnectionProfile>,
    profile_revisions: HashMap<ConnectionId, uuid::Uuid>,
    generations: HashMap<ConnectionId, u64>,
    next_generation: u64,
    sender: mpsc::WeakSender<Request>,
    runtime: tokio::runtime::Runtime,
    degraded: bool,
    export_slot: Arc<Semaphore>,
    archive_metrics: ArchiveMetrics,
    received: HashMap<ConnectionId, (u64, u64)>,
    tree_revisions: HashMap<ConnectionId, u64>,
    pending_hydration: std::collections::HashSet<ConnectionId>,
    agent_events: tokio::sync::broadcast::Sender<crate::agent::Record>,
    agent_generation: uuid::Uuid,
    // Drop last, after SQLite connections close. The OS also releases it on crash.
    _directory_lock: std::fs::File,
}
impl Worker {
    fn open(
        dir: PathBuf,
        sender: mpsc::WeakSender<Request>,
        runtime: tokio::runtime::Runtime,
        export_slot: Arc<Semaphore>,
        initialize_profiles: bool,
        agent_events: tokio::sync::broadcast::Sender<crate::agent::Record>,
    ) -> Result<Self, CoreError> {
        let memory_profile = MemoryProfile::startup()?;
        std::fs::create_dir_all(&dir).map_err(|_| CoreError::Storage)?;
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("core.lock"))
            .map_err(|_| CoreError::Storage)?;
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::WouldBlock => CoreError::DirectoryInUse,
            std::fs::TryLockError::Error(_) => CoreError::Storage,
        })?;
        let mut config =
            ConfigStore::open(dir.join("config.sqlite")).map_err(|_| CoreError::Configuration)?;
        let settings = config.settings().map_err(|_| CoreError::Configuration)?;
        let hot = Self::hot_store(memory_profile, &settings)?;
        let history_path = dir.join("history.sqlite");
        let archive = match memory_profile {
            MemoryProfile::Standard => Repository::open(&history_path),
            MemoryProfile::Compact => Repository::open_with_cache_mib(
                &history_path,
                std::num::NonZeroU16::new(8).expect("compact page cache is nonzero"),
            ),
        }
        .map_err(|_| CoreError::Storage)?;
        config
            .attach_history(&history_path)
            .map_err(|_| CoreError::Storage)?;
        if initialize_profiles
            && let Err(error) = crate::onboarding::initialize(&mut config, &OsCredentialVault, &dir)
        {
            eprintln!("Could not initialize desktop connection profiles: {error}");
        }
        Ok(Self {
            config,
            archive,
            hot,
            memory_profile,
            history_generation: 0,
            preferences: Arc::new(settings.clone()),
            settings,
            _directory_lock: lock,
            tries: HashMap::new(),
            visible: HashMap::new(),
            topic_previews: TopicPreviews::default(),
            searches: HashMap::new(),
            sessions: SessionManager::new(NonZeroUsize::new(10).unwrap()),
            handles: HashMap::new(),
            connected_profiles: HashMap::new(),
            profile_revisions: HashMap::new(),
            generations: HashMap::new(),
            next_generation: 0,
            sender,
            runtime,
            degraded: false,
            export_slot,
            archive_metrics: ArchiveMetrics::default(),
            received: HashMap::new(),
            tree_revisions: HashMap::new(),
            pending_hydration: std::collections::HashSet::new(),
            agent_events,
            agent_generation: uuid::Uuid::new_v4(),
        })
    }
    fn hot_store(profile: MemoryProfile, settings: &AppSettings) -> Result<HotStore, CoreError> {
        HotStore::new(StoragePolicy {
            hot_bytes: usize::try_from(profile.hot_bytes(settings))
                .map_err(|_| CoreError::Configuration)?,
            hard_payload_bytes: usize::try_from(settings.max_payload_bytes)
                .map_err(|_| CoreError::Configuration)?,
            metadata_count: usize::try_from(profile.metadata_count(settings))
                .map_err(|_| CoreError::Configuration)?,
            read_cache_bytes: usize::try_from(profile.read_cache_bytes(settings))
                .map_err(|_| CoreError::Configuration)?,
            // Match the archive repository's bounded transaction row limit.
            archive_batch_count: 500,
            archive_batch_bytes: 4 * 1024 * 1024,
        })
        .map_err(|_| CoreError::Configuration)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::VaultError;
    use domain::ProtocolVersion;
    use std::sync::Mutex;

    #[derive(Default)]
    struct TestVault(Mutex<HashMap<String, String>>);

    impl CredentialVault for TestVault {
        fn set(&self, reference: &CredentialReference, secret: &str) -> Result<(), VaultError> {
            self.0
                .lock()
                .unwrap()
                .insert(reference.0.clone(), secret.to_owned());
            Ok(())
        }

        fn get(&self, reference: &CredentialReference) -> Result<Option<String>, VaultError> {
            Ok(self.0.lock().unwrap().get(&reference.0).cloned())
        }

        fn delete(&self, reference: &CredentialReference) -> Result<(), VaultError> {
            self.0.lock().unwrap().remove(&reference.0);
            Ok(())
        }
    }

    #[test]
    fn password_replacement_keeps_the_old_credential_if_config_refuses_the_edit() {
        let path = std::env::temp_dir().join(format!("mqtt-password-{}.db", uuid::Uuid::new_v4()));
        let vault = TestVault::default();
        let old_reference = CredentialReference("old-reference".into());
        let other_reference = CredentialReference("other-reference".into());
        vault.set(&old_reference, "old-password").unwrap();
        vault.set(&other_reference, "other-password").unwrap();
        let original = ConnectionProfile {
            id: ConnectionId::new(),
            name: "original".into(),
            protocol: ProtocolVersion::V5,
            client_id: "fixture".into(),
            transport: Transport::Tcp {
                host: "localhost".into(),
                port: 1883,
            },
            username: Some("fixture".into()),
            password: Some(old_reference.clone()),
            proxy: None,
            keep_alive_seconds: 30,
            validate_certificate: true,
            inactive_tls: None,
            clean_start: true,
            session_expiry_seconds: None,
            will: None,
        };
        let unrelated = ConnectionProfile {
            id: ConnectionId::new(),
            name: "unrelated".into(),
            password: Some(other_reference.clone()),
            ..original.clone()
        };
        let edited = ConnectionProfile {
            name: "renamed".into(),
            ..original.clone()
        };
        let edit = ProfileEdit {
            original: Some(original.clone()),
            original_filters: Vec::new(),
            filters: Vec::new(),
            clear_password: false,
        };
        {
            let mut config = ConfigStore::open(&path).unwrap();
            config.upsert_profile(&original).unwrap();
            config.upsert_profile(&unrelated).unwrap();
            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch(
                    "CREATE TRIGGER refuse_password_edit BEFORE UPDATE ON profiles \
                     BEGIN SELECT RAISE(ABORT, 'test refusal'); END;",
                )
                .unwrap();
            assert!(matches!(
                save_profile(
                    &mut config,
                    &vault,
                    edited.clone(),
                    Some("new-password"),
                    Some(&edit),
                ),
                Err(CoreError::Configuration)
            ));
        }
        {
            let mut config = ConfigStore::open(&path).unwrap();
            assert_eq!(config.profile(original.id).unwrap(), Some(original.clone()));
            assert_eq!(config.profile(unrelated.id).unwrap(), Some(unrelated));
            assert!(vault.get(&old_reference).unwrap().as_deref() == Some("old-password"));
            assert!(vault.get(&other_reference).unwrap().as_deref() == Some("other-password"));
            assert_eq!(
                vault.0.lock().unwrap().len(),
                2,
                "discard the staged credential"
            );

            rusqlite::Connection::open(&path)
                .unwrap()
                .execute_batch("DROP TRIGGER refuse_password_edit;")
                .unwrap();
            let saved = save_profile(
                &mut config,
                &vault,
                edited,
                Some("new-password"),
                Some(&edit),
            )
            .unwrap();
            let saved_reference = saved.password.as_ref().unwrap();
            assert_ne!(saved_reference, &old_reference);
            assert!(vault.get(saved_reference).unwrap().as_deref() == Some("new-password"));
            assert!(vault.get(&old_reference).unwrap().as_deref() == Some("old-password"));
            assert_eq!(config.profile(saved.id).unwrap(), Some(saved));
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn topic_preview_cache_is_bounded_and_scoped_to_the_archived_message() {
        let mut cache = TopicPreviews::default();
        let connection = ConnectionId::new();
        let unrelated = ConnectionId::new();
        let old = MessageId::new();
        let shared = MessageId::new();
        cache.insert((connection, old), "old".into(), false);
        cache.insert((unrelated, old), "unrelated".into(), false);
        assert_eq!(cache.get(connection, shared), None);
        cache.insert((connection, shared), "current".into(), true);
        for _ in 0..TopicPreviews::CAPACITY - 2 {
            cache.insert((connection, MessageId::new()), "recent".into(), false);
        }
        assert_eq!(cache.values.len(), TopicPreviews::CAPACITY);
        assert_eq!(cache.get(connection, old), None);
        assert_eq!(cache.get(connection, shared), Some(("current", true)));

        cache.clear_connection(connection);
        assert_eq!(cache.get(connection, shared), None);
        assert_eq!(cache.get(unrelated, old), Some(("unrelated", false)));
    }
}

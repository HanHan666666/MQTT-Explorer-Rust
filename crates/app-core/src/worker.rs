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
mod agent_queries;

pub const MAX_CHART_SAMPLE_BYTES: usize = 4 * 1024;
pub const LIST_PREVIEW_BATCH: usize = 32;
const LIST_PREVIEW_INPUT: usize = 16 * 1024;
const LIST_PREVIEW_EXPANDED: usize = 64 * 1024;
const PREVIEW_PREFIX: usize = 129;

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
    /// Latest direct value if it fits the list decoder's input budget.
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
    printable_payload_preview(prefix, payload_len)
        .unwrap_or_else(|| format!("[binary: {payload_len} B]"))
}

fn printable_payload_preview(prefix: &[u8], payload_len: u64) -> Option<String> {
    const MAX_BYTES: usize = 128;
    const MAX_CHARS: usize = 96;
    let available = prefix.len().min(MAX_BYTES);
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
    for ch in chars.by_ref().take(MAX_CHARS) {
        result.push(if ch.is_whitespace() { ' ' } else { ch });
    }
    if chars.next().is_some() || payload_len > available as u64 {
        result.push('…');
    }
    Some(result)
}

fn eligible_list_message(id: MessageId, len: u64) -> Option<MessageId> {
    (len > 0 && len <= LIST_PREVIEW_INPUT as u64).then_some(id)
}

fn list_payload_preview(payload: &[u8], len: u64, mode: decoder::Compression) -> String {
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
                max_output_bytes: PREVIEW_PREFIX,
            },
            LIST_PREVIEW_EXPANDED,
        )
        && matches!(value.source, decoder::ValueSource::Decompressed { .. })
        && value.format == decoder::Format::Utf8
        && let decoder::Content::Text(text) = value.preview.content
        && let Some(summary) =
            printable_payload_preview(text.as_bytes(), value.preview.total_input_bytes as u64)
    {
        return summary;
    }
    topic_payload_preview(payload, len)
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
    ListPreviewInputs(Vec<ListPreviewKey>, Reply<Vec<ListPreviewInput>>),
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
impl CoreHandle {
    pub fn default_directory() -> Result<PathBuf, CoreError> {
        let dirs = directories::ProjectDirs::from("org", crate::APP_SLUG, crate::APP_NAME)
            .ok_or(CoreError::Configuration)?;
        Ok(dirs.data_dir().to_path_buf())
    }
    pub fn open_default() -> Result<Self, CoreError> {
        Self::open(Self::default_directory()?)
    }
    /// Share sessions and storage, but keep each window's filtered tree independent.
    pub fn for_window(&self) -> Self {
        Self {
            view: Arc::new(uuid::Uuid::new_v4()),
            ..self.clone()
        }
    }
    /// Startup opens databases on a newly created worker. Invoke away from the UI thread.
    pub fn open(data_dir: PathBuf) -> Result<Self, CoreError> {
        Self::open_with_profile_setup(data_dir, false)
    }
    pub fn open_desktop(data_dir: PathBuf) -> Result<Self, CoreError> {
        Self::open_with_profile_setup(data_dir, true)
    }
    fn open_with_profile_setup(
        data_dir: PathBuf,
        initialize_profiles: bool,
    ) -> Result<Self, CoreError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|_| CoreError::Stopped)?;
        let decoder =
            decoder::DecoderPool::new(2, 72 * 1024 * 1024).map_err(|_| CoreError::Decode)?;
        let runtime_handle = runtime.handle().clone();
        let export_slot = Arc::new(Semaphore::new(1));
        let worker_export_slot = export_slot.clone();
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let (agent_events, _) = tokio::sync::broadcast::channel(128);
        let worker_events = agent_events.clone();
        let (tx, rx) = mpsc::channel(128);
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let sender = tx.downgrade();
        std::thread::Builder::new()
            .name("mqtt-core".into())
            .spawn(move || {
                let result = Worker::open(
                    data_dir,
                    sender,
                    runtime,
                    worker_export_slot,
                    initialize_profiles,
                    worker_events,
                );
                match result {
                    Ok(mut worker) => {
                        let _ = ready_tx.send(Ok(()));
                        let shutdown = worker.run(rx, stop_rx);
                        // Release SQLite connections and the runtime before
                        // reporting that shutdown is complete.
                        drop(worker);
                        if let Some((reply, result)) = shutdown {
                            let _ = reply.send(result);
                        }
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                    }
                }
            })
            .map_err(|_| CoreError::Stopped)?;
        ready_rx.recv().map_err(|_| CoreError::Stopped)??;
        Ok(Self {
            view: Arc::new(uuid::Uuid::new_v4()),
            tx,
            decoder,
            agent_events,
            publish_budget: Arc::new(Semaphore::new(32 * 1024 * 1024)),
            runtime: runtime_handle,
            _owner: Arc::new(Owner { stop }),
            requests: Arc::new(Semaphore::new(128)),
            decode_slots: Arc::new(Semaphore::new(2)),
            chart_sample_slot: Arc::new(Semaphore::new(1)),
            list_preview_slot: Arc::new(Semaphore::new(1)),
            read_budget: Arc::new(Semaphore::new(32 * 1024 * 1024)),
            export_slot,
        })
    }
    fn admission(&self) -> Result<OwnedSemaphorePermit, CoreError> {
        self.requests
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)
    }
    fn send(&self, req: Request) -> Result<(), CoreError> {
        self.tx.try_send(req).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => CoreError::Busy,
            mpsc::error::TrySendError::Closed(_) => CoreError::Stopped,
        })
    }
    pub(crate) async fn agent_call<T>(
        &self,
        request: impl FnOnce(Reply<T>) -> Request,
    ) -> Result<T, CoreError> {
        let _admission = self.admission()?;
        let (send, receive) = oneshot::channel();
        self.send(request(send))?;
        receive.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn profiles(&self) -> Result<Vec<ConnectionProfile>, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Profiles(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn upsert_profile_with_password(
        &self,
        p: ConnectionProfile,
        password: Option<String>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Upsert(p, password, None, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?.map(|_| ())
    }
    /// Reject a stale editor before touching credentials or persistent configuration.
    pub async fn save_profile_edit(
        &self,
        profile: ConnectionProfile,
        password: Option<String>,
        original: Option<ConnectionProfile>,
        original_filters: Vec<Subscription>,
        filters: Vec<Subscription>,
    ) -> Result<ConnectionProfile, CoreError> {
        self.save_profile_edit_with_password_clear(
            profile,
            password,
            original,
            original_filters,
            filters,
            false,
        )
        .await
    }
    /// Save an editor draft and optionally detach its saved broker password.
    pub async fn save_profile_edit_with_password_clear(
        &self,
        profile: ConnectionProfile,
        password: Option<String>,
        original: Option<ConnectionProfile>,
        original_filters: Vec<Subscription>,
        filters: Vec<Subscription>,
        clear_password: bool,
    ) -> Result<ConnectionProfile, CoreError> {
        let _admission = self.admission()?;
        if clear_password && password.as_ref().is_some_and(|s| !s.is_empty()) {
            return Err(CoreError::Credential);
        }
        for set in [&original_filters, &filters] {
            if set.len() > crate::config::MAX_SUBSCRIPTIONS
                || set
                    .iter()
                    .map(|sub| sub.filter.as_str().len())
                    .sum::<usize>()
                    > crate::config::MAX_JSON_BYTES
            {
                return Err(CoreError::Configuration);
            }
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::Upsert(
            profile,
            password,
            Some(Box::new(ProfileEdit {
                original,
                original_filters,
                filters,
                clear_password,
            })),
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn delete_profile(&self, id: ConnectionId) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Delete(id, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn settings(&self) -> Result<AppSettings, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Settings(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn set_settings(&self, s: AppSettings) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::SetSettings(None, s, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?.map(|_| ())
    }
    pub async fn save_preferences(
        &self,
        base: AppSettings,
        edited: AppSettings,
    ) -> Result<AppSettings, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::SetSettings(Some(base), edited, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn connect(&self, id: ConnectionId) -> Result<(), CoreError> {
        self.request_connect(id, false).await
    }
    /// Start or join a session for the connection editor. A new session does not
    /// retry until it has successfully connected once.
    pub async fn connect_interactive(&self, id: ConnectionId) -> Result<(), CoreError> {
        self.request_connect(id, true).await
    }
    async fn request_connect(&self, id: ConnectionId, interactive: bool) -> Result<(), CoreError> {
        self.connect_guarded(id, interactive, None).await
    }
    pub(crate) async fn connect_guarded(
        &self,
        id: ConnectionId,
        interactive: bool,
        target: Option<crate::agent::Target>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Connect(id, interactive, target, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn disconnect(&self, id: ConnectionId) -> Result<(), CoreError> {
        self.disconnect_guarded(id, None).await
    }
    pub(crate) async fn disconnect_guarded(
        &self,
        id: ConnectionId,
        target: Option<crate::agent::Target>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Disconnect(id, target, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// List the saved desired subscriptions, including when the profile is disconnected.
    /// Broker acceptance is reported separately in session status.
    pub async fn subscriptions(&self, id: ConnectionId) -> Result<Vec<Subscription>, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Subscriptions(id, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Atomically replaces the saved desired subscriptions. An active session
    /// is unchanged. Saved filters are sent on a fresh session. A resumed MQTT
    /// 3.1.1 session also reconciles subscriptions recorded for this profile.
    /// Rejection leaves saved filters unchanged.
    pub async fn replace_subscriptions(
        &self,
        id: ConnectionId,
        subscriptions: Vec<Subscription>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        // Bound queued request memory before handing the vector to the worker.
        if subscriptions.len() > crate::config::MAX_SUBSCRIPTIONS {
            return Err(CoreError::Configuration);
        }
        if subscriptions
            .iter()
            .try_fold(0usize, |bytes, sub| {
                bytes.checked_add(sub.filter.as_str().len())
            })
            .is_none_or(|bytes| bytes > crate::config::MAX_JSON_BYTES)
        {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::ReplaceSubscriptions(id, subscriptions, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn subscribe(
        &self,
        id: ConnectionId,
        filter: TopicFilter,
        qos: QoS,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Subscribe(
            id,
            Subscription { filter, qos },
            self.requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn unsubscribe(
        &self,
        id: ConnectionId,
        filter: TopicFilter,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Unsubscribe(
            id,
            filter,
            self.requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn publish(
        &self,
        id: ConnectionId,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
    ) -> Result<(), CoreError> {
        self.publish_with_properties(id, topic, payload, qos, retain, None)
            .await
    }
    /// Queue a publish with optional MQTT 5 properties through the session actor.
    pub async fn publish_with_properties(
        &self,
        id: ConnectionId,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<(), CoreError> {
        self.publish_tracked(id, topic, payload, qos, retain, properties)
            .await
            .map(|_| ())
    }

    /// Request removal of the retained payload on one exact broker topic.
    /// A receipt distinguishes queue admission from a QoS 1 PUBACK.
    pub async fn clear_retained(
        &self,
        id: ConnectionId,
        topic: TopicName,
    ) -> Result<PublishReceipt, CoreError> {
        self.publish_tracked(id, topic, Bytes::new(), QoS::AtLeastOnce, true, None)
            .await
    }

    pub async fn publish_tracked(
        &self,
        id: ConnectionId,
        topic: TopicName,
        payload: Bytes,
        qos: QoS,
        retain: bool,
        properties: Option<domain::PublishProperties>,
    ) -> Result<PublishReceipt, CoreError> {
        self.publish_guarded(
            id,
            crate::agent::PublishOptions {
                topic,
                payload,
                qos,
                retain,
                properties,
            },
            None,
        )
        .await
    }

    pub(crate) async fn publish_guarded(
        &self,
        id: ConnectionId,
        options: crate::agent::PublishOptions,
        target: Option<crate::agent::Target>,
    ) -> Result<PublishReceipt, CoreError> {
        let crate::agent::PublishOptions {
            topic,
            payload,
            qos,
            retain,
            properties,
        } = options;
        let _admission = self.admission()?;
        if payload.len() > 16 * 1024 * 1024 {
            return Err(CoreError::Storage);
        }
        let permit = self
            .publish_budget
            .clone()
            .try_acquire_many_owned(payload.len() as u32)
            .map_err(|_| CoreError::Busy)?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Publish(
            id,
            topic,
            payload,
            qos,
            retain,
            properties,
            permit,
            self.requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?,
            target,
            tx,
        ))?;
        Ok(PublishReceipt {
            notice: rx.await.map_err(|_| CoreError::Stopped)??,
            runtime: self.runtime.clone(),
        })
    }
    pub async fn snapshot(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
    ) -> Result<Snapshot, CoreError> {
        self.snapshot_at(id, topic, search, 0).await
    }
    pub async fn snapshot_at(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
        start: usize,
    ) -> Result<Snapshot, CoreError> {
        self.snapshot_with_history(id, topic, search, start, true)
            .await
    }

    /// Refresh a desktop workspace. Without a selected topic, neither Value
    /// nor History uses the broker-wide message page.
    pub async fn workspace_snapshot_at(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
        start: usize,
    ) -> Result<Snapshot, CoreError> {
        self.snapshot_with_history(id, topic, search, start, topic.is_some())
            .await
    }

    async fn snapshot_with_history(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: String,
        start: usize,
        include_history: bool,
    ) -> Result<Snapshot, CoreError> {
        let _admission = self.admission()?;
        if search.len() > 65535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::Snapshot(
            self.view.clone(),
            id,
            topic,
            search,
            start,
            include_history,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn topic_window(
        &self,
        id: ConnectionId,
        search: String,
        start: usize,
    ) -> Result<TopicRows, CoreError> {
        let _admission = self.admission()?;
        if search.len() > 65535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicWindow(
            self.view.clone(),
            id,
            search,
            start,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn expand_topic(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: bool,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Expand(self.view.clone(), id, topic, expanded, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Return the ordinary tree page containing the selected search result.
    pub async fn reveal_topic(
        &self,
        id: ConnectionId,
        topic: TopicId,
    ) -> Result<(usize, TopicRows), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::RevealTopic(self.view.clone(), id, topic, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Apply an expansion change and return only the bounded tree rows, without
    /// polling profiles, history, or storage statistics again. `None` toggles
    /// the worker's current state rather than using a potentially stale UI row.
    pub async fn expand_topic_rows(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
    ) -> Result<TopicRows, CoreError> {
        self.expand_topic_rows_at(id, topic, expanded, 0).await
    }
    pub async fn expand_topic_rows_at(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
        start: usize,
    ) -> Result<TopicRows, CoreError> {
        self.expand_filtered_topic_rows_at(id, topic, expanded, start, String::new())
            .await
    }
    pub async fn expand_filtered_topic_rows_at(
        &self,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
        start: usize,
        search: String,
    ) -> Result<TopicRows, CoreError> {
        let _admission = self.admission()?;
        if search.len() > 65535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::ExpandAndRead(
            self.view.clone(),
            id,
            topic,
            expanded,
            start,
            search,
            topic_timing_enabled().then(Instant::now),
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Resolve an existing terminal topic, restoring its archive index if needed.
    pub async fn topic_id(&self, id: ConnectionId, topic: TopicName) -> Result<TopicId, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicId(id, topic, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Resolve a breadcrumb path without requiring a message at that level.
    pub async fn topic_node(&self, id: ConnectionId, path: String) -> Result<TopicId, CoreError> {
        let _admission = self.admission()?;
        if path.len() > 65_535 {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicNode(id, path, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn history(
        &self,
        id: ConnectionId,
        topic: TopicId,
        cursor: Option<HistoryCursor>,
        limit: usize,
    ) -> Result<HistoryPage, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::History(id, topic, cursor, limit, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }

    /// Fetch the selected topic's latest value and its comparison reference.
    /// Runtime topic IDs can be reused after a workspace history clear.
    pub async fn topic_head(
        &self,
        connection: ConnectionId,
        topic: TopicId,
        history_generation: u64,
    ) -> Result<HistoryPage, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::TopicHead(
            connection,
            topic,
            history_generation,
            tx,
        ))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Read a regular file asynchronously as raw publish bytes, up to 16 MiB.
    /// The shared read budget remains reserved until all returned clones drop.
    pub async fn read_publish_file(&self, path: PathBuf) -> Result<Bytes, CoreError> {
        let admission = self.admission()?;
        let permit = self
            .read_budget
            .clone()
            .try_acquire_many_owned(crate::publish_file::MAX_PUBLISH_FILE_BYTES as u32)
            .map_err(|_| CoreError::Busy)?;
        self.runtime
            .spawn_blocking(move || {
                let _admission = admission;
                let bytes = crate::publish_file::read_publish_file(&path)?;
                Ok(Bytes::from_owner(PayloadOwner {
                    bytes,
                    _permit: permit,
                }))
            })
            .await
            .map_err(|_| CoreError::Stopped)?
    }
    pub async fn payload(&self, id: MessageId) -> Result<PayloadLookup, CoreError> {
        let _admission = self.admission()?;
        // Reserve a full maximum payload before the worker performs a cold read.
        let permit = self
            .read_budget
            .clone()
            .try_acquire_many_owned(16 * 1024 * 1024)
            .map_err(|_| CoreError::Busy)?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Payload(id, tx))?;
        match rx.await.map_err(|_| CoreError::Stopped)?? {
            PayloadLookup::Present(bytes) => {
                Ok(PayloadLookup::Present(Bytes::from_owner(PayloadOwner {
                    bytes,
                    _permit: permit,
                })))
            }
            other => Ok(other),
        }
    }
    /// Fetch small, single-line previews for the visible rows in History.
    /// This is independent of periodic snapshots and never loads a full cold payload.
    pub async fn message_previews(
        &self,
        ids: Vec<MessageId>,
    ) -> Result<Vec<Option<String>>, CoreError> {
        let _admission = self.admission()?;
        if ids.len() > LIST_PREVIEW_BATCH {
            return Err(CoreError::Configuration);
        }
        let (tx, rx) = oneshot::channel();
        self.send(Request::MessagePreviews(ids, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }

    /// Prepare ordered, single-line summaries for a visible slice. All windows
    /// share one lane, separate from Value and charts, with no work in snapshots.
    pub async fn decoded_list_previews(
        &self,
        keys: Vec<ListPreviewKey>,
    ) -> Result<Vec<Option<String>>, CoreError> {
        if keys.len() > LIST_PREVIEW_BATCH {
            return Err(CoreError::Configuration);
        }
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let _admission = self.admission()?;
        let lane = self
            .list_preview_slot
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CoreError::Stopped)?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::ListPreviewInputs(keys.clone(), tx))?;
        let inputs = rx.await.map_err(|_| CoreError::Stopped)??;
        self.runtime
            .spawn_blocking(move || {
                // Keep the lane until the batch actually finishes, even if its view goes away.
                let _lane = lane;
                inputs
                    .into_iter()
                    .zip(keys)
                    .map(|(input, key)| {
                        input.map(|(bytes, len)| list_payload_preview(&bytes, len, key.compression))
                    })
                    .collect()
            })
            .await
            .map_err(|_| CoreError::Decode)
    }
    pub async fn decode(
        &self,
        id: MessageId,
        format: decoder::Format,
    ) -> Result<decoder::Preview, CoreError> {
        let slot = self
            .decode_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        let data = match self.payload(id).await? {
            PayloadLookup::Present(b) => b,
            PayloadLookup::Expired => return Err(CoreError::PayloadExpired),
            PayloadLookup::Unknown => return Err(CoreError::NotFound),
        };
        let pool = self.decoder.clone();
        {
            let _permit = self
                .requests
                .clone()
                .try_acquire_owned()
                .map_err(|_| CoreError::Busy)?;
            self.runtime
                .spawn(async move {
                    let _permit = _permit;
                    let _slot = slot;
                    let bytes = tokio::task::spawn_blocking(move || data.to_vec())
                        .await
                        .map_err(|_| CoreError::Decode)?;
                    pool.decode(
                        bytes,
                        format,
                        decoder::Limits {
                            max_input_bytes: 16 * 1024 * 1024,
                            max_output_bytes: 1024 * 1024,
                        },
                    )
                    .await
                    .map_err(|_| CoreError::Decode)
                })
                .await
                .map_err(|_| CoreError::Stopped)?
        }
    }
    /// Prepare a selected Value view without changing the archived MQTT bytes.
    pub async fn preview_value(
        &self,
        id: MessageId,
        format: decoder::Format,
        compression: decoder::Compression,
    ) -> Result<decoder::ValuePreview, CoreError> {
        let slot = self
            .decode_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        self.preview_with_limits(
            id,
            format,
            compression,
            decoder::Limits {
                max_input_bytes: 16 * 1024 * 1024,
                max_output_bytes: 1024 * 1024,
            },
            usize::MAX,
            slot,
        )
        .await
    }

    /// Chart samples must fit the same small limit before and after expansion.
    pub async fn preview_chart_sample(
        &self,
        id: MessageId,
        compression: decoder::Compression,
    ) -> Result<decoder::ValuePreview, CoreError> {
        // Share one background lane across all cards and windows. Wait before
        // claiming a payload read permit so a batch of charts cannot fill it.
        let slot = self
            .chart_sample_slot
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| CoreError::Stopped)?;
        self.preview_with_limits(
            id,
            decoder::Format::Utf8,
            compression,
            decoder::Limits {
                max_input_bytes: MAX_CHART_SAMPLE_BYTES,
                max_output_bytes: MAX_CHART_SAMPLE_BYTES,
            },
            MAX_CHART_SAMPLE_BYTES,
            slot,
        )
        .await
    }

    async fn preview_with_limits(
        &self,
        id: MessageId,
        format: decoder::Format,
        compression: decoder::Compression,
        limits: decoder::Limits,
        max_expanded: usize,
        slot: OwnedSemaphorePermit,
    ) -> Result<decoder::ValuePreview, CoreError> {
        let payload = match self.payload(id).await? {
            PayloadLookup::Present(bytes) => bytes,
            PayloadLookup::Expired => return Err(CoreError::PayloadExpired),
            PayloadLookup::Unknown => return Err(CoreError::NotFound),
        };
        let pool = self.decoder.clone();
        self.runtime
            .spawn(async move {
                let _slot = slot;
                pool.preview_bounded_value(payload, format, compression, limits, max_expanded)
                    .await
                    .map_err(|error| match error {
                        decoder::DecodeError::Busy => CoreError::Busy,
                        _ => CoreError::Decode,
                    })
            })
            .await
            .map_err(|_| CoreError::Stopped)?
    }

    /// Exports full payloads to a newly created file; errors may leave a partial file.
    pub async fn export_messages(
        &self,
        connection: ConnectionId,
        topic: Option<TopicId>,
        destination: PathBuf,
        format: ExportFormat,
    ) -> Result<ExportStats, CoreError> {
        self.export_with_compression(
            connection,
            topic,
            destination,
            format,
            decoder::Compression::Original,
        )
        .await
        .map(|stats| stats.export)
    }

    /// Export complete history for one topic using the window's chosen codec.
    pub async fn export_history(
        &self,
        connection: ConnectionId,
        topic: TopicId,
        destination: PathBuf,
        format: ExportFormat,
        compression: decoder::Compression,
    ) -> Result<HistoryExportStats, CoreError> {
        self.export_with_compression(connection, Some(topic), destination, format, compression)
            .await
    }

    async fn export_with_compression(
        &self,
        connection: ConnectionId,
        topic: Option<TopicId>,
        destination: PathBuf,
        format: ExportFormat,
        compression: decoder::Compression,
    ) -> Result<HistoryExportStats, CoreError> {
        let slot = self
            .export_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        let handle = self.clone();
        let (tx, rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("mqtt-export".into())
            .spawn(move || {
                let result = export_file(
                    &handle,
                    connection,
                    topic,
                    destination,
                    format,
                    compression,
                    &tx,
                );
                drop(slot);
                let _ = tx.send(result);
            })
            .map_err(|_| CoreError::Export)?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Clears history already processed by the worker. Connected sessions can
    /// add queued or new messages immediately after this operation.
    pub async fn clear_history(&self, id: ConnectionId) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Clear(id, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Clears all processed local history and returns the new history generation.
    /// Queued and newly received messages can still arrive on active sessions.
    pub async fn clear_all_history(&self) -> Result<u64, CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::ClearAllHistory(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    pub async fn flush(&self) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Flush(tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
    /// Stop reception and flush before releasing the worker. If the archive
    /// refuses a write, the worker and pending messages remain available for
    /// recovery; callers may correct the storage problem and retry.
    pub async fn shutdown(&self) -> Result<(), CoreError> {
        self.request_shutdown(None).await
    }

    /// Reports the pending message count and subsequent committed batches.
    /// The caller can initialize the channel with `None` until shutdown starts.
    pub async fn shutdown_with_progress(
        &self,
        progress: watch::Sender<Option<ShutdownProgress>>,
    ) -> Result<(), CoreError> {
        self.request_shutdown(Some(progress)).await
    }

    async fn request_shutdown(
        &self,
        progress: Option<watch::Sender<Option<ShutdownProgress>>>,
    ) -> Result<(), CoreError> {
        let _admission = self.admission()?;
        let (tx, rx) = oneshot::channel();
        self.send(Request::Shutdown(progress, tx))?;
        rx.await.map_err(|_| CoreError::Stopped)?
    }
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
            .map(|(text, can_decode)| (text.as_str(), *can_decode))
    }

    fn insert(&mut self, key: (ConnectionId, MessageId), preview: String, can_decode: bool) {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.values.entry(key) {
            entry.insert((preview, can_decode));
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
    // A shared trie changes once, but each window reconciles its own expansion
    // choices on demand. Reading window A must not mark window B up to date.
    fn invalidate_tree(&mut self, id: ConnectionId) {
        let revision = self.tree_revisions.entry(id).or_default();
        *revision = revision.wrapping_add(1);
    }
    fn prepare_browse_view(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: ConnectionId,
    ) -> Result<(), CoreError> {
        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
        let revision = self.tree_revisions.get(&id).copied().unwrap_or_default();
        let view = self
            .visible
            .entry((**window, id))
            .or_insert_with(|| BrowseView {
                window: Arc::downgrade(window),
                revision: None,
                rows: topic_engine::VisibleRowIndex::new(trie),
            });
        if view.revision == Some(revision) {
            return Ok(());
        }
        view.rows
            .refresh_with_preferences(
                trie,
                row_order(self.settings.topic_order),
                self.settings.auto_expand_limit as usize,
            )
            .map_err(|_| CoreError::Storage)?;
        view.revision = Some(revision);
        Ok(())
    }
    // The archive maintains one aggregate per topic, so hydration visits topic
    // metadata in bounded pages rather than reading messages or payloads.
    // Propagation costs O(sum of topic depths), bounded by trie capacity.
    fn hydrate_aggregates(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        self.pending_hydration.insert(id);
        self.trie(id)?.reset_message_aggregates();
        let mut after = None;
        loop {
            let page = self
                .archive
                .topic_aggregates(id, after.as_deref(), 500)
                .map_err(|_| CoreError::Storage)?;
            if page.is_empty() {
                break;
            }
            after = page.last().map(|row| row.topic.as_str().to_owned());
            let done = page.len() < 500;
            let trie = self.tries.get_mut(&id).ok_or(CoreError::Storage)?;
            for aggregate in page {
                let topic = trie
                    .ensure(&aggregate.topic)
                    .map_err(|_| CoreError::Storage)?;
                let latest = aggregate
                    .latest
                    .map(|(message, at)| (message, at, aggregate.latest_has_payload));
                trie.add_message_aggregate(topic, aggregate.count, latest)
                    .map_err(|_| CoreError::Storage)?;
            }
            if done {
                break;
            }
        }
        let trie = self.tries.get_mut(&id).ok_or(CoreError::Storage)?;
        let mut pending_error = false;
        self.hot.visit_unarchived_metadata(|meta| {
            if meta.connection_id == id {
                pending_error |= trie
                    .record_existing(
                        meta.topic_id,
                        meta.id,
                        meta.received_at,
                        meta.payload_len > 0,
                    )
                    .is_err();
            }
        });
        if pending_error {
            return Err(CoreError::Storage);
        }
        self.invalidate_tree(id);
        self.pending_hydration.remove(&id);
        Ok(())
    }
    fn apply_tree_settings(&mut self, previous: &AppSettings) {
        let expand_changed = previous.auto_expand_limit != self.settings.auto_expand_limit;
        if !expand_changed && previous.topic_order == self.settings.topic_order {
            return;
        }
        if expand_changed {
            for view in self.visible.values_mut() {
                view.rows.reset_auto_expansion();
            }
        }
        let ids: Vec<_> = self.tries.keys().copied().collect();
        for id in ids {
            self.invalidate_tree(id);
        }
    }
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
    fn clear_all_history(&mut self) -> Result<u64, CoreError> {
        // Exclude an export for the whole operation: it reads multiple pages
        // and must not see a partially cleared history or recycled topic IDs.
        let _slot = self
            .export_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        let replacement = Self::hot_store(self.memory_profile, &self.settings)?;
        self.archive.clear_all().map_err(|_| CoreError::Storage)?;

        // Leave pending messages and caches intact if the archive rejects the
        // write. Once committed, drop all processed messages, including ones
        // that were still hot. Session actors and preferences stay in place.
        self.hot = replacement;
        self.tries.clear();
        self.visible.clear();
        self.searches.clear();
        self.topic_previews = TopicPreviews::default();
        self.tree_revisions.clear();
        self.pending_hydration.clear();
        self.degraded = false;
        self.history_generation = self.history_generation.wrapping_add(1);
        Ok(self.history_generation)
    }
    fn trie(&mut self, id: ConnectionId) -> Result<&mut TopicTrie, CoreError> {
        if !self.tries.contains_key(&id) && self.tries.len() >= 10 {
            // Topic IDs in an export remain valid until the export finishes.
            if self.export_slot.available_permits() == 0 {
                return Err(CoreError::Busy);
            }
            let idle = self
                .tries
                .keys()
                .copied()
                .find(|candidate| !self.handles.contains_key(candidate))
                .ok_or(CoreError::Busy)?;
            // Hot metadata uses the old topic IDs. Persist it before dropping
            // that index, then reload it from the archive if needed later.
            self.flush_all()?;
            self.hot
                .clear_connection(idle)
                .map_err(|_| CoreError::Storage)?;
            self.tries.remove(&idle);
            self.clear_tree_views(idle);
            self.pending_hydration.remove(&idle);
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = self.tries.entry(id) {
            let trie = TopicTrie::new(TopicLimits {
                max_nodes: 100_001,
                max_segments: 100_000,
                max_segment_bytes: 8 * 1024 * 1024,
            })
            .map_err(|_| CoreError::Storage)?;
            entry.insert(trie);
        }
        self.tries.get_mut(&id).ok_or(CoreError::Storage)
    }
    fn flush_one(&mut self, live: bool) -> Result<bool, CoreError> {
        // The worker also serves clicks and snapshots. Limit how much work a
        // single live request can do before yielding to the next request.
        let batch = if live {
            self.hot
                .prepare_archive_up_to(LIVE_ARCHIVE_ROWS, LIVE_ARCHIVE_BYTES)
        } else {
            self.hot.prepare_archive()
        };
        let Some(batch) = batch.map_err(|_| CoreError::Storage)? else {
            return Ok(false);
        };
        let started = Instant::now();
        let ids: Vec<_> = batch.records.iter().map(|r| r.meta.id).collect();
        let records: Result<Vec<_>, CoreError> = batch
            .records
            .iter()
            .map(|r| {
                let topic = self
                    .tries
                    .get(&r.meta.connection_id)
                    .and_then(|t| t.topic(r.meta.topic_id))
                    .ok_or(CoreError::Storage)?;
                Ok(ArchiveRecord {
                    meta: r.meta.clone(),
                    topic: TopicName::new(topic).map_err(|_| CoreError::Storage)?,
                    payload: r.payload.clone(),
                })
            })
            .collect();
        let append_started = Instant::now();
        let result = records.and_then(|records| {
            self.archive
                .append_batch(&records)
                .map_err(|error| archive_write_error(error, self.hot.unarchived_count()))
        });
        let append_time = append_started.elapsed();
        let elapsed = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.archive_metrics.batches = self.archive_metrics.batches.saturating_add(1);
        self.archive_metrics.total_micros =
            self.archive_metrics.total_micros.saturating_add(elapsed);
        self.archive_metrics.max_micros = self.archive_metrics.max_micros.max(elapsed);
        if result.is_ok() {
            self.archive_metrics.records = self
                .archive_metrics
                .records
                .saturating_add(ids.len() as u64);
            self.hot
                .commit_archive(batch.token, &ids)
                .map_err(|_| CoreError::Storage)?;
            if topic_timing_enabled() {
                eprintln!(
                    "topic-perf flush records={} append_us={} other_us={}",
                    ids.len(),
                    append_time.as_micros(),
                    started.elapsed().saturating_sub(append_time).as_micros()
                );
            }
        } else {
            self.archive_metrics.failed_batches =
                self.archive_metrics.failed_batches.saturating_add(1);
            self.hot
                .fail_archive(batch.token, &ids)
                .map_err(|_| CoreError::Storage)?;
            self.degraded = true;
        }
        result.map(|_| true)
    }
    fn flush_all(&mut self) -> Result<(), CoreError> {
        self.flush_all_reporting(|_| {})
    }
    fn flush_all_reporting(&mut self, mut remaining: impl FnMut(usize)) -> Result<(), CoreError> {
        while self.flush_one(false)? {
            remaining(self.hot.unarchived_count());
        }
        self.degraded = false;
        Ok(())
    }
    fn flush_on_drop(&mut self) -> Result<(), CoreError> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while self.hot.unarchived_count() > 0 {
            if std::time::Instant::now() >= deadline {
                self.degraded = true;
                return Err(CoreError::Storage);
            }
            if !self.flush_one(false)? {
                break;
            }
        }
        Ok(())
    }
    fn ingest(
        &mut self,
        id: ConnectionId,
        envelope: session_manager::ReceivedEnvelope,
    ) -> (bool, session_manager::ReceivedEnvelope) {
        let message = &envelope.message;
        let message_id = MessageId::new();
        // Reclaim already committed metadata first. At the metadata limit,
        // flushing first would write the small uncommitted tail repeatedly,
        // even when most entries could be forgotten without any SQLite work.
        let metadata_limit = self.hot.policy().metadata_count;
        if self.hot.metadata_len() >= metadata_limit {
            self.hot.forget_archived(100);
        }
        // One legal maximum-sized message can need more than one transaction's
        // worth of room in a compact store. Every successful flush makes progress.
        while self.hot.hot_bytes().saturating_add(message.payload.len())
            > self.hot.policy().hot_bytes
            || self.hot.metadata_len() >= metadata_limit
        {
            if !matches!(self.flush_one(false), Ok(true)) {
                return (false, envelope);
            }
            if self.hot.metadata_len() >= metadata_limit {
                self.hot.forget_archived(100);
            }
        }
        let topic = message.topic.clone();
        let payload = message.payload.clone();
        let qos = message.qos;
        let retain = message.retain;
        let duplicate = message.duplicate;
        let properties = message.properties.clone();
        let at = SystemTime::now();
        let has_payload = !payload.is_empty();
        let mut topology_changed = false;
        let topic_id = match self.trie(id).and_then(|trie| {
            let old_nodes = trie.stats().node_count;
            let topic_id = trie.ensure(&topic).map_err(|_| CoreError::Storage)?;
            topology_changed = trie.stats().node_count != old_nodes;
            Ok(topic_id)
        }) {
            Ok(v) => v,
            Err(_) => return (false, envelope),
        };
        let meta = MessageMeta {
            id: message_id,
            connection_id: id,
            topic_id,
            received_at: at,
            qos,
            retain,
            duplicate,
            payload_len: payload.len() as u64,
            properties,
            payload_state: PayloadState::Hot,
        };
        let agent_event = (self.settings.agent_enabled && self.agent_events.receiver_count() != 0)
            .then(|| crate::agent::Record::new(topic.as_str(), &meta));
        if self.hot.insert(meta, payload).is_err() {
            self.degraded = true;
            return (false, envelope);
        }
        if self
            .trie(id)
            .and_then(|t| {
                t.record_existing(topic_id, message_id, at, has_payload)
                    .map_err(|_| CoreError::Storage)
            })
            .is_err()
        {
            self.degraded = true;
            return (false, envelope);
        }
        if topology_changed
            || matches!(
                self.settings.topic_order,
                TopicOrder::Messages | TopicOrder::Topics
            )
        {
            self.invalidate_tree(id);
        }
        let counters = self.received.entry(id).or_default();
        counters.0 = counters.0.saturating_add(1);
        counters.1 = counters
            .1
            .saturating_add(envelope.message.payload.len() as u64);
        if let Some(event) = agent_event {
            let _ = self.agent_events.send(event);
        }
        if (self.hot.hot_bytes() >= self.hot.policy().hot_bytes.saturating_mul(4) / 5
            || self
                .memory_profile
                .should_archive(self.hot.unarchived_count()))
            && self.flush_one(true).is_err()
        {
            self.degraded = true;
        }
        (true, envelope)
    }
    fn snapshot(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: &str,
        start: usize,
        include_history: bool,
    ) -> Result<Snapshot, CoreError> {
        let profiles = self
            .config
            .profiles()
            .map_err(|_| CoreError::Configuration)?;
        let connections: Vec<_> = self
            .handles
            .iter()
            .map(|(&id, h)| {
                let status = h.status.borrow();
                let (queue_count, inflight_bytes) = h.incoming_occupancy();
                ConnectionSummary {
                    id,
                    state: status.state,
                    authentication_rejected: status.authentication_rejected,
                    persistent_session_unavailable: status.persistent_session_unavailable,
                    qos0_dropped: status.qos0_dropped,
                    unacknowledged_rejected: status.unacknowledged_rejected,
                    oversized: status.oversized,
                    invalid_messages: status.invalid_messages,
                    subscription_errors: status.subscription_errors,
                    request_errors: status.request_errors,
                    reconnects: status.reconnects,
                    received_messages: self.received.get(&id).map_or(0, |v| v.0),
                    received_bytes: self.received.get(&id).map_or(0, |v| v.1),
                    queue_count,
                    queue_capacity: h.incoming_queue_capacity(),
                    queue_high_water: status.queue_high_water,
                    inflight_bytes,
                    inflight_bytes_high_water: status.inflight_bytes_high_water,
                }
            })
            .collect();
        if topic_timing_enabled() {
            for connection in &connections {
                eprintln!(
                    "topic-perf live received={} dropped={} rejected={} pending={}",
                    connection.received_messages,
                    connection.qos0_dropped,
                    connection.unacknowledged_rejected,
                    self.hot.unarchived_count()
                );
            }
        }
        let TopicRows {
            rows: topics,
            start: topic_start,
            total: topic_total,
            truncated: topics_truncated,
            searching_values,
        } = self.topic_rows(window, id, search, start)?;
        let selected_topic_stats = id
            .and_then(|id| self.tries.get(&id))
            .zip(topic)
            .and_then(|(trie, topic)| trie.get(topic))
            .map(|meta| TopicStats {
                messages: meta.direct_message_count,
                topics_with_payload: meta.subtree_topics_with_payload,
                subtree_messages: meta.subtree_message_count,
            });
        // An old window selection can refer to a topic removed by a clear.
        // Still deliver the snapshot so the window can see the new generation.
        let (messages, messages_truncated) =
            if include_history && (topic.is_none() || selected_topic_stats.is_some()) {
                self.snapshot_messages(id, topic)?
            } else {
                (Vec::new(), false)
            };
        let message_topics = messages
            .iter()
            .filter_map(|message| {
                self.tries
                    .get(&message.connection_id)
                    .and_then(|trie| trie.topic(message.topic_id))
                    .map(|name| (message.topic_id, name))
            })
            .collect();
        let sizes = self.archive.file_sizes().map_err(|_| CoreError::Storage)?;
        let archive_bytes = sizes
            .database
            .saturating_add(sizes.wal)
            .saturating_add(sizes.shm);
        Ok(Snapshot {
            history_generation: self.history_generation,
            preferences: self.preferences.clone(),
            memory_profile: self.memory_profile,
            profiles,
            connections,
            topics,
            topic_start,
            topic_total,
            topics_truncated,
            searching_values,
            selected_topic_stats,
            messages,
            messages_truncated,
            message_topics,
            hot_bytes: self.hot.hot_bytes(),
            archive_metrics: self.archive_metrics,
            archive_bytes,
            quota_level: QuotaLevel::Normal,
            evicted_messages: 0,
            degraded: self.degraded,
        })
    }
    fn prepare_topic_trie(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        if !self.tries.contains_key(&id) {
            self.restore(id)?;
        } else if self.pending_hydration.contains(&id) {
            self.hydrate_aggregates(id)?;
        }
        Ok(())
    }
    fn clear_tree_views(&mut self, id: ConnectionId) {
        self.visible.retain(|(_, connection), _| *connection != id);
        self.topic_previews.clear_connection(id);
        self.tree_revisions.remove(&id);
        self.searches.retain(|_, (_, state)| state.connection != id);
    }
    fn topic_rows(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: Option<ConnectionId>,
        search: &str,
        start: usize,
    ) -> Result<TopicRows, CoreError> {
        let mut topics = Vec::new();
        let mut topics_truncated = false;
        let mut page_start = 0;
        let mut total = 0;
        let mut searching_values = false;
        self.visible
            .retain(|_, view| view.window.strong_count() != 0);
        self.searches
            .retain(|_, (owner, _)| owner.strong_count() != 0);
        if search.is_empty() {
            self.searches.remove(window.as_ref());
            if let Some(id) = id {
                self.prepare_browse_view(window, id)?;
            }
        }
        if let Some((id, trie)) = id.and_then(|id| self.tries.get(&id).map(|trie| (id, trie))) {
            let rows: Vec<topic_engine::FilteredRow> = if search.is_empty() {
                let view = &self
                    .visible
                    .get(&(**window, id))
                    .ok_or(CoreError::Storage)?
                    .rows;
                total = view.rows().len();
                page_start = start.min(total.saturating_sub(TOPIC_WINDOW_SIZE));
                view.viewport(page_start, TOPIC_WINDOW_SIZE)
                    .iter()
                    .map(|r| topic_engine::FilteredRow {
                        id: r.id,
                        depth: r.depth,
                        has_children: trie.has_children(r.id),
                        expanded: view.is_expanded(r.id),
                        matched: true,
                    })
                    .collect()
            } else {
                let (_, state) = self.searches.entry(**window).or_insert_with(|| {
                    (
                        Arc::downgrade(window),
                        crate::topic_search::TopicSearch::new(id, search),
                    )
                });
                if state.connection != id || state.query != search {
                    *state = crate::topic_search::TopicSearch::new(id, search);
                }
                state.refresh(
                    trie,
                    row_order(self.settings.topic_order),
                    &self.hot,
                    &self.archive,
                )?;
                topics_truncated = state.truncated;
                searching_values = state.pending;
                total = state.rows.len();
                page_start = start.min(total.saturating_sub(TOPIC_WINDOW_SIZE));
                state.rows[page_start..total.min(page_start + TOPIC_WINDOW_SIZE)].to_vec()
            };
            let mut archived_preview_ids = Vec::new();
            let mut archived_preview_rows = Vec::new();
            for topic_engine::FilteredRow {
                id: tid,
                depth,
                has_children,
                expanded,
                matched,
            } in rows
            {
                let name = trie.topic(tid).unwrap_or_default();
                let meta = trie.get(tid).ok_or(CoreError::Storage)?;
                let mut preview_message = None;
                let preview = meta
                    .direct_latest_message
                    .filter(|_| matched)
                    .and_then(|message| {
                        if let Some(payload) = self.hot.hot_payload(message) {
                            preview_message = eligible_list_message(message, payload.len() as u64);
                            let prefix = &payload[..payload.len().min(PREVIEW_PREFIX)];
                            Some(topic_payload_preview(prefix, payload.len() as u64))
                        } else if let Some((preview, can_decode)) =
                            self.topic_previews.get(id, message)
                        {
                            preview_message = can_decode.then_some(message);
                            Some(preview.to_owned())
                        } else {
                            archived_preview_ids.push(message);
                            archived_preview_rows.push(topics.len());
                            None
                        }
                    });
                topics.push(TopicRow {
                    id: tid,
                    name,
                    count: meta.direct_message_count,
                    subtopics: meta.subtree_topics_with_payload,
                    subtree_messages: meta.subtree_message_count,
                    last_received_at: meta.last_received_at,
                    preview,
                    preview_message,
                    depth,
                    has_children,
                    expanded,
                });
            }
            if !archived_preview_ids.is_empty() {
                let previews = self
                    .archive
                    .message_previews(&archived_preview_ids)
                    .map_err(|_| CoreError::Storage)?;
                for (index, preview) in archived_preview_rows.into_iter().zip(previews) {
                    if let Some(preview) = preview {
                        let text = topic_payload_preview(&preview.prefix, preview.payload_len);
                        let message = eligible_list_message(preview.id, preview.payload_len);
                        self.topic_previews.insert(
                            (id, preview.id),
                            text.clone(),
                            message.is_some(),
                        );
                        topics[index].preview = Some(text);
                        topics[index].preview_message = message;
                    }
                }
            }
        }
        Ok(TopicRows {
            rows: topics.into(),
            start: page_start,
            total,
            truncated: topics_truncated,
            searching_values,
        })
    }
    fn set_topic_expanded(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
    ) -> Result<(), CoreError> {
        self.prepare_topic_trie(id)?;
        self.prepare_browse_view(window, id)?;
        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
        let view = &mut self
            .visible
            .get_mut(&(**window, id))
            .ok_or(CoreError::NotFound)?
            .rows;
        if expanded.unwrap_or_else(|| !view.is_expanded(topic)) {
            view.expand(trie, topic)
        } else {
            view.collapse(topic)
        }
        .map_err(|_| CoreError::NotFound)
    }
    fn message_previews(&self, ids: &[MessageId]) -> Result<Vec<Option<String>>, CoreError> {
        let mut result = vec![None; ids.len()];
        let mut cold = Vec::new();
        for (index, &id) in ids.iter().enumerate() {
            if let Some(payload) = self.hot.hot_payload(id) {
                result[index] = Some(topic_payload_preview(
                    &payload[..payload.len().min(129)],
                    payload.len() as u64,
                ));
            } else {
                cold.push((index, id));
            }
        }
        if !cold.is_empty() {
            let missing: Vec<_> = cold.iter().map(|&(_, id)| id).collect();
            let previews = self
                .archive
                .message_previews(&missing)
                .map_err(|_| CoreError::Storage)?;
            for ((index, _), preview) in cold.into_iter().zip(previews) {
                result[index] = preview.map(|p| topic_payload_preview(&p.prefix, p.payload_len));
            }
        }
        Ok(result)
    }

    fn list_preview_inputs(
        &self,
        keys: &[ListPreviewKey],
    ) -> Result<Vec<ListPreviewInput>, CoreError> {
        let mut inputs = vec![None; keys.len()];
        let mut original = Vec::new();
        let mut decode = Vec::new();
        for (index, key) in keys.iter().enumerate() {
            let raw = key.compression == decoder::Compression::Original;
            if let Some(bytes) = self.hot.hot_payload(key.message) {
                let len = bytes.len();
                let bytes = if raw || len > LIST_PREVIEW_INPUT {
                    // Do not keep a large hot payload alive for a short summary.
                    Bytes::copy_from_slice(&bytes[..len.min(PREVIEW_PREFIX)])
                } else {
                    bytes
                };
                inputs[index] = Some((bytes, len as u64));
            } else if raw {
                original.push((index, key.message));
            } else {
                decode.push((index, key.message));
            }
        }
        for (cold, limit) in [(original, PREVIEW_PREFIX), (decode, LIST_PREVIEW_INPUT)] {
            if cold.is_empty() {
                continue;
            }
            let ids: Vec<_> = cold.iter().map(|&(_, id)| id).collect();
            let rows = self
                .archive
                .preview_inputs(&ids, limit)
                .map_err(|_| CoreError::Storage)?;
            for ((index, _), row) in cold.into_iter().zip(rows) {
                inputs[index] = row.map(|row| (Bytes::from(row.prefix), row.payload_len));
            }
        }
        Ok(inputs)
    }
    fn snapshot_messages(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
    ) -> Result<(Vec<MessageMeta>, bool), CoreError> {
        if let (Some(id), Some(topic)) = (id, topic) {
            let page = self.history(id, topic, None, 200)?;
            Ok((page.messages, page.next.is_some()))
        } else if let Some(id) = id {
            let mut rows = Vec::new();
            if let Some(trie) = self.tries.get(&id) {
                for (topic, mut meta) in self
                    .archive
                    .recent(id, 201)
                    .map_err(|_| CoreError::Storage)?
                {
                    if let Some(tid) = trie.find(&topic) {
                        meta.topic_id = tid;
                        rows.push(meta);
                    }
                }
            }
            rows.sort_unstable_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
            self.hot.visit_unarchived_metadata(|m| {
                if m.connection_id == id {
                    let index = rows
                        .partition_point(|old| (old.received_at, old.id) > (m.received_at, m.id));
                    if index <= 200 {
                        rows.insert(index, m.clone());
                        rows.truncate(201);
                    }
                }
            });
            rows.sort_unstable_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
            let more = rows.len() > 200;
            rows.truncate(200);
            Ok((rows, more))
        } else {
            Ok((Vec::new(), false))
        }
    }
    fn history(
        &self,
        id: ConnectionId,
        topic_id: TopicId,
        cursor: Option<&HistoryCursor>,
        limit: usize,
    ) -> Result<HistoryPage, CoreError> {
        if limit == 0 || limit > 200 {
            return Err(CoreError::Configuration);
        }
        let topic = self
            .tries
            .get(&id)
            .and_then(|trie| trie.topic(topic_id))
            .ok_or(CoreError::NotFound)?;
        if topic.is_empty() {
            return Ok(HistoryPage {
                messages: Vec::new(),
                next: None,
            });
        }
        let topic = TopicName::new(topic).map_err(|_| CoreError::Storage)?;
        let archive_cursor = cursor
            .map(|c| {
                let ns = c
                    .received_at
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_err(|_| CoreError::Storage)?
                    .as_nanos();
                Ok::<_, CoreError>(archive_sqlite::repository::Cursor {
                    received_at_ns: i64::try_from(ns).map_err(|_| CoreError::Storage)?,
                    id: c.id,
                })
            })
            .transpose()?;
        let started = topic_timing_enabled().then(Instant::now);
        let page = self
            .archive
            .query_page(id, &topic, topic_id, archive_cursor.as_ref(), limit + 1)
            .map_err(|_| CoreError::Storage)?;
        let mut all: Vec<MessageMeta> = page.messages.into_iter().map(|m| m.meta).collect();
        let sql = started.map(|at| at.elapsed());
        self.hot.visit_unarchived_topic(
            id,
            topic_id,
            cursor.map(|c| (c.received_at, c.id)),
            limit + 1,
            |meta| all.push(meta.clone()),
        );
        all.sort_unstable_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
        all.dedup_by_key(|m| m.id);
        let more = all.len() > limit || page.next.is_some();
        all.truncate(limit);
        let next = if more {
            all.last().map(|m| HistoryCursor {
                received_at: m.received_at,
                id: m.id,
            })
        } else {
            None
        };
        if let Some((at, sql)) = started.zip(sql) {
            eprintln!(
                "topic-perf history limit={limit} pending={} sql_us={} merge_us={}",
                self.hot.unarchived_count(),
                sql.as_micros(),
                at.elapsed().saturating_sub(sql).as_micros()
            );
        }
        Ok(HistoryPage {
            messages: all,
            next,
        })
    }
    fn export_page(
        &self,
        id: ConnectionId,
        topic: Option<TopicId>,
        cursor: Option<&HistoryCursor>,
    ) -> Result<Vec<(String, MessageMeta)>, CoreError> {
        const LIMIT: usize = 100;
        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
        let archive_cursor = cursor
            .map(|c| {
                let ns = c
                    .received_at
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_err(|_| CoreError::Storage)?
                    .as_nanos();
                Ok::<_, CoreError>(archive_sqlite::repository::Cursor {
                    received_at_ns: i64::try_from(ns).map_err(|_| CoreError::Storage)?,
                    id: c.id,
                })
            })
            .transpose()?;
        let mut rows: Vec<(String, MessageMeta)> = if let Some(tid) = topic {
            let name = trie.topic(tid).ok_or(CoreError::NotFound)?;
            if name.is_empty() {
                return Ok(Vec::new());
            }
            let parsed = TopicName::new(name.clone()).map_err(|_| CoreError::Storage)?;
            self.archive
                .query_page(id, &parsed, tid, archive_cursor.as_ref(), LIMIT)
                .map_err(|_| CoreError::Storage)?
                .messages
                .into_iter()
                .map(|m| (name.clone(), m.meta))
                .collect()
        } else {
            self.archive
                .recent_before(id, archive_cursor.as_ref(), LIMIT)
                .map_err(|_| CoreError::Storage)?
                .into_iter()
                .filter_map(|(name, mut meta)| {
                    meta.topic_id = trie.find(&name)?;
                    Some((name.as_str().to_owned(), meta))
                })
                .collect()
        };
        rows.sort_unstable_by_key(|(_, m)| std::cmp::Reverse((m.received_at, m.id)));
        self.hot.visit_unarchived_metadata(|m| {
            if m.connection_id != id
                || topic.is_some_and(|t| t != m.topic_id)
                || cursor.is_some_and(|c| (m.received_at, m.id) >= (c.received_at, c.id))
            {
                return;
            }
            let Some(name) = trie.topic(m.topic_id) else {
                return;
            };
            let index =
                rows.partition_point(|(_, old)| (old.received_at, old.id) > (m.received_at, m.id));
            if index < LIMIT {
                rows.insert(index, (name, m.clone()));
                rows.truncate(LIMIT);
            }
        });
        Ok(rows)
    }
    fn restore(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        let result = self.hydrate_aggregates(id);
        if result.is_err() {
            self.tries.remove(&id);
            self.clear_tree_views(id);
            self.pending_hydration.remove(&id);
        }
        result
    }
    fn connect(&mut self, id: ConnectionId, interactive: bool) -> Result<(), CoreError> {
        if self
            .handles
            .get(&id)
            .is_some_and(|handle| handle.status.borrow().state != State::Stopped)
        {
            return Ok(());
        }
        let profile = self
            .config
            .profile(id)
            .map_err(|_| CoreError::Configuration)?
            .ok_or(CoreError::NotFound)?;
        if !self.tries.contains_key(&id) {
            self.restore(id)?;
        }
        let vault = OsCredentialVault;
        let password = profile
            .password
            .as_ref()
            .map(|r| {
                vault
                    .get(r)
                    .map_err(|_| CoreError::Credential)?
                    .ok_or(CoreError::Credential)
            })
            .transpose()?;
        let proxy_password = profile
            .proxy
            .as_ref()
            .and_then(|p| p.password.as_ref())
            .map(|r| {
                vault
                    .get(r)
                    .map_err(|_| CoreError::Credential)?
                    .ok_or(CoreError::Credential)
            })
            .transpose()?;
        fn read(path: &Option<PathBuf>) -> Result<Option<Vec<u8>>, CoreError> {
            path.as_ref()
                .map(|p| {
                    let mut file = std::fs::File::open(p).map_err(|_| CoreError::Credential)?;
                    let mut buf = Vec::new();
                    use std::io::Read;
                    file.by_ref()
                        .take(1024 * 1024 + 1)
                        .read_to_end(&mut buf)
                        .map_err(|_| CoreError::Credential)?;
                    if buf.len() > 1024 * 1024 {
                        return Err(CoreError::Credential);
                    }
                    Ok(buf)
                })
                .transpose()
        }
        let tls = match &profile.transport {
            Transport::Tls { tls, .. } | Transport::SecureWebSocket { tls, .. } => Some(tls),
            _ => None,
        };
        let secret = SecretConnectOptions {
            password,
            proxy_password,
            ca_pem: read(&tls.and_then(|t| t.ca_certificate.clone()))?,
            client_certificate_pem: read(&tls.and_then(|t| t.client_certificate.clone()))?,
            client_key_pem: read(&tls.and_then(|t| t.client_key.clone()))?,
        };
        let max = usize::try_from(self.settings.max_payload_bytes)
            .map_err(|_| CoreError::Configuration)?;
        let nz = |n| NonZeroUsize::new(n).unwrap();
        let limits = session_manager::Limits {
            commands: nz(64),
            // Allow a short SQLite stall without disconnecting a fast QoS 0
            // stream. The incoming byte budget still bounds variable-size
            // data independently of the slot count.
            messages: nz(8192),
            // Leave room for several small publishes in flight. A budget of
            // only two maximum-size payloads also means two tiny messages
            // when users lower the per-message limit, causing avoidable QoS 0
            // drops before the ingestion worker can drain a short burst.
            payload_bytes: nz(max.saturating_mul(2).max(4 * 1024 * 1024)),
            max_subscriptions: nz(1000),
            max_payload_bytes: nz(max),
            mqtt_requests: nz(64),
            max_packet_bytes: nz(max + 65536),
            retry_initial: Duration::from_secs(1),
            retry_max: Duration::from_secs(30),
        };
        let subscriptions = self
            .config
            .subscriptions(id)
            .map_err(|_| CoreError::Configuration)?;
        let journal = Arc::new(
            self.config
                .subscription_journal(&profile)
                .map_err(|_| CoreError::Configuration)?,
        );
        let connected_profile = profile.clone();
        let (handle, mut incoming) = {
            let _guard = self.runtime.enter();
            if interactive {
                self.sessions
                    .start_interactive(profile, secret, limits, subscriptions, journal)
            } else {
                self.sessions.start_with_subscription_journal(
                    profile,
                    secret,
                    limits,
                    subscriptions,
                    journal,
                )
            }
            .map_err(|_| CoreError::Connection)?
        };
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        self.generations.insert(id, generation);
        self.handles.insert(id, handle);
        self.connected_profiles.insert(id, connected_profile);
        let sender = self.sender.clone();
        self.runtime.spawn(async move {
            while let Some(envelope) = incoming.recv().await {
                let (tx, rx) = oneshot::channel();
                let Some(sender) = sender.upgrade() else {
                    break;
                };
                if sender
                    .send(Request::Ingest(id, generation, envelope, tx))
                    .await
                    .is_err()
                {
                    break;
                }
                drop(sender);
                match rx.await {
                    Ok((true, envelope)) => {
                        let _ = envelope.acknowledge().await;
                    }
                    Ok((false, envelope)) => envelope.reject(),
                    Err(_) => break,
                }
            }
        });
        Ok(())
    }
    fn run(
        &mut self,
        mut rx: mpsc::Receiver<Request>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) -> Option<(Reply<()>, Result<(), CoreError>)> {
        loop {
            let request = self.runtime.block_on(async {
                tokio::select! { value=rx.recv()=>value, _=stop.changed()=>None }
            });
            let Some(request) = request else {
                for h in self.handles.values() {
                    h.stop();
                }
                let _ = self.flush_on_drop();
                return None;
            };
            match request {
                Request::Profiles(tx) => {
                    let _ = tx.send(self.config.profiles().map_err(|_| CoreError::Configuration));
                }
                Request::AgentCatalog(tx) => {
                    let result =
                        self.config
                            .profiles()
                            .map_err(|_| CoreError::Storage)
                            .map(|profiles| {
                                profiles
                                    .iter()
                                    .map(|profile| {
                                        let state = self
                                            .handles
                                            .get(&profile.id)
                                            .map(|handle| handle.status.borrow().state);
                                        crate::agent::Connection::new(profile, state)
                                    })
                                    .collect()
                            });
                    let _ = tx.send(result);
                }
                Request::AgentTarget(id, tx) => {
                    let _ = tx.send(self.agent_target(id));
                }
                Request::AgentHistory(connection, topic, bounds, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.agent_history(connection, &topic, bounds));
                    }
                }
                Request::AgentTopics(connection, prefix, after, limit, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.agent_topics(connection, &prefix, &after, limit));
                    }
                }
                Request::AgentMessage(id, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.agent_message(id));
                    }
                }
                Request::Upsert(profile, password, edit, tx) => {
                    let result = save_profile(
                        &mut self.config,
                        &OsCredentialVault,
                        profile,
                        password.as_deref(),
                        edit.as_deref(),
                    );
                    if let Ok(profile) = &result {
                        self.profile_revisions
                            .insert(profile.id, uuid::Uuid::new_v4());
                    }
                    let _ = tx.send(result);
                }
                Request::Delete(id, tx) => {
                    if self.export_slot.available_permits() == 0 {
                        let _ = tx.send(Err(CoreError::Busy));
                        continue;
                    }
                    self.generations.remove(&id);
                    self.connected_profiles.remove(&id);
                    if self.handles.remove(&id).is_some() {
                        let _ = self.runtime.block_on(self.sessions.stop(id));
                    }
                    let result = (|| {
                        self.flush_all()?;
                        let (tx, _) = self
                            .config
                            .begin_profile_deletion(id)
                            .map_err(|_| CoreError::Configuration)?;
                        Repository::clear_attached_connection(&tx, id)
                            .map_err(|_| CoreError::Storage)?;
                        tx.commit().map_err(|_| CoreError::Storage)?;
                        self.settings
                            .saved_charts
                            .retain(|chart| chart.connection_id != id);
                        self.preferences = Arc::new(self.settings.clone());
                        self.hot
                            .clear_connection(id)
                            .map_err(|_| CoreError::Storage)?;
                        self.tries.remove(&id);
                        self.clear_tree_views(id);
                        self.pending_hydration.remove(&id);
                        self.received.remove(&id);
                        self.profile_revisions.remove(&id);
                        self.agent_generation = uuid::Uuid::new_v4();
                        Ok(())
                    })();
                    let _ = tx.send(result);
                }
                Request::Settings(tx) => {
                    let _ = tx.send(Ok(self.settings.clone()));
                }
                Request::SetSettings(base, edited, tx) => {
                    let result = (|| {
                        let s = match base {
                            Some(base) => self
                                .settings
                                .merge_preferences(&base, &edited)
                                .ok_or(CoreError::PreferenceConflict)?,
                            None => edited,
                        };
                        s.validate().map_err(|_| CoreError::Configuration)?;
                        // A queued settings update may have been prepared before
                        // profile deletion. Reject it before changing storage or
                        // stopping sessions, so orphan charts cannot be restored.
                        for chart in &s.saved_charts {
                            self.config
                                .profile(chart.connection_id)
                                .map_err(|_| CoreError::Configuration)?
                                .ok_or(CoreError::Configuration)?;
                        }
                        // Visual preferences update while the existing broker
                        // sessions and hot-store contents continue untouched.
                        if s.hot_bytes == self.settings.hot_bytes
                            && s.max_payload_bytes == self.settings.max_payload_bytes
                            && s.metadata_count == self.settings.metadata_count
                            && s.read_cache_bytes == self.settings.read_cache_bytes
                        {
                            self.config
                                .set_settings(&s)
                                .map_err(|_| CoreError::Configuration)?;
                            let previous = std::mem::replace(&mut self.settings, s);
                            self.apply_tree_settings(&previous);
                            return Ok(());
                        }
                        let replacement = Self::hot_store(self.memory_profile, &s)?;
                        // Signal all sessions before waiting for each one, and
                        // reject any relays queued by those generations.
                        self.generations.clear();
                        self.connected_profiles.clear();
                        for handle in self.handles.values() {
                            handle.stop();
                        }
                        let ids: Vec<_> = self.handles.drain().map(|(id, _)| id).collect();
                        for id in ids {
                            let _ = self.runtime.block_on(self.sessions.stop(id));
                        }
                        self.flush_all()?;
                        self.config
                            .set_settings(&s)
                            .map_err(|_| CoreError::Configuration)?;
                        self.hot = replacement;
                        let previous = std::mem::replace(&mut self.settings, s);
                        self.apply_tree_settings(&previous);
                        Ok(())
                    })();
                    let _ = tx.send(result.map(|()| {
                        self.preferences = Arc::new(self.settings.clone());
                        self.settings.clone()
                    }));
                }
                Request::Connect(id, interactive, target, tx) => {
                    if tx.is_closed() && target.is_some() {
                        continue;
                    }
                    let result = self
                        .check_agent_target(id, target.as_ref())
                        .and_then(|()| self.connect(id, interactive));
                    let _ = tx.send(result);
                }
                Request::Disconnect(id, target, tx) => {
                    if tx.is_closed() && target.is_some() {
                        continue;
                    }
                    if let Err(error) = self.check_agent_target(id, target.as_ref()) {
                        let _ = tx.send(Err(error));
                        continue;
                    }
                    self.generations.remove(&id);
                    self.connected_profiles.remove(&id);
                    let result = if self.handles.remove(&id).is_some() {
                        // Preserve the actor's graceful-DISCONNECT result. A
                        // failed send can trigger the configured Last Will, so
                        // reporting success here would mislead the operator.
                        self.runtime
                            .block_on(self.sessions.stop(id))
                            .map_err(|_| CoreError::Connection)
                    } else {
                        Err(CoreError::NotFound)
                    };
                    let _ = tx.send(result);
                }
                Request::Subscriptions(id, tx) => {
                    let result = (|| {
                        self.config
                            .profile(id)
                            .map_err(|_| CoreError::Configuration)?
                            .ok_or(CoreError::NotFound)?;
                        // ConfigStore bounds the count and total serialized bytes.
                        self.config
                            .subscriptions(id)
                            .map_err(|_| CoreError::Configuration)
                    })();
                    let _ = tx.send(result);
                }
                Request::ReplaceSubscriptions(id, subscriptions, tx) => {
                    let result = (|| {
                        self.config
                            .profile(id)
                            .map_err(|_| CoreError::Configuration)?
                            .ok_or(CoreError::NotFound)?;
                        self.config
                            .set_subscriptions(id, &subscriptions)
                            .map_err(|_| CoreError::Configuration)
                    })();
                    let _ = tx.send(result);
                }
                Request::Subscribe(id, sub, permit, tx) => {
                    let result = (|| {
                        let mut subscriptions = self
                            .config
                            .subscriptions(id)
                            .map_err(|_| CoreError::Configuration)?;
                        if subscriptions.len() >= crate::config::MAX_SUBSCRIPTIONS
                            && !subscriptions.iter().any(|v| v.filter == sub.filter)
                        {
                            return Err(CoreError::Configuration);
                        }
                        subscriptions.retain(|v| v.filter != sub.filter);
                        subscriptions.push(sub.clone());
                        self.config
                            .set_subscriptions(id, &subscriptions)
                            .map_err(|_| CoreError::Configuration)?;
                        Ok::<_, CoreError>(())
                    })();
                    if let Err(e) = result {
                        let _ = tx.send(Err(e));
                    } else if let Some(h) = self.handles.get(&id).cloned() {
                        self.runtime.spawn(async move {
                            let _permit = permit;
                            let _ =
                                tx.send(h.subscribe(sub).await.map_err(CoreError::FilterUpdate));
                        });
                    } else {
                        let _ = tx.send(Ok(()));
                    }
                }
                Request::Unsubscribe(id, filter, permit, tx) => {
                    let result = (|| {
                        let mut subscriptions = self
                            .config
                            .subscriptions(id)
                            .map_err(|_| CoreError::Configuration)?;
                        subscriptions.retain(|v| v.filter != filter);
                        self.config
                            .set_subscriptions(id, &subscriptions)
                            .map_err(|_| CoreError::Configuration)?;
                        Ok::<_, CoreError>(())
                    })();
                    if let Err(e) = result {
                        let _ = tx.send(Err(e));
                    } else if let Some(h) = self.handles.get(&id).cloned() {
                        self.runtime.spawn(async move {
                            let _permit = permit;
                            let _ = tx
                                .send(h.unsubscribe(filter).await.map_err(CoreError::FilterUpdate));
                        });
                    } else {
                        let _ = tx.send(Ok(()));
                    }
                }
                Request::Publish(
                    id,
                    topic,
                    payload,
                    qos,
                    retain,
                    properties,
                    permit,
                    task_permit,
                    target,
                    tx,
                ) => {
                    if tx.is_closed() && target.is_some() {
                        continue;
                    }
                    if let Err(error) = self.check_agent_target(id, target.as_ref()) {
                        let _ = tx.send(Err(error));
                        continue;
                    }
                    if let Some(h) = self.handles.get(&id).cloned() {
                        self.runtime.spawn(async move {
                            let _permit = permit;
                            let _task_permit = task_permit;
                            let _ = tx.send(
                                h.publish_tracked(topic, payload, qos, retain, properties)
                                    .await
                                    .map_err(|_| CoreError::PublishQueue),
                            );
                        });
                    } else {
                        let _ = tx.send(Err(CoreError::NotFound));
                    }
                }
                Request::Snapshot(window, id, topic, search, start, include_history, tx) => {
                    if tx.is_closed() {
                        continue;
                    }
                    let result = id
                        .map_or(Ok(()), |id| self.prepare_topic_trie(id))
                        .and_then(|_| {
                            self.snapshot(&window, id, topic, &search, start, include_history)
                        });
                    let _ = tx.send(result);
                }
                Request::TopicWindow(window, id, search, start, tx) => {
                    let result = self
                        .prepare_topic_trie(id)
                        .and_then(|_| self.topic_rows(&window, Some(id), &search, start));
                    let _ = tx.send(result);
                }
                Request::RevealTopic(window, id, topic, tx) => {
                    let result = (|| {
                        self.prepare_topic_trie(id)?;
                        self.prepare_browse_view(&window, id)?;
                        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
                        let view = self
                            .visible
                            .get_mut(&(*window, id))
                            .ok_or(CoreError::Storage)?;
                        let index = view
                            .rows
                            .reveal(trie, topic)
                            .map_err(|_| CoreError::NotFound)?;
                        let start = index.saturating_sub(TOPIC_WINDOW_SIZE / 2);
                        self.topic_rows(&window, Some(id), "", start)
                            .map(|rows| (index, rows))
                    })();
                    let _ = tx.send(result);
                }
                Request::Expand(window, id, topic, expanded, tx) => {
                    let _ = tx.send(self.set_topic_expanded(&window, id, topic, Some(expanded)));
                }
                Request::ExpandAndRead(window, id, topic, expanded, start, search, queued, tx) => {
                    let handling = queued.map(|at| (at.elapsed(), Instant::now()));
                    let changed = if search.is_empty() {
                        self.set_topic_expanded(&window, id, topic, expanded)
                    } else {
                        self.searches
                            .get_mut(window.as_ref())
                            .map(|(_, state)| state)
                            .filter(|state| state.connection == id && state.query == search)
                            .ok_or(CoreError::NotFound)
                            .and_then(|state| state.expand(topic, expanded))
                    };
                    let index = handling.map(|(_, at)| at.elapsed());
                    let result =
                        changed.and_then(|_| self.topic_rows(&window, Some(id), &search, start));
                    if let Some(((queue, at), index)) = handling.zip(index) {
                        let (rows, total) =
                            result.as_ref().map_or((0, 0), |r| (r.rows.len(), r.total));
                        eprintln!(
                            "topic-perf expand queue_us={} index_us={} page_us={} rows={rows} total={total}",
                            queue.as_micros(),
                            index.as_micros(),
                            at.elapsed().saturating_sub(index).as_micros()
                        );
                    }
                    let _ = tx.send(result);
                }
                Request::TopicId(id, topic, tx) => {
                    let result = (|| {
                        if !self.tries.contains_key(&id) {
                            self.restore(id)?;
                        }
                        self.tries
                            .get(&id)
                            .and_then(|trie| trie.find(&topic))
                            .ok_or(CoreError::NotFound)
                    })();
                    let _ = tx.send(result);
                }
                Request::TopicNode(id, path, tx) => {
                    let result = self.prepare_topic_trie(id).and_then(|_| {
                        self.tries
                            .get(&id)
                            .and_then(|trie| trie.find_node(&path))
                            .ok_or(CoreError::NotFound)
                    });
                    let _ = tx.send(result);
                }
                Request::History(id, topic, cursor, limit, tx) => {
                    let result = self.history(id, topic, cursor.as_ref(), limit);
                    let _ = tx.send(result);
                }
                Request::TopicHead(id, topic, generation, tx) => {
                    // Fast traversal can cancel requests before they leave the queue.
                    if !tx.is_closed() {
                        let result = if generation == self.history_generation {
                            self.history(id, topic, None, 2)
                        } else {
                            Err(CoreError::NotFound)
                        };
                        let _ = tx.send(result);
                    }
                }
                Request::ExportPage(id, topic, cursor, tx) => {
                    let result = if !self.tries.contains_key(&id) {
                        self.restore(id)
                            .and_then(|_| self.export_page(id, topic, cursor.as_ref()))
                    } else {
                        self.export_page(id, topic, cursor.as_ref())
                    };
                    let _ = tx.send(result);
                }
                Request::Payload(id, tx) => {
                    if tx.is_closed() {
                        continue;
                    }
                    let result = if let Some(bytes) = self
                        .hot
                        .hot_payload(id)
                        .or_else(|| self.hot.cached_read(id))
                    {
                        Ok(PayloadLookup::Present(bytes))
                    } else {
                        self.archive.payload(id).map_err(|_| CoreError::Storage)
                    };
                    let _ = tx.send(result);
                }
                Request::MessagePreviews(ids, tx) => {
                    let _ = tx.send(self.message_previews(&ids));
                }
                Request::ListPreviewInputs(keys, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.list_preview_inputs(&keys));
                    }
                }
                Request::Ingest(id, generation, envelope, tx) => {
                    let result = if self.generations.get(&id) == Some(&generation) {
                        self.ingest(id, envelope)
                    } else {
                        (false, envelope)
                    };
                    let _ = tx.send(result);
                }
                Request::Clear(id, tx) => {
                    if self.export_slot.available_permits() == 0 {
                        let _ = tx.send(Err(CoreError::Busy));
                        continue;
                    }
                    let result = self
                        .archive
                        .clear_connection(id)
                        .map_err(|_| CoreError::Storage)
                        .and_then(|_| {
                            self.hot
                                .clear_connection(id)
                                .map(|_| ())
                                .map_err(|_| CoreError::Storage)
                        });
                    if result.is_ok() {
                        self.tries.remove(&id);
                        self.clear_tree_views(id);
                        self.pending_hydration.remove(&id);
                        self.agent_generation = uuid::Uuid::new_v4();
                    }
                    let _ = tx.send(result);
                }
                Request::ClearAllHistory(tx) => {
                    let result = self.clear_all_history();
                    if result.is_ok() {
                        self.agent_generation = uuid::Uuid::new_v4();
                    }
                    let _ = tx.send(result);
                }
                Request::Flush(tx) => {
                    let result = self.flush_all();
                    let _ = tx.send(result);
                }
                Request::Shutdown(progress, tx) => {
                    if self.export_slot.available_permits() == 0 {
                        let _ = tx.send(Err(CoreError::Busy));
                        continue;
                    }
                    for h in self.handles.values() {
                        h.stop();
                    }
                    // A relay submitted behind this request has not been
                    // accepted or acknowledged. Do not add it to the archive
                    // after taking the final flush boundary.
                    self.generations.clear();
                    let total = self.hot.unarchived_count();
                    let report = |remaining| {
                        if let Some(progress) = &progress {
                            let _ = progress.send(Some(ShutdownProgress {
                                saved: total - remaining,
                                total,
                            }));
                        }
                    };
                    report(total);
                    match self.flush_all_reporting(report) {
                        Ok(()) => return Some((tx, Ok(()))),
                        Err(error) => {
                            // The user still needs the worker to read or export
                            // pending bytes, repair storage and retry the close.
                            let _ = tx.send(Err(error));
                        }
                    }
                }
            }
        }
    }
}

fn archive_write_error(error: archive_sqlite::repository::Error, pending: usize) -> CoreError {
    use archive_sqlite::repository::Error;
    use rusqlite::{Error as SqliteError, ErrorCode};

    let Error::Sqlite(SqliteError::SqliteFailure(error, _)) = error else {
        return CoreError::Storage;
    };
    let reason = match error.code {
        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => {
            "The history database is busy or locked"
        }
        ErrorCode::DiskFull => "The disk or database is full",
        ErrorCode::ReadOnly | ErrorCode::PermissionDenied => "The history database is not writable",
        ErrorCode::SystemIoFailure => "The history database reported an I/O error",
        ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => {
            "SQLite could not read the history database format"
        }
        _ => "SQLite refused to save message history",
    };
    CoreError::ArchiveWrite {
        reason,
        sqlite_code: error.extended_code,
        pending,
    }
}

fn export_file(
    handle: &CoreHandle,
    connection: ConnectionId,
    topic: Option<TopicId>,
    destination: PathBuf,
    format: ExportFormat,
    compression: decoder::Compression,
    result: &Reply<HistoryExportStats>,
) -> Result<HistoryExportStats, CoreError> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use std::io::{BufWriter, Write};
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|_| CoreError::Export)?;
    let mut writer = BufWriter::new(file);
    let mut stats = ExportStats {
        messages: 0,
        bytes: 0,
    };
    let mut decode_fallbacks = 0;
    let include_codec = compression != decoder::Compression::Original;
    if matches!(format, ExportFormat::Csv) {
        let header = "id,topic,received_at_ns,qos,retain,dup,payload_len,payload_base64";
        let suffix = if include_codec {
            ",decoded_from\n"
        } else {
            "\n"
        };
        writer
            .write_all(header.as_bytes())
            .and_then(|()| writer.write_all(suffix.as_bytes()))
            .map_err(|_| CoreError::Export)?;
        stats.bytes = (header.len() + suffix.len()) as u64;
    }
    let mut cursor: Option<HistoryCursor> = None;
    // A maximum cursor excludes messages recorded after the export starts.
    let cutoff = HistoryCursor {
        received_at: SystemTime::now(),
        id: MessageId(uuid::Uuid::from_u128(u128::MAX)),
    };
    loop {
        if result.is_closed() {
            return Err(CoreError::Export);
        }
        let (tx, rx) = oneshot::channel();
        handle.send(Request::ExportPage(
            connection,
            topic,
            Some(cursor.clone().unwrap_or_else(|| cutoff.clone())),
            tx,
        ))?;
        let rows = futures_lite::future::block_on(rx).map_err(|_| CoreError::Stopped)??;
        if rows.is_empty() {
            break;
        }
        for (name, meta) in rows {
            if result.is_closed() {
                return Err(CoreError::Export);
            }
            let payload = match futures_lite::future::block_on(handle.payload(meta.id))? {
                PayloadLookup::Present(bytes) => bytes,
                _ => return Err(CoreError::Export),
            };
            // The export worker processes one message at a time. Use the full
            // decoded payload here rather than either UI preview's truncated text.
            let expanded = match decoder::expand_for_export(&payload, compression) {
                Ok(expanded) => expanded,
                Err(_) => {
                    decode_fallbacks += 1;
                    None
                }
            };
            let (decoded_from, output) = match &expanded {
                Some((codec, bytes)) => (Some(codec.label()), bytes.as_slice()),
                None => (None, payload.as_ref()),
            };
            let timestamp = meta
                .received_at
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_err(|_| CoreError::Export)?
                .as_nanos();
            let qos = match meta.qos {
                QoS::AtMostOnce => 0,
                QoS::AtLeastOnce => 1,
                QoS::ExactlyOnce => 2,
            };
            let line = match format {
                ExportFormat::Jsonl => {
                    let record = JsonlRecord {
                        id: meta.id.0,
                        topic: &name,
                        received_at_ns: timestamp.to_string(),
                        qos,
                        retain: meta.retain,
                        dup: meta.duplicate,
                        payload_len: meta.payload_len,
                        properties: &meta.properties,
                        payload: JsonlPayload::from_bytes(output),
                        decoded_from,
                    };
                    serde_json::to_string(&record).map_err(|_| CoreError::Export)?
                }
                ExportFormat::Csv => {
                    let encoded = STANDARD.encode(output);
                    let field = |v: &str| format!("\"{}\"", v.replace('\"', "\"\""));
                    let mut line = format!(
                        "{},{},{},{},{},{},{},{}",
                        field(&meta.id.0.to_string()),
                        field(&name),
                        timestamp,
                        qos,
                        meta.retain,
                        meta.duplicate,
                        meta.payload_len,
                        field(&encoded)
                    );
                    if include_codec {
                        line.push(',');
                        line.push_str(&field(decoded_from.unwrap_or_default()));
                    }
                    line
                }
            };
            writer
                .write_all(line.as_bytes())
                .and_then(|()| writer.write_all(b"\n"))
                .map_err(|_| CoreError::Export)?;
            stats.bytes = stats
                .bytes
                .checked_add(line.len() as u64 + 1)
                .ok_or(CoreError::Export)?;
            stats.messages = stats.messages.checked_add(1).ok_or(CoreError::Export)?;
            cursor = Some(HistoryCursor {
                received_at: meta.received_at,
                id: meta.id,
            });
        }
    }
    writer.flush().map_err(|_| CoreError::Export)?;
    Ok(HistoryExportStats {
        export: stats,
        decode_fallbacks,
    })
}

#[derive(serde::Serialize)]
struct JsonlRecord<'a> {
    id: uuid::Uuid,
    topic: &'a str,
    received_at_ns: String,
    qos: u8,
    retain: bool,
    dup: bool,
    payload_len: u64,
    #[serde(flatten)]
    payload: JsonlPayload<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decoded_from: Option<&'static str>,
    properties: &'a Option<domain::PublishProperties>,
}

#[derive(serde::Serialize)]
#[serde(tag = "payload_encoding", rename_all = "lowercase")]
enum JsonlPayload<'a> {
    Utf8 { payload: &'a str },
    Base64 { payload_base64: String },
}

impl<'a> JsonlPayload<'a> {
    fn from_bytes(bytes: &'a [u8]) -> Self {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        // Preserve the original text, including JSON formatting. Binary bytes
        // such as NUL can be valid UTF-8, so allow only normal text whitespace.
        match std::str::from_utf8(bytes) {
            Ok(payload)
                if !payload
                    .chars()
                    .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n')) =>
            {
                Self::Utf8 { payload }
            }
            _ => Self::Base64 {
                payload_base64: STANDARD.encode(bytes),
            },
        }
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

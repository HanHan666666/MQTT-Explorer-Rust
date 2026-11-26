//! Bounded application facade; UI code holds no database or MQTT client.
pub mod config;
mod memory;
mod publish_file;
mod topic_search;
mod worker;
pub use archive_sqlite::repository::PayloadLookup;
pub use decoder::{
    Codec, Compression, CompressionError, Content, Format, Preview, ValueFallback, ValuePreview,
    ValueSource, codecs,
};
pub use memory::MemoryProfile;
pub use session_manager::{PublishOutcome, State as ConnectionState};
pub use worker::{
    ArchiveMetrics, ConnectionSummary, CoreError, CoreHandle, ExportFormat, ExportStats,
    HistoryCursor, HistoryExportStats, HistoryPage, LIST_PREVIEW_BATCH, ListPreviewKey,
    MAX_CHART_SAMPLE_BYTES, PublishReceipt, QuotaLevel, Snapshot, TOPIC_WINDOW_SIZE, TopicRow,
    TopicRows, TopicStats,
};

pub use config::{AppSettings, ThemeMode};

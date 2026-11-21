//! Bounded application facade; UI code holds no database or MQTT client.
pub mod config;
mod publish_file;
mod topic_search;
mod worker;
pub use archive_sqlite::repository::PayloadLookup;
pub use decoder::{Content, Format, Preview};
pub use session_manager::State as ConnectionState;
pub use worker::{
    ArchiveMetrics, ConnectionSummary, CoreError, CoreHandle, ExportFormat, ExportStats,
    HistoryCursor, HistoryPage, QuotaLevel, Snapshot, TOPIC_WINDOW_SIZE, TopicRow, TopicRows,
    TopicStats,
};

pub use config::{AppSettings, ThemeMode};

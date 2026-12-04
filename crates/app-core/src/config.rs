//! Blocking configuration and credential interfaces. Keep calls off UI and async worker threads.
use domain::{
    ConnectionId, ConnectionProfile, CredentialReference, QoS, Subscription, TopicFilter,
    TopicName, Transport,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

const MIB: u64 = 1024 * 1024;
const MAX_PROFILES: i64 = 10_000;
pub(crate) const MAX_SUBSCRIPTIONS: usize = 1_000;
pub(crate) const MAX_JSON_BYTES: usize = 64 * 1024;

// Cap serialization while it is written, rather than allocating an oversized JSON string.
fn bounded_json<T: Serialize>(value: &T) -> Result<String, ConfigError> {
    struct Writer(Vec<u8>);
    impl std::io::Write for Writer {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if data.len() > MAX_JSON_BYTES.saturating_sub(self.0.len()) {
                return Err(std::io::Error::other("configuration limit"));
            }
            self.0.extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer(Vec::new());
    serde_json::to_writer(&mut writer, value).map_err(|e| {
        if e.is_io() {
            ConfigError::Limit
        } else {
            ConfigError::Data(e)
        }
    })?;
    String::from_utf8(writer.0).map_err(|_| ConfigError::Limit)
}
fn bounded_parse<T: serde::de::DeserializeOwned>(value: &str) -> Result<T, ConfigError> {
    if value.len() > MAX_JSON_BYTES {
        return Err(ConfigError::Limit);
    }
    Ok(serde_json::from_str(value)?)
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration database error")]
    Database(#[source] rusqlite::Error),
    #[error("configuration data is invalid")]
    Data(#[source] serde_json::Error),
    #[error("unsupported configuration schema version {0}")]
    SchemaVersion(i64),
    #[error("invalid settings: {0}")]
    Settings(&'static str),
    #[error("invalid WebSocket URL or inline user information")]
    WebSocketUrl,
    #[error("configuration limit exceeded")]
    Limit,
    #[error("connection profile not found")]
    ProfileNotFound,
}
impl From<rusqlite::Error> for ConfigError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Database(value)
    }
}
impl From<serde_json::Error> for ConfigError {
    fn from(value: serde_json::Error) -> Self {
        Self::Data(value)
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum TopicOrder {
    #[default]
    Default,
    Alphabetical,
    Messages,
    Topics,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum TimeFormat {
    #[default]
    System,
    English,
    EnglishUk,
    Chinese,
    French,
    German,
    Japanese,
    Korean,
    PortugueseBrazil,
    Spanish,
    ISO8601,
    UtcEpoch,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChartInterpolation {
    #[default]
    Curve,
    Linear,
    Basis,
    StepBefore,
    StepAfter,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChartWidth {
    #[default]
    Auto,
    Big,
    Medium,
    Small,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SavedChart {
    pub connection_id: ConnectionId,
    pub topic: String,
    pub path: Option<String>,
    /// A chart retains the decode mode used when it was pinned.
    #[serde(default, skip_serializing_if = "decoder::Compression::is_auto")]
    pub compression: decoder::Compression,
    pub interpolation: ChartInterpolation,
    pub color: Option<u32>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
    /// A trailing time window; missing in older settings means all samples.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_range_seconds: Option<u64>,
    pub width: ChartWidth,
}

pub const MAX_CHART_TIME_RANGE_SECONDS: u64 = 10 * 365 * 24 * 60 * 60;

fn default_auto_expand_limit() -> u32 {
    0
}
fn default_show_activity() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalDiffPreference {
    pub tool: String,
    pub executable: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueViewMode {
    #[default]
    Diff,
    Preview,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AppSettings {
    pub hot_bytes: u64,
    /// Legacy preference kept for older builds sharing the settings format. Not enforced.
    pub archive_bytes: u64,
    pub max_payload_bytes: u64,
    pub metadata_count: u64,
    pub read_cache_bytes: u64,
    pub theme: ThemeMode,
    #[serde(default = "default_auto_expand_limit")]
    pub auto_expand_limit: u32,
    #[serde(default)]
    pub topic_order: TopicOrder,
    #[serde(default = "default_show_activity")]
    pub show_activity: bool,
    #[serde(default)]
    pub quick_preview: bool,
    #[serde(default)]
    pub time_format: TimeFormat,
    #[serde(default)]
    pub saved_charts: Vec<SavedChart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_diff: Option<ExternalDiffPreference>,
    #[serde(default)]
    pub value_view_mode: ValueViewMode,
    #[serde(default)]
    pub agent_enabled: bool,
    #[serde(default)]
    pub agent_permission: agent_api::Permission,
}
impl Default for AppSettings {
    fn default() -> Self {
        Self {
            hot_bytes: 256 * MIB,
            archive_bytes: 2 * 1024 * MIB,
            max_payload_bytes: 16 * MIB,
            metadata_count: 1_000_000,
            read_cache_bytes: 32 * MIB,
            theme: ThemeMode::System,
            auto_expand_limit: default_auto_expand_limit(),
            topic_order: TopicOrder::default(),
            show_activity: default_show_activity(),
            quick_preview: false,
            time_format: TimeFormat::default(),
            saved_charts: Vec::new(),
            external_diff: None,
            value_view_mode: ValueViewMode::default(),
            agent_enabled: false,
            agent_permission: agent_api::Permission::default(),
        }
    }
}
impl AppSettings {
    /// Apply only fields edited since `base`. Divergent edits to the same field
    /// require a new decision; independent edits from other windows survive.
    pub fn merge_preferences(&self, base: &Self, edited: &Self) -> Option<Self> {
        let mut merged = self.clone();
        macro_rules! merge {
            ($($field:ident),+) => {$(
                if edited.$field != base.$field {
                    if self.$field != base.$field && self.$field != edited.$field { return None; }
                    merged.$field = edited.$field.clone();
                }
            )+};
        }
        merge!(
            hot_bytes,
            archive_bytes,
            max_payload_bytes,
            metadata_count,
            read_cache_bytes,
            theme,
            auto_expand_limit,
            topic_order,
            show_activity,
            quick_preview,
            time_format,
            saved_charts,
            external_diff,
            value_view_mode,
            agent_enabled,
            agent_permission
        );
        Some(merged)
    }
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.saved_charts.len() > 64 {
            return Err(ConfigError::Settings("too many saved charts"));
        }
        for chart in &self.saved_charts {
            if TopicName::new(chart.topic.clone()).is_err()
                || chart.path.as_ref().is_some_and(|path| path.len() > 512)
                || chart.color.is_some_and(|color| color > 0xFF_FFFF)
                || chart.y_min.is_some_and(|v| !v.is_finite())
                || chart.y_max.is_some_and(|v| !v.is_finite())
                || chart
                    .time_range_seconds
                    .is_some_and(|seconds| !(1..=MAX_CHART_TIME_RANGE_SECONDS).contains(&seconds))
                || chart
                    .y_min
                    .zip(chart.y_max)
                    .is_some_and(|(min, max)| min >= max)
            {
                return Err(ConfigError::Settings("invalid saved chart"));
            }
        }
        if self.auto_expand_limit > 1_000_000 {
            return Err(ConfigError::Settings("auto expand limit out of range"));
        }
        if self.max_payload_bytes == 0 || self.max_payload_bytes > 16 * MIB {
            return Err(ConfigError::Settings(
                "payload limit must be 1 byte to 16 MiB",
            ));
        }
        if self.hot_bytes < self.max_payload_bytes || self.hot_bytes > i64::MAX as u64 {
            return Err(ConfigError::Settings(
                "hot budget must cover one maximum payload",
            ));
        }
        if self.metadata_count == 0 || self.metadata_count > 1_000_000 {
            return Err(ConfigError::Settings("metadata count out of range"));
        }
        if self.read_cache_bytes == 0 || self.read_cache_bytes > i64::MAX as u64 {
            return Err(ConfigError::Settings("read cache budget out of range"));
        }
        Ok(())
    }
}
fn validate_profile(profile: &ConnectionProfile) -> Result<(), ConfigError> {
    if profile
        .will
        .as_ref()
        .is_some_and(|will| will.payload.len() > 16 * 1024)
    {
        return Err(ConfigError::Settings("Will payload exceeds 16 KiB"));
    }
    let (text, expected) = match &profile.transport {
        Transport::WebSocket { url } => (url, "ws"),
        Transport::SecureWebSocket { url, .. } => (url, "wss"),
        _ => return Ok(()),
    };
    if text.len() > MAX_JSON_BYTES {
        return Err(ConfigError::Limit);
    }
    let url = url::Url::parse(text).map_err(|_| ConfigError::WebSocketUrl)?;
    if url.scheme() != expected
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ConfigError::WebSocketUrl);
    }
    Ok(())
}

// Only broker-session identity is included: never put secrets, key paths, or
// credentials in the journal. JSON preserves field boundaries without hashes.
fn subscription_identity(profile: &ConnectionProfile) -> Result<String, ConfigError> {
    let endpoint = match &profile.transport {
        Transport::Tcp { host, port } => ("tcp", host.as_str(), Some(*port)),
        Transport::Tls { host, port, .. } => ("tls", host.as_str(), Some(*port)),
        Transport::WebSocket { url } => ("ws", url.as_str(), None),
        Transport::SecureWebSocket { url, .. } => ("wss", url.as_str(), None),
    };
    bounded_json(&(
        profile.id,
        &profile.protocol,
        &profile.client_id,
        &profile.username,
        endpoint,
    ))
}

pub(crate) struct SubscriptionOwnershipJournal {
    path: PathBuf,
    id: ConnectionId,
    identity: String,
}

impl SubscriptionOwnershipJournal {
    fn connection(&self) -> Result<Connection, ConfigError> {
        let connection = Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        Ok(connection)
    }

    fn load_owned(&self) -> Result<Option<Vec<session_manager::JournalSubscription>>, ConfigError> {
        let connection = self.connection()?;
        let json: Option<String> = connection.query_row(
            "SELECT subscriptions FROM subscription_ownership WHERE profile_id=?1 AND identity=?2",
            params![self.id.0.to_string(), self.identity],
            |row| row.get(0),
        ).optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        let subscriptions: Vec<(TopicFilter, QoS, bool)> = bounded_parse(&json)?;
        if subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(ConfigError::Limit);
        }
        let mut filters = std::collections::HashSet::with_capacity(subscriptions.len());
        if subscriptions
            .iter()
            .any(|(filter, _, _)| !filters.insert(filter))
        {
            return Err(ConfigError::Settings("duplicate journal filter"));
        }
        Ok(Some(
            subscriptions
                .into_iter()
                .map(
                    |(filter, qos, confirmed)| session_manager::JournalSubscription {
                        filter,
                        qos,
                        confirmed,
                    },
                )
                .collect(),
        ))
    }

    fn save_owned(
        &self,
        subscriptions: &[session_manager::JournalSubscription],
    ) -> Result<(), ConfigError> {
        if subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(ConfigError::Limit);
        }
        let mut filters = std::collections::HashSet::with_capacity(subscriptions.len());
        if subscriptions
            .iter()
            .any(|entry| !filters.insert(&entry.filter))
        {
            return Err(ConfigError::Settings("duplicate journal filter"));
        }
        let entries: Vec<_> = subscriptions
            .iter()
            .map(|entry| (&entry.filter, entry.qos, entry.confirmed))
            .collect();
        let json = bounded_json(&entries)?;
        let mut connection = self.connection()?;
        let tx = connection.transaction()?;
        let profile_json: Option<String> = tx
            .query_row(
                "SELECT json FROM profiles WHERE id=?1",
                [self.id.0.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let profile: ConnectionProfile =
            bounded_parse(&profile_json.ok_or(ConfigError::ProfileNotFound)?)?;
        if subscription_identity(&profile)? != self.identity {
            return Err(ConfigError::Settings("connection identity changed"));
        }
        tx.execute(
            "INSERT INTO subscription_ownership(profile_id,identity,subscriptions) VALUES (?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET identity=excluded.identity,subscriptions=excluded.subscriptions",
            params![self.id.0.to_string(), self.identity, json],
        )?;
        tx.commit()?;
        Ok(())
    }
}

impl session_manager::SubscriptionJournal for SubscriptionOwnershipJournal {
    fn load(
        &self,
    ) -> Result<
        Option<Vec<session_manager::JournalSubscription>>,
        session_manager::SubscriptionJournalError,
    > {
        self.load_owned()
            .map_err(|_| session_manager::SubscriptionJournalError)
    }

    fn save(
        &self,
        subscriptions: &[session_manager::JournalSubscription],
    ) -> Result<(), session_manager::SubscriptionJournalError> {
        self.save_owned(subscriptions)
            .map_err(|_| session_manager::SubscriptionJournalError)
    }
}
/// Uses a separate SQLite configuration database, not the message archive.
pub struct ConfigStore {
    connection: Connection,
    path: PathBuf,
}
impl ConfigStore {
    pub(crate) fn open_read_only(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref().to_path_buf();
        let connection =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.pragma_update(None, "query_only", true)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != 1 {
            return Err(ConfigError::SchemaVersion(version));
        }
        Ok(Self { connection, path })
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref().to_path_buf();
        let mut connection = Connection::open(&path)?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > 1 {
            return Err(ConfigError::SchemaVersion(version));
        }
        if version == 0 {
            let transaction = connection.transaction()?;
            transaction.execute_batch("CREATE TABLE profiles(id TEXT PRIMARY KEY NOT NULL, json TEXT NOT NULL); CREATE TABLE subscriptions(profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE, filter TEXT NOT NULL, json TEXT NOT NULL, PRIMARY KEY(profile_id,filter)); CREATE TABLE settings(id INTEGER PRIMARY KEY CHECK(id=1), json TEXT NOT NULL); PRAGMA user_version=1;")?;
            transaction.commit()?;
        }
        // Additive for existing schema v1 databases. Older readers ignore this
        // table; profile deletion cascades in the same transaction as config.
        connection.execute_batch("CREATE TABLE IF NOT EXISTS subscription_ownership (profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE, identity TEXT NOT NULL, subscriptions TEXT NOT NULL);")?;
        connection.execute_batch("CREATE TABLE IF NOT EXISTS desktop_profile_setup (id INTEGER PRIMARY KEY CHECK(id=1));")?;
        Ok(Self { connection, path })
    }

    pub(crate) fn desktop_profiles_initialized(&self) -> Result<bool, ConfigError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_profile_setup WHERE id=1)",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn initialize_desktop_profiles(
        &mut self,
        profiles: &[(ConnectionProfile, Vec<Subscription>)],
    ) -> Result<bool, ConfigError> {
        let tx = self.connection.transaction()?;
        if tx.execute(
            "INSERT OR IGNORE INTO desktop_profile_setup(id) VALUES (1)",
            [],
        )? == 0
        {
            return Ok(false);
        }
        let (count, bytes): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(length(CAST(json AS BLOB))),0) FROM profiles",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if count.saturating_add(profiles.len() as i64) > MAX_PROFILES {
            return Err(ConfigError::Limit);
        }
        let mut bytes = usize::try_from(bytes).map_err(|_| ConfigError::Limit)?;
        for (profile, filters) in profiles {
            validate_profile(profile)?;
            let json = bounded_json(profile)?;
            bytes = bytes
                .checked_add(json.len())
                .filter(|size| *size <= MAX_JSON_BYTES * 16)
                .ok_or(ConfigError::Limit)?;
            tx.execute(
                "INSERT INTO profiles(id,json) VALUES (?1,?2)",
                params![profile.id.0.to_string(), json],
            )?;
            Self::write_subscriptions(&tx, profile.id, filters)?;
        }
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn subscription_journal(
        &self,
        profile: &ConnectionProfile,
    ) -> Result<SubscriptionOwnershipJournal, ConfigError> {
        Ok(SubscriptionOwnershipJournal {
            path: self.path.clone(),
            id: profile.id,
            identity: subscription_identity(profile)?,
        })
    }
    pub fn upsert_profile(&mut self, profile: &ConnectionProfile) -> Result<(), ConfigError> {
        self.save_profile(profile, None)
    }
    pub(crate) fn save_profile(
        &mut self,
        profile: &ConnectionProfile,
        subscriptions: Option<&[Subscription]>,
    ) -> Result<(), ConfigError> {
        validate_profile(profile)?;
        let json = bounded_json(profile)?;
        let tx = self.connection.transaction()?;
        let existing_bytes: i64 = tx.query_row(
            "SELECT COALESCE(SUM(length(CAST(json AS BLOB))),0) FROM profiles WHERE id <> ?1",
            [profile.id.0.to_string()],
            |r| r.get(0),
        )?;
        if usize::try_from(existing_bytes)
            .ok()
            .and_then(|n| n.checked_add(json.len()))
            .is_none_or(|n| n > MAX_JSON_BYTES * 16)
        {
            return Err(ConfigError::Limit);
        }
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM profiles", [], |r| r.get(0))?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",
            [profile.id.0.to_string()],
            |r| r.get(0),
        )?;
        if !exists && count >= MAX_PROFILES {
            return Err(ConfigError::Limit);
        }
        tx.execute("INSERT INTO profiles(id,json) VALUES (?1,?2) ON CONFLICT(id) DO UPDATE SET json=excluded.json", params![profile.id.0.to_string(), json])?;
        if let Some(filters) = subscriptions {
            Self::write_subscriptions(&tx, profile.id, filters)?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn profile(&self, id: ConnectionId) -> Result<Option<ConnectionProfile>, ConfigError> {
        let json: Option<String> = self
            .connection
            .query_row(
                "SELECT json FROM profiles WHERE id=?1",
                [id.0.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        json.map(|s| {
            let value = bounded_parse(&s)?;
            validate_profile(&value)?;
            Ok(value)
        })
        .transpose()
    }
    pub fn profiles(&self) -> Result<Vec<ConnectionProfile>, ConfigError> {
        let mut stmt = self
            .connection
            .prepare("SELECT json FROM profiles ORDER BY id LIMIT ?1")?;
        let rows = stmt.query_map([MAX_PROFILES], |r| r.get::<_, String>(0))?;
        let mut profiles = Vec::new();
        let mut total = 0usize;
        for row in rows {
            let json = row?;
            total = total.checked_add(json.len()).ok_or(ConfigError::Limit)?;
            if total > MAX_JSON_BYTES * 16 {
                return Err(ConfigError::Limit);
            }
            let profile = bounded_parse(&json)?;
            validate_profile(&profile)?;
            profiles.push(profile);
        }
        Ok(profiles)
    }
    pub fn delete_profile(&mut self, id: ConnectionId) -> Result<bool, ConfigError> {
        let (tx, deleted) = self.begin_profile_deletion(id)?;
        tx.commit()?;
        Ok(deleted)
    }
    pub(crate) fn attach_history(&self, path: &Path) -> Result<(), ConfigError> {
        self.connection.execute(
            "ATTACH DATABASE CAST(?1 AS TEXT) AS history",
            [path.as_os_str().as_encoded_bytes()],
        )?;
        Ok(())
    }
    pub(crate) fn begin_profile_deletion(
        &mut self,
        id: ConnectionId,
    ) -> Result<(rusqlite::Transaction<'_>, bool), ConfigError> {
        let tx = self.connection.transaction()?;
        let deleted = tx.execute("DELETE FROM main.profiles WHERE id=?1", [id.0.to_string()])? != 0;
        if deleted {
            let json: Option<String> = tx
                .query_row("SELECT json FROM settings WHERE id=1", [], |row| row.get(0))
                .optional()?;
            if let Some(json) = json {
                let mut settings: AppSettings = bounded_parse(&json)?;
                settings.validate()?;
                let previous_len = settings.saved_charts.len();
                settings
                    .saved_charts
                    .retain(|chart| chart.connection_id != id);
                if settings.saved_charts.len() != previous_len {
                    tx.execute(
                        "UPDATE settings SET json=?1 WHERE id=1",
                        [bounded_json(&settings)?],
                    )?;
                }
            }
        }
        Ok((tx, deleted))
    }
    pub fn set_subscriptions(
        &mut self,
        id: ConnectionId,
        subscriptions: &[Subscription],
    ) -> Result<(), ConfigError> {
        let tx = self.connection.transaction()?;
        Self::write_subscriptions(&tx, id, subscriptions)?;
        tx.commit()?;
        Ok(())
    }
    fn write_subscriptions(
        tx: &rusqlite::Transaction<'_>,
        id: ConnectionId,
        subscriptions: &[Subscription],
    ) -> Result<(), ConfigError> {
        if subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(ConfigError::Limit);
        }
        let mut encoded = Vec::with_capacity(subscriptions.len());
        let mut total = 0usize;
        for sub in subscriptions {
            let json = bounded_json(sub)?;
            total = total.checked_add(json.len()).ok_or(ConfigError::Limit)?;
            if total > MAX_JSON_BYTES {
                return Err(ConfigError::Limit);
            }
            encoded.push(json);
        }
        let id = id.0.to_string();
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",
            [&id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(ConfigError::ProfileNotFound);
        }
        tx.execute("DELETE FROM subscriptions WHERE profile_id=?1", [&id])?;
        for (sub, json) in subscriptions.iter().zip(encoded) {
            tx.execute(
                "INSERT INTO subscriptions(profile_id,filter,json) VALUES (?1,?2,?3)",
                params![id, sub.filter.as_str(), json],
            )?;
        }
        Ok(())
    }
    pub fn subscriptions(&self, id: ConnectionId) -> Result<Vec<Subscription>, ConfigError> {
        let mut stmt = self.connection.prepare(
            "SELECT json FROM subscriptions WHERE profile_id=?1 ORDER BY filter LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![id.0.to_string(), (MAX_SUBSCRIPTIONS + 1) as i64],
            |r| r.get::<_, String>(0),
        )?;
        let mut result = Vec::new();
        let mut total = 0usize;
        for row in rows {
            if result.len() == MAX_SUBSCRIPTIONS {
                return Err(ConfigError::Limit);
            }
            let json = row?;
            total = total.checked_add(json.len()).ok_or(ConfigError::Limit)?;
            if total > MAX_JSON_BYTES {
                return Err(ConfigError::Limit);
            }
            result.push(bounded_parse(&json)?);
        }
        Ok(result)
    }
    pub fn settings(&self) -> Result<AppSettings, ConfigError> {
        let json: Option<String> = self
            .connection
            .query_row("SELECT json FROM settings WHERE id=1", [], |r| r.get(0))
            .optional()?;
        let settings: AppSettings = match json {
            Some(s) => bounded_parse(&s)?,
            None => AppSettings::default(),
        };
        settings.validate()?;
        Ok(settings)
    }
    pub fn set_settings(&mut self, settings: &AppSettings) -> Result<(), ConfigError> {
        settings.validate()?;
        self.connection.execute("INSERT INTO settings(id,json) VALUES (1,?1) ON CONFLICT(id) DO UPDATE SET json=excluded.json", [bounded_json(settings)?])?;
        Ok(())
    }
}

/// Errors deliberately omit backend details, which might contain sensitive data.
#[derive(Debug, Error)]
#[error("credential store operation failed")]
pub struct VaultError;
pub trait CredentialVault: Send + Sync {
    fn set(&self, reference: &CredentialReference, secret: &str) -> Result<(), VaultError>;
    fn get(&self, reference: &CredentialReference) -> Result<Option<String>, VaultError>;
    fn delete(&self, reference: &CredentialReference) -> Result<(), VaultError>;
}
/// Platform credential store under a fixed service namespace.
pub struct OsCredentialVault;
impl OsCredentialVault {
    fn entry(reference: &CredentialReference) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(crate::APP_SLUG, &reference.0).map_err(|_| VaultError)
    }
}
impl CredentialVault for OsCredentialVault {
    fn set(&self, reference: &CredentialReference, secret: &str) -> Result<(), VaultError> {
        Self::entry(reference)?
            .set_password(secret)
            .map_err(|_| VaultError)
    }
    fn get(&self, reference: &CredentialReference) -> Result<Option<String>, VaultError> {
        match Self::entry(reference)?.get_password() {
            Ok(s) => Ok(Some(s)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(VaultError),
        }
    }
    fn delete(&self, reference: &CredentialReference) -> Result<(), VaultError> {
        match Self::entry(reference)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(VaultError),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::ProtocolVersion;
    use std::{collections::HashMap, sync::Mutex};

    #[derive(Default)]
    struct MockVault(Mutex<HashMap<String, String>>);
    impl CredentialVault for MockVault {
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
    fn profile() -> ConnectionProfile {
        ConnectionProfile {
            id: ConnectionId::new(),
            name: "local".into(),
            protocol: ProtocolVersion::V5,
            client_id: "client".into(),
            transport: Transport::WebSocket {
                url: "ws://localhost:8080/mqtt".into(),
            },
            username: Some("user".into()),
            password: Some(CredentialReference("profile-password-reference".into())),
            proxy: None,
            keep_alive_seconds: 30,
            validate_certificate: true,
            inactive_tls: None,
            clean_start: true,
            session_expiry_seconds: None,
            will: None,
        }
    }
    #[test]
    fn ownership_journal_refusal_identity_and_profile_deletion_survive_reopen() {
        let path = std::env::temp_dir().join(format!("mqtt-journal-{}.db", uuid::Uuid::new_v4()));
        let p = profile();
        let other = profile();
        let old = session_manager::JournalSubscription {
            filter: TopicFilter::new("old/#").unwrap(),
            qos: QoS::AtLeastOnce,
            confirmed: false,
        };
        let confirmed = session_manager::JournalSubscription {
            filter: TopicFilter::new("confirmed").unwrap(),
            qos: QoS::ExactlyOnce,
            confirmed: true,
        };
        let unrelated = session_manager::JournalSubscription {
            filter: TopicFilter::new("other").unwrap(),
            qos: QoS::AtMostOnce,
            confirmed: true,
        };
        {
            let mut store = ConfigStore::open(&path).unwrap();
            store.upsert_profile(&p).unwrap();
            store.upsert_profile(&other).unwrap();
            let journal = store.subscription_journal(&p).unwrap();
            let other_journal = store.subscription_journal(&other).unwrap();
            assert_eq!(journal.load_owned().unwrap(), None);
            journal.save_owned(&[]).unwrap();
            assert_eq!(journal.load_owned().unwrap(), Some(vec![]));
            journal
                .save_owned(&[old.clone(), confirmed.clone()])
                .unwrap();
            other_journal
                .save_owned(std::slice::from_ref(&unrelated))
                .unwrap();
            assert!(journal.save_owned(&[old.clone(), old.clone()]).is_err());
            store.connection.execute_batch("CREATE TRIGGER refuse_ownership BEFORE UPDATE ON subscription_ownership BEGIN SELECT RAISE(ABORT,'refused'); END;").unwrap();
            assert!(journal.save_owned(&[]).is_err());
        }
        {
            let mut store = ConfigStore::open(&path).unwrap();
            let journal = store.subscription_journal(&p).unwrap();
            assert_eq!(
                journal.load_owned().unwrap(),
                Some(vec![old.clone(), confirmed])
            );
            assert_eq!(
                store
                    .subscription_journal(&other)
                    .unwrap()
                    .load_owned()
                    .unwrap(),
                Some(vec![unrelated.clone()])
            );
            store
                .connection
                .execute_batch("DROP TRIGGER refuse_ownership")
                .unwrap();
            let mut changed = p.clone();
            changed.client_id = "different-client".into();
            store.upsert_profile(&changed).unwrap();
            assert_eq!(
                store
                    .subscription_journal(&changed)
                    .unwrap()
                    .load_owned()
                    .unwrap(),
                None
            );
            assert!(journal.save_owned(&[]).is_err());
            for change in [
                {
                    let mut q = p.clone();
                    q.username = Some("different".into());
                    q
                },
                {
                    let mut q = p.clone();
                    q.protocol = ProtocolVersion::V311;
                    q
                },
                {
                    let mut q = p.clone();
                    q.transport = Transport::Tcp {
                        host: "different".into(),
                        port: 1883,
                    };
                    q
                },
            ] {
                assert_ne!(
                    subscription_identity(&p).unwrap(),
                    subscription_identity(&change).unwrap()
                );
            }
            store.delete_profile(p.id).unwrap();
        }
        {
            let store = ConfigStore::open(&path).unwrap();
            let count: i64 = store
                .connection
                .query_row(
                    "SELECT COUNT(*) FROM subscription_ownership WHERE profile_id=?1",
                    [p.id.0.to_string()],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 0);
            assert_eq!(
                store
                    .subscription_journal(&other)
                    .unwrap()
                    .load_owned()
                    .unwrap(),
                Some(vec![unrelated])
            );
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn profile_subscription_settings_and_mock_vault_round_trip() {
        let path = std::env::temp_dir().join(format!("mqtt-config-{}.db", uuid::Uuid::new_v4()));
        let p = profile();
        let reference = p.password.as_ref().unwrap();
        let vault = MockVault::default();
        let secret = "sensitive-fixture-value-not-a-reference";
        vault.set(reference, secret).unwrap();
        {
            let mut store = ConfigStore::open(&path).unwrap();
            store.upsert_profile(&p).unwrap();
            let sub = Subscription {
                filter: TopicFilter::new("a/+").unwrap(),
                qos: QoS::AtLeastOnce,
            };
            store
                .set_subscriptions(p.id, std::slice::from_ref(&sub))
                .unwrap();
            let settings = AppSettings {
                theme: ThemeMode::Dark,
                ..Default::default()
            };
            store.set_settings(&settings).unwrap();
            assert_eq!(store.profile(p.id).unwrap(), Some(p.clone()));
            assert_eq!(store.profiles().unwrap(), vec![p.clone()]);
            assert_eq!(store.subscriptions(p.id).unwrap(), vec![sub]);
            assert_eq!(store.settings().unwrap(), settings);
        }
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes
                .windows(secret.len())
                .any(|window| window == secret.as_bytes())
        );
        let mut store = ConfigStore::open(&path).unwrap();
        assert_eq!(vault.get(reference).unwrap().as_deref(), Some(secret));
        assert!(store.delete_profile(p.id).unwrap());
        assert!(store.subscriptions(p.id).unwrap().is_empty());
        vault.delete(reference).unwrap();
        assert_eq!(vault.get(reference).unwrap(), None);
        drop(store);
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn invalid_settings_and_websocket_credentials_are_rejected() {
        let mut store = ConfigStore::open(":memory:").unwrap();
        let settings = AppSettings {
            hot_bytes: 1,
            ..Default::default()
        };
        assert!(matches!(
            store.set_settings(&settings),
            Err(ConfigError::Settings(_))
        ));
        assert_eq!(store.settings().unwrap(), AppSettings::default());
        let mut p = profile();
        p.transport = Transport::WebSocket {
            url: "ws://user:secret@localhost/mqtt".into(),
        };
        assert!(matches!(
            store.upsert_profile(&p),
            Err(ConfigError::WebSocketUrl)
        ));
        assert!(store.profiles().unwrap().is_empty());
    }
    #[test]
    fn legacy_settings_receive_ui_defaults() {
        let store = ConfigStore::open(":memory:").unwrap();
        let legacy = r#"{"hot_bytes":268435456,"archive_bytes":2147483648,"max_payload_bytes":16777216,"metadata_count":1000000,"read_cache_bytes":33554432,"theme":"Dark"}"#;
        store
            .connection
            .execute("INSERT INTO settings(id,json) VALUES (1,?1)", [legacy])
            .unwrap();
        let saved = store.settings().unwrap();
        assert_eq!(saved.value_view_mode, ValueViewMode::Diff);
        assert_eq!(
            saved,
            AppSettings {
                theme: ThemeMode::Dark,
                time_format: TimeFormat::System,
                ..Default::default()
            }
        );
    }
    #[test]
    fn value_view_mode_survives_reopen_and_merges_with_other_edits() {
        let path =
            std::env::temp_dir().join(format!("mqtt-value-view-{}.db", uuid::Uuid::new_v4()));
        let mut store = ConfigStore::open(&path).unwrap();
        let base = store.settings().unwrap();
        let edited = AppSettings {
            value_view_mode: ValueViewMode::Preview,
            ..base.clone()
        };
        let current = AppSettings {
            show_activity: false,
            ..base.clone()
        };
        let merged = current.merge_preferences(&base, &edited).unwrap();
        store.set_settings(&merged).unwrap();
        drop(store);
        {
            let mut reopened = ConfigStore::open(&path).unwrap();
            let saved = reopened.settings().unwrap();
            assert_eq!(saved.value_view_mode, ValueViewMode::Preview);
            assert!(!saved.show_activity);
            reopened
                .set_settings(&AppSettings {
                    value_view_mode: ValueViewMode::Diff,
                    ..saved
                })
                .unwrap();
        }
        assert_eq!(
            ConfigStore::open(&path)
                .unwrap()
                .settings()
                .unwrap()
                .value_view_mode,
            ValueViewMode::Diff
        );
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn saved_time_format_names_remain_compatible() {
        for (stored, format) in [
            ("English", TimeFormat::English),
            ("ISO8601", TimeFormat::ISO8601),
            ("UtcEpoch", TimeFormat::UtcEpoch),
        ] {
            let stored = serde_json::Value::String(stored.into());
            assert_eq!(
                serde_json::from_value::<TimeFormat>(stored.clone()).unwrap(),
                format
            );
            assert_eq!(serde_json::to_value(format).unwrap(), stored);
        }
    }
    #[test]
    fn external_diff_preference_survives_reopen_and_merges_with_other_edits() {
        let path =
            std::env::temp_dir().join(format!("mqtt-config-diff-{}.db", uuid::Uuid::new_v4()));
        let mut store = ConfigStore::open(&path).unwrap();
        let base = store.settings().unwrap();
        let preference = ExternalDiffPreference {
            tool: "idea".into(),
            executable: Some(PathBuf::from("/custom install/idea")),
        };
        let edited = AppSettings {
            external_diff: Some(preference.clone()),
            ..base.clone()
        };
        let current = AppSettings {
            quick_preview: true,
            ..base.clone()
        };
        let merged = current.merge_preferences(&base, &edited).unwrap();
        store.set_settings(&merged).unwrap();
        drop(store);
        let saved = ConfigStore::open(&path).unwrap().settings().unwrap();
        assert_eq!(saved.external_diff, Some(preference));
        assert!(saved.quick_preview);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn ui_settings_round_trip_and_expand_limit_is_validated() {
        let mut store = ConfigStore::open(":memory:").unwrap();
        for (order, time_format) in [
            (TopicOrder::Default, TimeFormat::English),
            (TopicOrder::Alphabetical, TimeFormat::ISO8601),
            (TopicOrder::Messages, TimeFormat::UtcEpoch),
            (TopicOrder::Topics, TimeFormat::Chinese),
        ] {
            let settings = AppSettings {
                auto_expand_limit: 1_000_000,
                topic_order: order,
                show_activity: false,
                quick_preview: true,
                time_format,
                ..Default::default()
            };
            store.set_settings(&settings).unwrap();
            assert_eq!(store.settings().unwrap(), settings);
        }
        let saved = store.settings().unwrap();
        let invalid = AppSettings {
            auto_expand_limit: 1_000_001,
            ..saved.clone()
        };
        assert!(matches!(
            store.set_settings(&invalid),
            Err(ConfigError::Settings(_))
        ));
        assert_eq!(store.settings().unwrap(), saved);
        let zero = AppSettings {
            auto_expand_limit: 0,
            ..saved
        };
        store.set_settings(&zero).unwrap();
        assert_eq!(store.settings().unwrap(), zero);
    }
    #[test]
    fn saved_charts_round_trip_and_validation_preserves_previous_settings() {
        let mut store = ConfigStore::open(":memory:").unwrap();
        let chart = SavedChart {
            connection_id: ConnectionId::new(),
            topic: "sensors/temperature".into(),
            path: Some("reading.value".into()),
            compression: decoder::Compression::Codec(decoder::Codec::Lz4Block),
            interpolation: ChartInterpolation::StepAfter,
            color: Some(0x12_3456),
            y_min: Some(-10.0),
            y_max: Some(100.0),
            time_range_seconds: Some(15 * 60),
            width: ChartWidth::Medium,
        };
        let mut settings = AppSettings {
            saved_charts: vec![chart.clone()],
            ..Default::default()
        };
        store.set_settings(&settings).unwrap();
        assert_eq!(store.settings().unwrap(), settings);
        for invalid in [
            SavedChart {
                topic: "bad/+".into(),
                ..chart.clone()
            },
            SavedChart {
                path: Some("x".repeat(513)),
                ..chart.clone()
            },
            SavedChart {
                color: Some(0x100_0000),
                ..chart.clone()
            },
            SavedChart {
                y_min: Some(f64::NAN),
                ..chart.clone()
            },
            SavedChart {
                y_min: Some(100.0),
                ..chart.clone()
            },
            SavedChart {
                time_range_seconds: Some(0),
                ..chart.clone()
            },
            SavedChart {
                time_range_seconds: Some(MAX_CHART_TIME_RANGE_SECONDS + 1),
                ..chart.clone()
            },
        ] {
            settings.saved_charts = vec![invalid];
            assert!(matches!(
                store.set_settings(&settings),
                Err(ConfigError::Settings(_))
            ));
            assert_eq!(store.settings().unwrap().saved_charts, vec![chart.clone()]);
        }
        settings.saved_charts = vec![chart.clone(); 65];
        assert!(matches!(
            store.set_settings(&settings),
            Err(ConfigError::Settings(_))
        ));
        assert_eq!(store.settings().unwrap().saved_charts, vec![chart]);
    }

    #[test]
    fn older_saved_charts_default_to_all_times_and_auto_decode() {
        let chart: SavedChart = serde_json::from_value(serde_json::json!({
            "connection_id": ConnectionId::new(),
            "topic": "fixture/temperature",
            "interpolation": "Curve",
            "width": "Auto"
        }))
        .unwrap();
        assert_eq!(chart.time_range_seconds, None);
        assert_eq!(chart.compression, decoder::Compression::Auto);
        let encoded = serde_json::to_value(chart).unwrap();
        assert!(encoded.get("time_range_seconds").is_none());
        assert!(encoded.get("compression").is_none());
    }
    #[test]
    fn deleting_profile_atomically_removes_only_its_saved_charts_after_reopen() {
        let path =
            std::env::temp_dir().join(format!("mqtt-config-charts-{}.db", uuid::Uuid::new_v4()));
        let deleted = profile();
        let retained = profile();
        let chart = |connection_id| SavedChart {
            connection_id,
            topic: "sensor/value".into(),
            path: None,
            compression: decoder::Compression::Auto,
            interpolation: ChartInterpolation::Curve,
            color: None,
            y_min: None,
            y_max: None,
            time_range_seconds: None,
            width: ChartWidth::Auto,
        };
        {
            let mut store = ConfigStore::open(&path).unwrap();
            store.upsert_profile(&deleted).unwrap();
            store.upsert_profile(&retained).unwrap();
            let settings = AppSettings {
                saved_charts: vec![chart(deleted.id), chart(retained.id), chart(deleted.id)],
                ..Default::default()
            };
            store.set_settings(&settings).unwrap();
            assert!(!store.delete_profile(ConnectionId::new()).unwrap());
            assert_eq!(store.settings().unwrap(), settings);
            assert!(store.delete_profile(deleted.id).unwrap());
        }
        {
            let store = ConfigStore::open(&path).unwrap();
            assert!(store.profile(deleted.id).unwrap().is_none());
            assert_eq!(store.profile(retained.id).unwrap(), Some(retained.clone()));
            assert_eq!(
                store.settings().unwrap().saved_charts,
                vec![chart(retained.id)]
            );
        }
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn invalid_settings_roll_back_profile_deletion() {
        let mut store = ConfigStore::open(":memory:").unwrap();
        let p = profile();
        store.upsert_profile(&p).unwrap();
        store
            .connection
            .execute(
                "INSERT INTO settings(id,json) VALUES (1,?1)",
                ["invalid json"],
            )
            .unwrap();
        assert!(matches!(
            store.delete_profile(p.id),
            Err(ConfigError::Data(_))
        ));
        assert_eq!(store.profile(p.id).unwrap(), Some(p));
    }
    #[test]
    fn will_payload_limit_is_enforced_before_saving() {
        let mut store = ConfigStore::open(":memory:").unwrap();
        let mut p = profile();
        p.will = Some(domain::WillConfig {
            topic: domain::TopicName::new("status").unwrap(),
            payload: "x".repeat(16 * 1024),
            qos: QoS::AtLeastOnce,
            retain: false,
        });
        store.upsert_profile(&p).unwrap();
        let saved = p.clone();
        p.will.as_mut().unwrap().payload.push('x');
        assert!(matches!(
            store.upsert_profile(&p),
            Err(ConfigError::Settings(_))
        ));
        assert_eq!(store.profile(p.id).unwrap(), Some(saved));
    }
    #[test]
    fn future_schema_is_rejected() {
        let path =
            std::env::temp_dir().join(format!("mqtt-config-future-{}.db", uuid::Uuid::new_v4()));
        {
            let db = Connection::open(&path).unwrap();
            db.pragma_update(None, "user_version", 2).unwrap();
        }
        assert!(matches!(
            ConfigStore::open(&path),
            Err(ConfigError::SchemaVersion(2))
        ));
        let _ = std::fs::remove_file(path);
    }
    #[test]
    fn oversized_profile_and_subscription_set_leave_previous_values_unchanged() {
        let mut store = ConfigStore::open(":memory:").unwrap();
        let mut p = profile();
        store.upsert_profile(&p).unwrap();
        let original = p.clone();
        p.name = "x".repeat(MAX_JSON_BYTES);
        assert!(matches!(store.upsert_profile(&p), Err(ConfigError::Limit)));
        assert_eq!(store.profile(p.id).unwrap(), Some(original));
        let old = Subscription {
            filter: TopicFilter::new("a").unwrap(),
            qos: QoS::AtMostOnce,
        };
        store
            .set_subscriptions(p.id, std::slice::from_ref(&old))
            .unwrap();
        let huge = Subscription {
            filter: TopicFilter::new("a".repeat(60_000)).unwrap(),
            qos: QoS::AtMostOnce,
        };
        assert!(matches!(
            store.set_subscriptions(p.id, &[huge.clone(), huge]),
            Err(ConfigError::Limit)
        ));
        assert_eq!(store.subscriptions(p.id).unwrap(), vec![old]);
        let invalid = AppSettings {
            metadata_count: 1_000_001,
            ..Default::default()
        };
        assert!(matches!(
            store.set_settings(&invalid),
            Err(ConfigError::Settings(_))
        ));
    }
}

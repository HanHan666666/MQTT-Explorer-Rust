//! Blocking configuration and credential interfaces. Keep calls off UI and async worker threads.
use domain::{
    ConnectionId, ConnectionProfile, CredentialReference, QoS, Subscription, TopicFilter,
    TopicName, Transport,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

mod credentials;
mod settings;
mod subscriptions;
mod validation;

pub use credentials::{CredentialVault, OsCredentialVault, VaultError};
pub use settings::{
    AppSettings, ChartInterpolation, ChartWidth, ExternalDiffPreference,
    MAX_CHART_TIME_RANGE_SECONDS, SavedChart, ThemeMode, TimeFormat, TopicOrder, ValueViewMode,
};
use validation::validate_profile;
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

#[cfg(test)]
mod tests;

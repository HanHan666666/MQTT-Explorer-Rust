//! Protocol-independent MQTT explorer values. This crate owns no I/O or client.
use bytes::Bytes;
use serde::{Deserialize, Deserializer, Serialize};
use std::{path::PathBuf, time::SystemTime};
use thiserror::Error;
use uuid::Uuid;

/// A persistent, restart-unique connection profile identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ConnectionId(pub Uuid);
impl ConnectionId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}
impl Default for ConnectionId {
    fn default() -> Self {
        Self::new()
    }
}

/// A restart-unique message identifier, independent of broker packet IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct MessageId(pub Uuid);
impl MessageId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}
impl Default for MessageId {
    fn default() -> Self {
        Self::new()
    }
}

/// Runtime topic identity. The owning index is responsible for avoiding reuse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TopicId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum QoS {
    AtMostOnce,
    AtLeastOnce,
    ExactlyOnce,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProtocolVersion {
    V311,
    V5,
}

/// An invalid MQTT topic name or subscription filter.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum TopicError {
    #[error("MQTT topic must not be empty")]
    Empty,
    #[error("MQTT topic exceeds 65535 UTF-8 bytes")]
    TooLong,
    #[error("MQTT topic contains U+0000")]
    Null,
    #[error("publish topic names cannot contain wildcards")]
    WildcardInName,
    #[error("wildcards must occupy whole levels and # must be the final level")]
    InvalidWildcard,
    #[error(
        "shared subscription requires a nonempty group and filter, without wildcards in the group"
    )]
    InvalidSharedSubscription,
}

fn validate_utf8_field(value: &str) -> Result<(), TopicError> {
    if value.is_empty() {
        return Err(TopicError::Empty);
    }
    if value.len() > u16::MAX as usize {
        return Err(TopicError::TooLong);
    }
    if value.contains('\0') {
        return Err(TopicError::Null);
    }
    Ok(())
}

/// A nonempty MQTT publish topic name, preserved byte-for-byte as UTF-8.
/// Slashes, empty levels, case and Unicode are never normalized.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct TopicName(String);
impl TopicName {
    pub fn new(value: impl Into<String>) -> Result<Self, TopicError> {
        let value = value.into();
        validate_utf8_field(&value)?;
        if value.contains(['+', '#']) {
            return Err(TopicError::WildcardInName);
        }
        Ok(Self(value))
    }
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl AsRef<str> for TopicName {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl<'de> Deserialize<'de> for TopicName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// A validated subscription filter, optionally using MQTT 5 shared syntax.
/// Protocol-specific availability of shared subscriptions is checked by callers.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct TopicFilter(String);
impl TopicFilter {
    pub fn new(value: impl Into<String>) -> Result<Self, TopicError> {
        let value = value.into();
        validate_utf8_field(&value)?;
        let effective = if let Some(rest) = value.strip_prefix("$share/") {
            let (group, filter) = rest
                .split_once('/')
                .ok_or(TopicError::InvalidSharedSubscription)?;
            if group.is_empty() || group.contains(['+', '#']) || filter.is_empty() {
                return Err(TopicError::InvalidSharedSubscription);
            }
            filter
        } else {
            &value
        };
        let mut levels = effective.split('/').peekable();
        while let Some(level) = levels.next() {
            if level.contains('#') && (level != "#" || levels.peek().is_some()) {
                return Err(TopicError::InvalidWildcard);
            }
            if level.contains('+') && level != "+" {
                return Err(TopicError::InvalidWildcard);
            }
        }
        Ok(Self(value))
    }
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// The matching filter without the shared subscription group prefix.
    #[must_use]
    pub fn effective_filter(&self) -> &str {
        self.0
            .strip_prefix("$share/")
            .and_then(|s| s.split_once('/').map(|(_, f)| f))
            .unwrap_or(&self.0)
    }
}
impl AsRef<str> for TopicFilter {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}
impl<'de> Deserialize<'de> for TopicFilter {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Reference into an operating-system credential store, never the secret itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialReference(pub String);
/// Certificate paths are user-selected; this type does not load or copy them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsOptions {
    pub ca_certificate: Option<PathBuf>,
    pub client_certificate: Option<PathBuf>,
    pub client_key: Option<PathBuf>,
    pub key_passphrase: Option<CredentialReference>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transport {
    Tcp {
        host: String,
        port: u16,
    },
    Tls {
        host: String,
        port: u16,
        tls: TlsOptions,
    },
    WebSocket {
        url: String,
    },
    SecureWebSocket {
        url: String,
        tls: TlsOptions,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyKind {
    Http,
    Https,
    Socks5,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyOptions {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<CredentialReference>,
}
/// Last Will payload is UTF-8 text persisted in the profile; do not put secrets in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WillConfig {
    pub topic: TopicName,
    pub payload: String,
    pub qos: QoS,
    pub retain: bool,
}

/// Profile metadata contains references to secrets, never credentials or key bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProfile {
    pub id: ConnectionId,
    pub name: String,
    pub protocol: ProtocolVersion,
    pub client_id: String,
    pub transport: Transport,
    /// Stored even for plaintext profiles so toggling TLS preserves the choice.
    #[serde(default = "verify_server_by_default")]
    pub validate_certificate: bool,
    /// Retain the chosen files when saving a profile with encryption off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inactive_tls: Option<TlsOptions>,
    pub username: Option<String>,
    pub password: Option<CredentialReference>,
    pub proxy: Option<ProxyOptions>,
    pub keep_alive_seconds: u16,
    pub clean_start: bool,
    pub session_expiry_seconds: Option<u32>,
    #[serde(default)]
    pub will: Option<WillConfig>,
}

impl ConnectionProfile {
    /// The editor needs the TLS files even when the transport does not use them.
    pub fn saved_tls(&self) -> Option<&TlsOptions> {
        match &self.transport {
            Transport::Tls { tls, .. } | Transport::SecureWebSocket { tls, .. } => Some(tls),
            _ => self.inactive_tls.as_ref(),
        }
    }
}

fn verify_server_by_default() -> bool {
    true
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub filter: TopicFilter,
    pub qos: QoS,
}

/// Common MQTT 5 PUBLISH properties. Repeated user properties retain order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishProperties {
    pub payload_format_indicator: Option<u8>,
    pub message_expiry_interval: Option<u32>,
    pub content_type: Option<String>,
    pub response_topic: Option<TopicName>,
    pub correlation_data: Option<Vec<u8>>,
    pub user_properties: Vec<(String, String)>,
    pub subscription_identifiers: Vec<u32>,
    pub topic_alias: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnavailableReason {
    Evicted,
    Expired,
    Cleared,
    StorageFailure,
    Oversized,
    Other(String),
}
/// Pending archive bytes remain owned by hot storage until a successful commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PayloadState {
    Hot,
    PendingArchive,
    Archived,
    Unavailable(UnavailableReason),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageMeta {
    pub id: MessageId,
    pub connection_id: ConnectionId,
    pub topic_id: TopicId,
    pub received_at: SystemTime,
    pub qos: QoS,
    pub retain: bool,
    pub duplicate: bool,
    pub payload_len: u64,
    pub properties: Option<PublishProperties>,
    pub payload_state: PayloadState,
}
/// An inbound message before indexing; payload bytes are never decoded or truncated here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingMessage {
    pub topic: TopicName,
    pub payload: Bytes,
    pub qos: QoS,
    pub retain: bool,
    pub duplicate: bool,
    pub properties: Option<PublishProperties>,
}

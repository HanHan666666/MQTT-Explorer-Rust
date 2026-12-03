pub mod ipc;

use domain::{ConnectionId, MessageId, TopicFilter, TopicName};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub const FRAME_LIMIT: usize = 512 * 1024;
pub const MAX_ROWS: usize = 100;
pub const MAX_INLINE_BYTES: usize = 4096;
pub const MAX_WRITE_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    #[default]
    ReadOnly,
    Confirm,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decode {
    #[default]
    Auto,
    Original,
    Gzip,
    Zstd,
    Lz4,
    Lz4Block,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Jsonl,
    Csv,
}

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct UiFocusState {
    pub window_id: Uuid,
    pub last_focused_at_ns: Option<i64>,
    pub connection_id: Option<ConnectionId>,
    pub topic: Option<String>,
    pub selected_message: Option<MessageId>,
    pub diff: Option<[MessageId; 2]>,
    pub search: String,
    pub paused: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "command", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    Context,
    Connections,
    Topics {
        connection: ConnectionId,
        prefix: Option<String>,
        limit: usize,
        after: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<usize>,
    },
    Search {
        connection: ConnectionId,
        query: String,
        limit: usize,
        after: Option<String>,
    },
    Latest {
        connection: ConnectionId,
        filter: TopicFilter,
        limit: usize,
        max_bytes: usize,
        after: Option<String>,
        decode: Decode,
    },
    History {
        connection: ConnectionId,
        topic: TopicName,
        limit: usize,
        max_bytes: usize,
        since_ns: Option<i64>,
        until_ns: Option<i64>,
        cursor: Option<String>,
        decode: Decode,
    },
    Message {
        message_id: MessageId,
        decode: Decode,
        save_to: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        save_decoded_to: Option<String>,
    },
    Export {
        connection: ConnectionId,
        topic: TopicName,
        format: Format,
        out: String,
        decode: Decode,
    },
    Focus {
        connection: ConnectionId,
        topic: TopicName,
        window: Option<Uuid>,
    },
    Watch {
        connection: ConnectionId,
        filter: TopicFilter,
        count: usize,
        timeout_ms: u64,
    },
    Publish {
        connection: ConnectionId,
        topic: TopicName,
        payload: String,
        qos: u8,
        retain: bool,
    },
    PublishBytes {
        connection: ConnectionId,
        topic: TopicName,
        payload: Vec<u8>,
        qos: u8,
        retain: bool,
    },
    ClearRetained {
        connection: ConnectionId,
        topic: TopicName,
    },
    Connect {
        connection: ConnectionId,
    },
    Disconnect {
        connection: ConnectionId,
    },
}

impl Request {
    pub fn command(&self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Connections => "connections",
            Self::Topics { .. } => "topics",
            Self::Search { .. } => "search",
            Self::Latest { .. } => "latest",
            Self::History { .. } => "history",
            Self::Message { .. } => "message",
            Self::Export { .. } => "export",
            Self::Focus { .. } => "focus",
            Self::Watch { .. } => "watch",
            Self::Publish { .. } | Self::PublishBytes { .. } => "publish",
            Self::ClearRetained { .. } => "clear-retained",
            Self::Connect { .. } => "connect",
            Self::Disconnect { .. } => "disconnect",
        }
    }

    pub fn target(&self) -> Option<(ConnectionId, Option<&str>)> {
        match self {
            Self::Topics {
                connection, prefix, ..
            } => Some((*connection, prefix.as_deref())),
            Self::Search { connection, .. }
            | Self::Connect { connection }
            | Self::Disconnect { connection } => Some((*connection, None)),
            Self::History {
                connection, topic, ..
            }
            | Self::Export {
                connection, topic, ..
            }
            | Self::Focus {
                connection, topic, ..
            }
            | Self::Publish {
                connection, topic, ..
            }
            | Self::PublishBytes {
                connection, topic, ..
            }
            | Self::ClearRetained { connection, topic } => {
                Some((*connection, Some(topic.as_str())))
            }
            Self::Watch {
                connection, filter, ..
            }
            | Self::Latest {
                connection, filter, ..
            } => Some((*connection, Some(filter.as_str()))),
            _ => None,
        }
    }

    pub fn online_only(&self) -> bool {
        self.is_write() || matches!(self, Self::Focus { .. } | Self::Watch { .. })
    }

    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Self::Publish { .. }
                | Self::PublishBytes { .. }
                | Self::ClearRetained { .. }
                | Self::Connect { .. }
                | Self::Disconnect { .. }
        )
    }

    pub fn validate(&self) -> Result<(), Error> {
        fn range(name: &str, value: usize, min: usize, max: usize) -> Result<(), Error> {
            if (min..=max).contains(&value) {
                Ok(())
            } else {
                Err(Error::invalid(format!(
                    "{name} must be between {min} and {max} (got {value})."
                )))
            }
        }
        match self {
            Self::Topics { limit, .. }
            | Self::Search { limit, .. }
            | Self::Latest { limit, .. }
            | Self::History { limit, .. } => range("--limit", *limit, 1, MAX_ROWS)?,
            Self::Watch { count, .. } => range("--count", *count, 1, MAX_ROWS)?,
            _ => {}
        }
        let publish = match self {
            Self::Publish { payload, qos, .. } => Some((payload.len(), *qos)),
            Self::PublishBytes { payload, qos, .. } => Some((payload.len(), *qos)),
            _ => None,
        };
        if let Some((len, qos)) = publish {
            range("--qos", usize::from(qos), 0, 2)?;
            range("Publish payload size in bytes", len, 0, MAX_WRITE_BYTES)?;
        }
        if let Self::Message {
            decode,
            save_to,
            save_decoded_to,
            ..
        } = self
            && save_decoded_to.is_some()
        {
            if save_to.is_some() {
                return Err(Error::invalid(
                    "Choose either --save-to or --save-decoded-to.",
                ));
            }
            if matches!(decode, Decode::Original) {
                return Err(Error::invalid(
                    "--save-decoded-to requires auto or a compression codec.",
                ));
            }
        }
        match self {
            Self::History { max_bytes, .. } | Self::Latest { max_bytes, .. } => {
                range("--max-bytes", *max_bytes, 1, MAX_INLINE_BYTES)?
            }
            _ => {}
        }
        let size =
            |value: &Option<String>, max| value.as_ref().is_none_or(|text| text.len() <= max);
        let valid = match self {
            Self::Topics {
                prefix,
                after,
                depth,
                ..
            } => {
                if let Some(depth) = depth {
                    range("--depth", *depth, 1, 32)?;
                }
                size(prefix, 65535) && size(after, 65535)
            }
            Self::Latest { after, .. } => size(after, 65535),
            Self::Search { query, after, .. } => {
                !query.is_empty() && query.len() <= 1024 && size(after, 65535)
            }
            Self::History {
                since_ns,
                until_ns,
                cursor,
                ..
            } => {
                since_ns.is_none_or(|ns| ns >= 0)
                    && until_ns.is_none_or(|ns| ns >= 0)
                    && !since_ns
                        .zip(*until_ns)
                        .is_some_and(|(since, until)| since > until)
                    && size(cursor, 512)
            }
            Self::Watch { timeout_ms, .. } => (1..=30_000).contains(timeout_ms),
            Self::Message {
                save_to,
                save_decoded_to,
                ..
            } => save_to
                .iter()
                .chain(save_decoded_to)
                .all(|path| !path.is_empty() && path.len() <= 4096),
            Self::Export { out, .. } => !out.is_empty() && out.len() <= 4096,
            _ => true,
        };
        if valid {
            Ok(())
        } else {
            Err(Error::invalid(
                "Arguments exceed a limit or are inconsistent.",
            ))
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    AgentDisabled,
    AppNotRunning,
    PermissionDenied,
    Busy,
    HistoryInvalidated,
    InvalidArguments,
    NotFound,
    Io,
    Decode,
    Connection,
    Internal,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Error {
    pub code: Code,
    pub message: String,
}
impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Code::InvalidArguments, message)
    }
}
impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Online,
    Offline,
    Unknown,
}

#[derive(Deserialize, Serialize)]
pub struct Response {
    pub mode: Mode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Error>,
}
impl Response {
    pub fn new(mode: Mode, result: Result<Value, Error>) -> Self {
        match result {
            Ok(data) => Self {
                mode,
                data: Some(data),
                error: None,
            },
            Err(error) => Self {
                mode,
                data: None,
                error: Some(error),
            },
        }
    }
}

pub fn timestamp(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| i64::try_from(duration.as_nanos()).ok())
        .unwrap_or(0)
}

//! Bounded numeric history for a topic chart.

use app_core::{Compression, Content, CoreError, CoreHandle};
use domain::{ConnectionId, MessageId, TopicId};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

pub const MAX_CHART_MESSAGES: usize = 500;
pub(super) use app_core::MAX_CHART_SAMPLE_BYTES as MAX_NUMERIC_PAYLOAD_BYTES;
const MAX_PREVIEW_MESSAGES: usize = 48;

#[derive(Clone, Debug, PartialEq)]
pub struct ChartPoint {
    pub id: MessageId,
    pub received_at: SystemTime,
    pub value: f64,
}

#[derive(Clone, Debug, Default)]
pub struct ChartData {
    pub points: Vec<ChartPoint>,
    /// Messages skipped because payloads were missing, too large, or non-numeric.
    pub skipped: usize,
    pub truncated: bool,
    cache: Option<ChartCache>,
}
#[derive(Clone, Debug)]
struct ChartCache {
    source: ChartSource,
    values: HashMap<MessageId, Option<f64>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChartSource {
    connection: ConnectionId,
    topic: TopicId,
    path: Option<String>,
    compression: Compression,
}

#[derive(Default)]
pub struct ChartSeries<'a> {
    pub points: &'a [ChartPoint],
    pub skipped: usize,
    pub truncated: bool,
}

impl ChartData {
    /// Points come from newest-first history pages consumed in reverse order.
    pub fn series_since(&self, threshold: Option<SystemTime>) -> ChartSeries<'_> {
        let start = threshold.map_or(0, |time| {
            self.points.partition_point(|p| p.received_at < time)
        });
        ChartSeries {
            points: &self.points[start..],
            skipped: self.skipped,
            truncated: self.truncated,
        }
    }
}

fn parse_scalar(value: &str) -> Option<f64> {
    let text = value.trim();
    let number = if text.eq_ignore_ascii_case("on") || text.eq_ignore_ascii_case("true") {
        1.0
    } else if text.eq_ignore_ascii_case("off") || text.eq_ignore_ascii_case("false") {
        0.0
    } else if text.contains(',') && !text.contains('.') && text.matches(',').count() == 1 {
        text.replace(',', ".").parse().ok()?
    } else {
        text.parse().ok()?
    };
    f64::is_finite(number).then_some(number)
}

/// Parse dot-prop paths, preserving escaped dots and bracketed array indices.
fn path_segments(path: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    let mut part = String::new();
    let mut chars = path.chars().peekable();
    let mut after_dot = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                part.push(chars.next()?);
                after_dot = false;
            }
            '.' => {
                if part.is_empty() {
                    return None;
                }
                segments.push(std::mem::take(&mut part));
                after_dot = true;
            }
            '[' => {
                if after_dot {
                    return None;
                }
                if !part.is_empty() {
                    segments.push(std::mem::take(&mut part));
                }
                let mut index = String::new();
                let mut closed = false;
                for ch in chars.by_ref() {
                    if ch == ']' {
                        closed = true;
                        break;
                    }
                    if !ch.is_ascii_digit() {
                        return None;
                    }
                    index.push(ch);
                }
                if index.is_empty() || !closed {
                    return None;
                }
                segments.push(index);
                if chars.peek() == Some(&'.') {
                    chars.next();
                    after_dot = true;
                } else if chars.peek().is_some_and(|ch| *ch != '[') {
                    return None;
                }
            }
            ']' => return None,
            _ => {
                part.push(ch);
                after_dot = false;
            }
        }
    }
    if !part.is_empty() {
        segments.push(part);
    } else if path.ends_with('.') {
        return None;
    }
    (!segments.is_empty()).then_some(segments)
}

/// Parse a scalar payload or a nested JSON value selected by a dot-separated path.
pub fn numeric_payload(payload: &[u8], path: Option<&str>) -> Option<f64> {
    let text = std::str::from_utf8(payload).ok()?;
    match path.filter(|path| !path.is_empty()) {
        None => parse_scalar(text).or_else(|| {
            serde_json::from_str::<String>(text)
                .ok()
                .and_then(|value| parse_scalar(&value))
        }),
        Some(path) => {
            let parsed = crate::json_entries::structured(text)?;
            let value =
                path_segments(path)?
                    .iter()
                    .try_fold(&parsed, |value, segment| match value {
                        crate::json_entries::Json::Object(object) => {
                            let mut matches = object.iter().filter(|(key, _)| key == segment);
                            let value = &matches.next()?.1;
                            matches.next().is_none().then_some(value)
                        }
                        crate::json_entries::Json::Array(array) => {
                            segment.parse::<usize>().ok().and_then(|i| array.get(i))
                        }
                        _ => None,
                    })?;
            match value {
                crate::json_entries::Json::Scalar(value) => numeric_json_value(value),
                _ => None,
            }
        }
    }
}

pub(super) fn numeric_json_value(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(number) => number.as_f64().filter(|n| n.is_finite()),
        serde_json::Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        serde_json::Value::String(text) => parse_scalar(text),
        _ => None,
    }
}

/// Load at most 500 recent messages and fetch their payloads sequentially.
/// No retained payload bytes survive an iteration.
#[cfg(test)]
pub async fn load_chart(
    core: CoreHandle,
    connection: ConnectionId,
    topic: TopicId,
    path: Option<String>,
) -> Result<ChartData, CoreError> {
    load_chart_cached(
        core,
        connection,
        topic,
        path,
        Compression::Auto,
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .await
}

/// Reuse parsed values for unchanged message IDs. At most 500 entries are
/// retained. A change in the source, field path or decode mode invalidates the cache.
pub async fn load_chart_cached(
    core: CoreHandle,
    connection: ConnectionId,
    topic: TopicId,
    path: Option<String>,
    compression: Compression,
    previous: Option<ChartData>,
    cancelled: Arc<AtomicBool>,
) -> Result<ChartData, CoreError> {
    load_recent(
        core,
        ChartSource {
            connection,
            topic,
            path,
            compression,
        },
        previous,
        cancelled,
        MAX_CHART_MESSAGES,
    )
    .await
}

/// A hover should not compete with the full history load of a pinned chart.
pub(super) async fn load_preview(
    core: CoreHandle,
    connection: ConnectionId,
    topic: TopicId,
    path: Option<String>,
    compression: Compression,
) -> Result<ChartData, CoreError> {
    load_recent(
        core,
        ChartSource {
            connection,
            topic,
            path,
            compression,
        },
        None,
        Arc::default(),
        MAX_PREVIEW_MESSAGES,
    )
    .await
}

async fn load_recent(
    core: CoreHandle,
    source: ChartSource,
    previous: Option<ChartData>,
    cancelled: Arc<AtomicBool>,
    max_messages: usize,
) -> Result<ChartData, CoreError> {
    let mut old = previous
        .and_then(|data| data.cache)
        .filter(|cache| cache.source == source)
        .map(|cache| cache.values)
        .unwrap_or_default();
    let mut messages = Vec::new();
    let mut cursor = None;
    let mut truncated = false;
    while messages.len() < max_messages {
        if cancelled.load(Ordering::Relaxed) {
            return Err(CoreError::Stopped);
        }
        let limit = (max_messages - messages.len()).min(200);
        let page = core
            .history(source.connection, source.topic, cursor, limit)
            .await?;
        messages.extend(page.messages);
        cursor = page.next;
        truncated = cursor.is_some();
        if cursor.is_none() {
            break;
        }
    }
    let mut data = ChartData {
        truncated,
        ..Default::default()
    };
    let mut values = HashMap::with_capacity(messages.len());
    for message in messages.into_iter().rev() {
        if cancelled.load(Ordering::Relaxed) {
            return Err(CoreError::Stopped);
        }
        let parsed = if let Some(cached) = old.remove(&message.id) {
            cached
        } else if message.payload_len > MAX_NUMERIC_PAYLOAD_BYTES as u64 {
            None
        } else {
            match core
                .preview_chart_sample(message.id, source.compression)
                .await
            {
                Ok(sample) if sample.fallback.is_none() && !sample.preview.truncated => {
                    match sample.preview.content {
                        Content::Text(text) => {
                            numeric_payload(text.as_bytes(), source.path.as_deref())
                        }
                        Content::Bytes(_) => None,
                    }
                }
                Ok(_) => None,
                // Retry transiently unavailable payloads on the next refresh.
                Err(CoreError::PayloadExpired | CoreError::NotFound) => {
                    data.skipped += 1;
                    continue;
                }
                Err(error) => return Err(error),
            }
        };
        values.insert(message.id, parsed);
        if let Some(value) = parsed {
            data.points.push(ChartPoint {
                id: message.id,
                received_at: message.received_at,
                value,
            });
        } else {
            data.skipped += 1;
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(CoreError::Stopped);
    }
    data.cache = Some(ChartCache { source, values });
    Ok(data)
}

/// Extents with padding for a constant series and finite normalized positions.
pub fn bounds(points: &[ChartPoint]) -> Option<(SystemTime, SystemTime, f64, f64)> {
    let first = points.first()?;
    let (mut min, mut max) = (first.value, first.value);
    for point in points.iter().skip(1) {
        min = min.min(point.value);
        max = max.max(point.value);
    }
    if matches!(min, 0.0 | 1.0) && matches!(max, 0.0 | 1.0) {
        (min, max) = (0.0, 1.0);
    } else if min == max {
        let padding = (min.abs() * 0.5).max(f64::MIN_POSITIVE);
        let lower = min - padding;
        let upper = max + padding;
        if lower.is_finite() {
            min = lower;
        }
        if upper.is_finite() {
            max = upper;
        }
    }
    Some((first.received_at, points.last()?.received_at, min, max))
}

#[cfg(test)]
fn normalized(points: &[ChartPoint]) -> Vec<(f32, f32)> {
    let Some(domain) = bounds(points) else {
        return Vec::new();
    };
    normalized_in_domain(points, domain)
}

pub(super) fn normalized_in_domain(
    points: &[ChartPoint],
    (start, end, min, max): (SystemTime, SystemTime, f64, f64),
) -> Vec<(f32, f32)> {
    let duration = end
        .duration_since(start)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64();
    points
        .iter()
        .map(|point| {
            let x = if duration == 0.0 {
                0.5
            } else {
                point
                    .received_at
                    .duration_since(start)
                    .unwrap_or(Duration::ZERO)
                    .as_secs_f64()
                    / duration
            };
            // Keep off-screen points outside the plot for clipping, but bound
            // their coordinates before handing them to the canvas tessellator.
            let y = value_fraction(point.value, min, max).clamp(-32.0, 33.0);
            (x.clamp(0.0, 1.0) as f32, y as f32)
        })
        .collect()
}

pub(super) fn value_fraction(value: f64, min: f64, max: f64) -> f64 {
    let span = max - min;
    if span.is_infinite() {
        // Divide before subtracting only when a normal subtraction overflows;
        // otherwise division can collapse adjacent floats to the same value.
        (value * 0.5 - min * 0.5) / (max * 0.5 - min * 0.5)
    } else {
        (value - min) / span
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use archive_sqlite::repository::{ArchiveRecord, Repository, RetentionPolicy};
    use bytes::Bytes;
    use domain::{MessageMeta, PayloadState, QoS, TopicId, TopicName};

    #[test]
    fn numeric_values_and_nested_json() {
        for (input, expected) in [
            ("1.25", 1.25),
            (" 2,5 ", 2.5),
            ("ON", 1.0),
            ("off", 0.0),
            ("true", 1.0),
        ] {
            assert_eq!(numeric_payload(input.as_bytes(), None), Some(expected));
        }
        assert_eq!(
            numeric_payload(
                br#"{"sensor":{"values":[false,"3.2"]}}"#,
                Some("sensor.values.1")
            ),
            Some(3.2)
        );
        assert_eq!(numeric_payload(br#""2.5""#, None), Some(2.5));
        assert_eq!(numeric_payload(br#""off""#, None), Some(0.0));
        assert_eq!(
            numeric_payload(br#"{"a.b":[{"v":4}]}"#, Some(r"a\.b[0].v")),
            Some(4.0)
        );
        assert_eq!(numeric_payload(br#"{"a":[1]}"#, Some("a[0")), None);
        assert_eq!(numeric_payload(br#"{"a":[1]}"#, Some("a[0].")), None);
        assert_eq!(
            numeric_payload(br#"{"sensor":{"values":[false]}}"#, Some("sensor.values.0")),
            Some(0.0)
        );
        for value in ["", "nan", "infinity", "4x", "{}"] {
            assert_eq!(numeric_payload(value.as_bytes(), None), None);
        }
        assert_eq!(numeric_payload(&[255], None), None);
        assert_eq!(numeric_payload(br#"{"x":1}"#, Some("y")), None);
    }

    #[test]
    fn duplicate_keys_in_chart_history_are_skipped_only_on_ambiguous_path() {
        let payload = br#"{"x":1,"x":2,"nested":{"a":3,"a":4,"b":5},"other":6}"#;
        assert_eq!(numeric_payload(payload, Some("x")), None);
        assert_eq!(numeric_payload(payload, Some("nested.a")), None);
        assert_eq!(numeric_payload(payload, Some("nested.b")), Some(5.0));
        assert_eq!(numeric_payload(payload, Some("other")), Some(6.0));
        assert_eq!(
            numeric_payload(br#"{"nested":{"a":1},"nested":{"a":2}}"#, Some("nested.a")),
            None
        );
    }

    #[test]
    fn positions_handle_constant_equal_time_and_large_values() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(10);
        let point = |value| ChartPoint {
            id: MessageId::new(),
            received_at: at,
            value,
        };
        let positions = normalized(&[point(8.0), point(8.0)]);
        assert_eq!(positions, vec![(0.5, 0.5), (0.5, 0.5)]);
        let positions = normalized(&[point(-1e300), point(1e300)]);
        assert_eq!(positions, vec![(0.5, 0.0), (0.5, 1.0)]);
        for values in [
            [f64::MAX, f64::MAX],
            [-f64::MAX, f64::MAX],
            [f64::from_bits(1), f64::from_bits(2)],
            [1e300, f64::from_bits(1e300f64.to_bits() + 1)],
        ] {
            assert!(
                normalized(&[point(values[0]), point(values[1])])
                    .iter()
                    .all(|(x, y)| x.is_finite() && y.is_finite())
            );
        }
        assert!(normalized(&[]).is_empty());
    }

    #[test]
    fn trailing_series_includes_equal_timestamps_and_preserves_summary() {
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let point = |offset, value| ChartPoint {
            id: MessageId::new(),
            received_at: at + Duration::from_secs(offset),
            value,
        };
        let data = ChartData {
            points: vec![point(0, 2.0), point(5, 3.0), point(5, 4.0)],
            skipped: 1,
            truncated: true,
            ..Default::default()
        };
        let filtered = data.series_since(Some(at + Duration::from_secs(5)));
        assert_eq!(filtered.points, &data.points[1..]);
        assert_eq!(filtered.skipped, 1);
        assert!(filtered.truncated);
        assert!(
            data.series_since(Some(at + Duration::from_secs(6)))
                .points
                .is_empty()
        );
        assert_eq!(data.series_since(None).points, data.points);
    }

    #[tokio::test]
    async fn compressed_history_feeds_hover_and_pinned_charts_and_respects_decode_mode() {
        let dir = std::env::temp_dir().join(format!("mqtt-chart-lz4-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let connection = ConnectionId::new();
        let topic = TopicName::new("test/lz4").unwrap();
        // Each raw LZ4 block here is a single literal run. The JSON samples
        // include the same trailing NUL as messages from C-string publishers.
        let messages: &[&[u8]] = &[
            b"\x80{\"x\":3}\0",
            br#"{"x":5}"#,
            b"\x80{\"x\":8}\0",
            b"\xff",
        ];
        let records: Vec<_> = messages
            .iter()
            .enumerate()
            .map(|(index, &payload)| ArchiveRecord {
                topic: topic.clone(),
                payload: Bytes::from_static(payload),
                meta: MessageMeta {
                    id: MessageId::new(),
                    connection_id: connection,
                    topic_id: TopicId(1),
                    received_at: SystemTime::UNIX_EPOCH
                        + Duration::from_secs(1_700_000_000 + index as u64),
                    qos: QoS::AtMostOnce,
                    retain: false,
                    duplicate: false,
                    payload_len: payload.len() as u64,
                    properties: None,
                    payload_state: PayloadState::PendingArchive,
                },
            })
            .collect();
        Repository::open(dir.join("history.sqlite"))
            .unwrap()
            .append_batch(&records)
            .unwrap();

        let core = CoreHandle::open(dir.clone()).unwrap();
        let topic = core.topic_id(connection, topic).await.unwrap();
        let path = Some("x".to_owned());
        let hover = load_preview(
            core.clone(),
            connection,
            topic,
            path.clone(),
            Compression::Auto,
        )
        .await
        .unwrap();
        let pinned = load_chart(core.clone(), connection, topic, path.clone())
            .await
            .unwrap();
        let values = |chart: &ChartData| {
            chart
                .points
                .iter()
                .map(|point| point.value)
                .collect::<Vec<_>>()
        };
        assert_eq!(values(&hover), [3., 5., 8.]);
        assert_eq!(pinned.points, hover.points);
        assert_eq!(pinned.skipped, 1);

        let manual = load_chart_cached(
            core.clone(),
            connection,
            topic,
            path.clone(),
            Compression::Codec(app_core::Codec::Lz4Block),
            Some(pinned),
            Arc::default(),
        )
        .await
        .unwrap();
        assert_eq!(values(&manual), [3., 8.]);
        let original = load_chart_cached(
            core.clone(),
            connection,
            topic,
            path,
            Compression::Original,
            Some(manual),
            Arc::default(),
        )
        .await
        .unwrap();
        assert_eq!(values(&original), [5.]);
        assert_eq!(original.skipped, 3);
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn loads_newest_500_archive_messages_in_time_order_and_skips_invalid() {
        let dir = std::env::temp_dir().join(format!("mqtt-chart-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let connection = ConnectionId::new();
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        {
            let mut archive = Repository::open(dir.join("history.sqlite")).unwrap();
            let records: Vec<_> = (0..503u64)
                .map(|i| {
                    let payload = match i {
                        501 => Bytes::from_static(b"not numeric"),
                        502 => Bytes::from(vec![b'x'; 4097]),
                        _ => Bytes::from(i.to_string()),
                    };
                    ArchiveRecord {
                        topic: TopicName::new("sensor/value").unwrap(),
                        meta: MessageMeta {
                            id: MessageId::new(),
                            connection_id: connection,
                            topic_id: TopicId(1),
                            received_at: start + Duration::from_secs(i),
                            qos: QoS::AtMostOnce,
                            retain: false,
                            duplicate: false,
                            payload_len: payload.len() as u64,
                            properties: None,
                            payload_state: PayloadState::PendingArchive,
                        },
                        payload,
                    }
                })
                .collect();
            archive.append_batch(&records[..500]).unwrap();
            archive.append_batch(&records[500..]).unwrap();
        }
        let core = CoreHandle::open(dir.clone()).unwrap();
        let topic = core
            .topic_id(connection, TopicName::new("sensor/value").unwrap())
            .await
            .unwrap();
        let chart = load_chart(core.clone(), connection, topic, None)
            .await
            .unwrap();
        assert!(chart.truncated);
        assert_eq!(chart.skipped, 2);
        assert_eq!(chart.points.len(), 498);
        assert_eq!(chart.points.first().unwrap().value, 3.0);
        assert_eq!(chart.points.last().unwrap().value, 500.0);
        assert!(
            chart
                .points
                .windows(2)
                .all(|w| w[0].received_at <= w[1].received_at)
        );
        let cached = load_chart_cached(
            core.clone(),
            connection,
            topic,
            None,
            Compression::Auto,
            Some(chart.clone()),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();
        assert_eq!(cached.points, chart.points);
        assert_eq!(cached.skipped, chart.skipped);
        assert_eq!(cached.cache.as_ref().unwrap().values.len(), 500);
        let preview = load_preview(core.clone(), connection, topic, None, Compression::Auto)
            .await
            .unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.skipped, 2);
        assert_eq!(preview.points.len(), 46);
        assert_eq!(preview.points.first().unwrap().value, 455.0);
        assert_eq!(preview.points.last().unwrap().value, 500.0);
        let changed_path = load_chart_cached(
            core.clone(),
            connection,
            topic,
            Some("value".into()),
            Compression::Auto,
            Some(cached),
            Arc::new(AtomicBool::new(false)),
        )
        .await
        .unwrap();
        assert!(changed_path.points.is_empty());
        assert_eq!(changed_path.skipped, 500);
        assert!(matches!(
            load_chart_cached(
                core.clone(),
                connection,
                topic,
                None,
                Compression::Auto,
                None,
                Arc::new(AtomicBool::new(true))
            )
            .await,
            Err(CoreError::Stopped)
        ));
        core.shutdown().await.unwrap();
        {
            let mut archive = Repository::open(dir.join("history.sqlite")).unwrap();
            archive
                .prune(RetentionPolicy {
                    max_logical_bytes: None,
                    max_messages: Some(2),
                    before: None,
                    max_tombstones: 10,
                })
                .unwrap();
        }
        let reopened = CoreHandle::open(dir.clone()).unwrap();
        let topic = reopened
            .topic_id(connection, TopicName::new("sensor/value").unwrap())
            .await
            .unwrap();
        let chart = load_chart(reopened.clone(), connection, topic, None)
            .await
            .unwrap();
        assert!(!chart.truncated);
        assert_eq!(chart.skipped, 2);
        assert!(chart.points.is_empty());
        reopened.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}

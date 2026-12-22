use super::settings::MIB;
use super::*;

impl AppSettings {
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

pub(super) fn validate_profile(profile: &ConnectionProfile) -> Result<(), ConfigError> {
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

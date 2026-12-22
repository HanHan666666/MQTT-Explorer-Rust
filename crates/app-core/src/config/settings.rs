use super::*;

pub(super) const MIB: u64 = 1024 * 1024;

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
}

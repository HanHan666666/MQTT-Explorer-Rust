//! A bounded message comparison for the Value panel.

use std::{collections::VecDeque, rc::Rc, time::Duration};

use app_core::{
    Compression, Content, CoreHandle, Format, ValueFallback, ValuePreview, ValueSource,
    config::ValueViewMode,
};
use domain::{ConnectionId, MessageId, MessageMeta, TopicId};
use gpui_kit::{
    AppContext as _, BackgroundExecutor, Context, Entity, SharedString, Task, Window,
    component::{
        ActiveTheme as _,
        diff::{DiffFile, DiffState},
        input::EditorState,
    },
};
use similar::{Algorithm, ChangeTag, TextDiff};

use super::{
    Explorer,
    chart_data::MAX_NUMERIC_PAYLOAD_BYTES,
    chart_fields::{self, ChartField, ChartablePayload},
    syntax_ui,
};

const MAX_INPUT_BYTES: u64 = 32 * 1024;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_LINES: usize = 512;
const MAX_OVERRIDES: usize = 32;
pub(super) const VALUE_DIFF_PATH: &str = "payload";

/// Diff always runs from an older value to the latest value. Selecting an old
/// History row replaces the default reference (the immediately previous value).
fn reference_message(
    rows: &[MessageMeta],
    topic: TopicId,
    selected: MessageId,
) -> Option<(&MessageMeta, bool)> {
    let connection = rows.iter().find(|row| row.id == selected)?.connection_id;
    let mut messages = rows
        .iter()
        .filter(|message| message.topic_id == topic && message.connection_id == connection);
    let latest = messages.next()?;
    if latest.id == selected {
        messages.next().map(|previous| (previous, true))
    } else if messages.any(|message| message.id == selected) {
        Some((latest, false))
    } else {
        None
    }
}

#[derive(Default)]
pub(super) enum Comparison {
    #[default]
    None,
    Equal,
    TooLarge,
    Unavailable,
    Changes {
        added: usize,
        removed: usize,
        lines: usize,
    },
}

impl Comparison {
    pub(super) fn label(&self, is_latest: bool) -> Option<String> {
        let compared = if is_latest {
            "previous message"
        } else {
            "selected history"
        };
        match self {
            Self::None => None,
            Self::Equal => Some(format!("No changes compared with {compared}")),
            Self::TooLarge => Some("Payload is too large to compare; showing the value".into()),
            Self::Unavailable => Some("Comparison unavailable; showing the value".into()),
            Self::Changes { added, removed, .. } => {
                Some(format!("+{added} −{removed} lines · Latest vs. {compared}"))
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct DiffTarget {
    reference: MessageId,
    reference_bytes: u64,
    selected_is_latest: bool,
}

pub(super) struct ValueComparison {
    pub(super) displayed: Option<MessageId>,
    pub(super) displayed_pair: Option<[MessageId; 2]>,
    pub(super) enabled: bool,
    pub(super) status: Comparison,
    pub(super) selected_is_latest: bool,
    pub(super) model: Entity<DiffState>,
    /// One-based source positions in the preview, or on the modified side of a diff.
    pub(super) chart_fields: Rc<[ChartField]>,
    /// The selected preview before layout-only formatting for the chart gutter.
    pub(super) copy_override: Option<SharedString>,
    pub(super) source: ValueSource,
    pub(super) fallback: Option<ValueFallback>,
    pub(super) displayed_compression: Compression,
    overrides: VecDeque<((ConnectionId, String), Compression)>,
    highlight_theme: Option<SharedString>,
    task: Option<Task<()>>,
}

impl ValueComparison {
    pub(super) fn new(cx: &mut Context<Explorer>) -> Self {
        Self {
            displayed: None,
            displayed_pair: None,
            enabled: true,
            status: Comparison::None,
            selected_is_latest: true,
            model: cx.new(|cx| {
                DiffState::new([], cx)
                    .with_context_lines(None)
                    .with_inline_unit(None)
            }),
            chart_fields: Rc::default(),
            copy_override: None,
            source: ValueSource::Original,
            fallback: None,
            displayed_compression: Compression::Auto,
            overrides: VecDeque::new(),
            highlight_theme: None,
            task: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.task = None;
        self.displayed = None;
        self.displayed_pair = None;
        self.status = Comparison::None;
        self.chart_fields = Rc::default();
        self.copy_override = None;
        self.source = ValueSource::Original;
        self.fallback = None;
        self.displayed_compression = Compression::Auto;
    }

    pub(super) fn copy_value(&self, preview: &EditorState) -> SharedString {
        self.copy_override
            .clone()
            .unwrap_or_else(|| preview.value())
    }

    pub(super) fn diff_lines(&self) -> Option<usize> {
        match self.status {
            Comparison::Changes { lines, .. } => Some(lines),
            _ => None,
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn sync_highlighting(&mut self, cx: &mut Context<Explorer>) {
        let name = cx.theme().theme_name().clone();
        if self.highlight_theme.as_ref() == Some(&name) {
            return;
        }
        self.highlight_theme = Some(name);
        let theme = cx.theme().highlight_theme.clone();
        self.model.update(cx, |model, cx| {
            model.set_syntax_highlighter(
                move |language, text| syntax_ui::preview_highlights(language, text, theme.as_ref()),
                cx,
            );
        });
    }
}

impl Explorer {
    pub(super) fn value_compression(&self) -> Compression {
        self.topic_compression(self.selection.topic_path())
    }

    pub(super) fn topic_compression(&self, path: &str) -> Compression {
        self.value_comparison
            .overrides
            .iter()
            .find_map(|((connection, topic), mode)| {
                (self.selected_connection == Some(*connection) && path == topic).then_some(*mode)
            })
            .unwrap_or_default()
    }

    pub(super) fn set_value_compression(
        &mut self,
        mode: Compression,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(connection), Some(_)) = (self.selected_connection, self.selection.topic()) else {
            return;
        };
        if self.value_compression() != mode {
            let overrides = &mut self.value_comparison.overrides;
            let topic = self.selection.topic_path();
            overrides.retain(|((id, path), _)| *id != connection || path != topic);
            if mode != Compression::Auto {
                if overrides.len() >= MAX_OVERRIDES {
                    overrides.pop_front();
                }
                overrides.push_back(((connection, topic.to_owned()), mode));
            }
            // The inline chart's newest message ID can stay the same even when
            // it needs a new set of values under a different decoding mode.
            self.scalar_chart = Default::default();
        } else if self.value_comparison.fallback.is_none() {
            return;
        }
        self.reload_message_value(window, cx);
    }

    pub(super) fn reload_message_value(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selection.message() {
            self.show_message(id, window, cx);
        } else {
            self.value_comparison.reset();
        }
        cx.notify();
    }

    pub(super) fn set_value_comparison(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        let mode = if enabled {
            ValueViewMode::Diff
        } else {
            ValueViewMode::Preview
        };
        if settings.value_view_mode != mode {
            settings.value_view_mode = mode;
            self.persist_preferences(cx);
        }
        if self.sync_value_view_mode() {
            self.reload_message_value(window, cx);
        }
    }

    pub(super) fn sync_value_view_mode(&mut self) -> bool {
        let enabled = self
            .settings
            .as_ref()
            .map(|settings| settings.value_view_mode)
            .unwrap_or_default()
            == ValueViewMode::Diff;
        std::mem::replace(&mut self.value_comparison.enabled, enabled) != enabled
    }

    pub(super) fn load_message_value(
        &mut self,
        id: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let rows = &self.history.rows;
        let Some(meta) = rows.iter().find(|row| row.id == id) else {
            return;
        };
        let properties = meta
            .properties
            .as_ref()
            .map(super::properties_preview)
            .unwrap_or_else(|| "No MQTT 5 properties".into());
        let reference = self
            .selection
            .topic()
            .filter(|_| self.value_comparison.enabled)
            .and_then(|topic| reference_message(rows, topic, id));
        let pair = reference.map(|(reference, selected_is_latest)| {
            ordered_pair(id, reference.id, selected_is_latest)
        });
        let target = reference.map(|(reference, selected_is_latest)| {
            if meta.payload_len.max(reference.payload_len) > MAX_INPUT_BYTES {
                Err(Comparison::TooLarge)
            } else {
                Ok(DiffTarget {
                    reference: reference.id,
                    reference_bytes: reference.payload_len,
                    selected_is_latest,
                })
            }
        });
        let format = if self.format == Format::Raw {
            Format::Hex
        } else {
            self.format
        };
        let revision = self.selection.value_revision();
        let compression = self.value_compression();
        let wire_bytes = meta.payload_len;
        // Keep the last complete value on screen until its replacement (including
        // its diff, markers and caption) can be installed in one GPUI update.
        self.value_comparison.task = Some(cx.spawn_in(window, async move |view, cx| {
            let ready = PreparedValue::load(
                core,
                (id, wire_bytes),
                format,
                compression,
                target,
                cx.background_executor(),
            )
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.selection.value_revision() != revision {
                    return;
                }
                let comparison = &mut this.value_comparison;
                comparison.task = None;
                comparison.displayed = Some(id);
                comparison.displayed_pair = pair;
                comparison.status = ready.status;
                comparison.selected_is_latest = ready.selected_is_latest;
                comparison.copy_override = ready.copy_override;
                comparison.chart_fields = ready.fields.into();
                comparison.source = ready.source;
                comparison.fallback = ready.fallback;
                comparison.displayed_compression = compression;
                if matches!(comparison.status, Comparison::Changes { .. }) {
                    comparison
                        .model
                        .update(cx, |model, cx| model.set_files(ready.files, cx));
                }
                this.scalar_chart.eligible = ready.scalar;
                this.sync_scalar_chart(cx);
                this.preview_lines = ready.preview_lines;
                this.fields.preview.update(cx, |state, cx| {
                    if state.language_name() != ready.language {
                        state.set_highlighter(ready.language, cx);
                    }
                    state.set_value(ready.text, window, cx);
                });
                this.fields
                    .properties_preview
                    .update(cx, |state, cx| state.set_value(properties, window, cx));
                cx.notify();
            });
        }));
    }
}

fn ordered_pair(
    selected: MessageId,
    reference: MessageId,
    selected_is_latest: bool,
) -> [MessageId; 2] {
    if selected_is_latest {
        [reference, selected]
    } else {
        [selected, reference]
    }
}

struct PreparedValue {
    text: String,
    copy_override: Option<SharedString>,
    preview_lines: usize,
    scalar: bool,
    status: Comparison,
    selected_is_latest: bool,
    files: Vec<DiffFile>,
    fields: Vec<ChartField>,
    language: &'static str,
    source: ValueSource,
    fallback: Option<ValueFallback>,
}

impl PreparedValue {
    async fn load(
        core: CoreHandle,
        (id, wire_bytes): (MessageId, u64),
        format: Format,
        compression: Compression,
        target: Option<Result<DiffTarget, Comparison>>,
        executor: &BackgroundExecutor,
    ) -> Self {
        let result = core.preview_value(id, format, compression).await;
        let reference = if let Some(Ok(target)) = &target
            && result.as_ref().is_ok_and(|value| {
                value.fallback.is_none()
                    && !value.preview.truncated
                    && value_size(value) <= MAX_INPUT_BYTES as usize
            }) {
            core.preview_value(target.reference, format, compression)
                .await
                .ok()
        } else {
            None
        };
        executor
            .spawn(async move {
                let mut ready = Self {
                    text: String::new(),
                    copy_override: None,
                    preview_lines: 1,
                    scalar: false,
                    status: Comparison::None,
                    selected_is_latest: true,
                    files: Vec::new(),
                    fields: Vec::new(),
                    language: "text",
                    source: ValueSource::Original,
                    fallback: None,
                };
                let mut chartable = false;
                let mut selected_size = 0;
                let mut selected_truncated = false;
                match result {
                    Ok(value) => {
                        selected_size = value_size(&value);
                        chartable = chartable_preview(&value, wire_bytes);
                        let ValuePreview {
                            preview,
                            source,
                            format,
                            fallback,
                        } = value;
                        selected_truncated = preview.truncated;
                        ready.text = match preview.content {
                            Content::Text(text) => text,
                            Content::Bytes(bytes) => bytes
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<Vec<_>>()
                                .join(" "),
                        };
                        ready.source = source;
                        ready.fallback = fallback;
                        if !selected_truncated {
                            ready.language = syntax_ui::language_for_preview(format, &ready.text);
                        }
                        if preview.truncated {
                            let kind = if source == ValueSource::Original {
                                "original"
                            } else {
                                "decoded"
                            };
                            ready.text.push_str(&format!(
                                "\n\n[Preview truncated; {kind} {selected_size} bytes]"
                            ));
                        }
                    }
                    Err(error) => ready.text = format!("Unable to load payload: {error}"),
                }
                if let Some(target) = target {
                    match (target, reference) {
                        (Err(status), _) => ready.status = status,
                        (Ok(_), _)
                            if ready.fallback.is_none()
                                && (selected_truncated
                                    || selected_size > MAX_INPUT_BYTES as usize) =>
                        {
                            ready.status = Comparison::TooLarge;
                        }
                        (Ok(_), Some(ref value))
                            if value_size(value) > MAX_INPUT_BYTES as usize
                                || value.preview.truncated =>
                        {
                            ready.status = Comparison::TooLarge;
                        }
                        (Ok(target), Some(reference)) if reference.fallback.is_none() => {
                            let reference_chartable =
                                chartable_preview(&reference, target.reference_bytes);
                            if let Content::Text(reference) = reference.preview.content {
                                ready.selected_is_latest = target.selected_is_latest;
                                let (older, newer, markers) = if target.selected_is_latest {
                                    (reference.as_str(), ready.text.as_str(), chartable)
                                } else {
                                    (ready.text.as_str(), reference.as_str(), reference_chartable)
                                };
                                (ready.status, ready.files, ready.fields) =
                                    compare_values(older, newer, format, markers);
                            } else {
                                ready.status = Comparison::Unavailable;
                            }
                        }
                        _ => ready.status = Comparison::Unavailable,
                    }
                }
                if chartable {
                    ready.prepare_chart_gutter();
                }
                ready.preview_lines = ready.text.lines().take(8).count().max(1);
                ready
            })
            .await
    }

    fn prepare_chart_gutter(&mut self) {
        match chart_fields::inspect(&self.text) {
            ChartablePayload::Scalar => self.scalar = true,
            ChartablePayload::Json { pretty, fields }
                if !matches!(self.status, Comparison::Changes { .. })
                    && !fields.is_empty()
                    && comparison_size_ok(&pretty) =>
            {
                self.fields = fields;
                // Each chart field needs its own visible row. Keep the selected
                // preview for Copy value when it differs from the editor text.
                if self.text != pretty {
                    self.copy_override = Some(std::mem::replace(&mut self.text, pretty).into());
                }
            }
            _ => {}
        }
    }
}

fn value_size(value: &ValuePreview) -> usize {
    match value.source {
        ValueSource::Original => value.preview.total_input_bytes,
        ValueSource::Decompressed { bytes, .. } => bytes,
    }
}

fn chartable_preview(value: &ValuePreview, wire_bytes: u64) -> bool {
    value.fallback.is_none()
        && !value.preview.truncated
        && matches!(value.format, Format::Utf8 | Format::Json)
        && wire_bytes <= MAX_NUMERIC_PAYLOAD_BYTES as u64
        && value_size(value) <= MAX_NUMERIC_PAYLOAD_BYTES
}

fn compare_values(
    older: &str,
    newer: &str,
    format: Format,
    chartable: bool,
) -> (Comparison, Vec<DiffFile>, Vec<ChartField>) {
    let language = syntax_ui::language_for_preview(format, newer);
    // Compare structured JSON by line, even when both messages arrived as one
    // line. The Value copy action still uses the decoded preview, not these rows.
    if matches!(format, Format::Utf8 | Format::Json) && language == "json" {
        let pretty = |text: &str| {
            let value = super::json_entries::structured(text)?;
            serde_json::to_string_pretty(&value).ok()
        };
        if chartable
            && let ChartablePayload::Json {
                pretty: newer,
                fields,
            } = chart_fields::inspect(newer)
        {
            let formatted_older = pretty(older);
            let (status, files) = compare(
                formatted_older.as_deref().unwrap_or(older),
                &newer,
                language,
            );
            // A fallback displays the selected payload, which may use a
            // different line layout from the latest payload's diff markers.
            let fields = if matches!(status, Comparison::Changes { .. }) {
                fields
            } else {
                Vec::new()
            };
            return (status, files, fields);
        }
        if let (Some(older), Some(newer)) = (pretty(older), pretty(newer)) {
            let (status, files) = compare(&older, &newer, language);
            return (status, files, Vec::new());
        }
    }
    let (status, files) = compare(older, newer, language);
    (status, files, Vec::new())
}

fn comparison_size_ok(text: &str) -> bool {
    text.len() <= MAX_OUTPUT_BYTES && text.lines().take(MAX_LINES + 1).count() <= MAX_LINES
}

/// This is called on the background executor. Keep both work and rendered
/// output bounded even for alternating lines or very long binary previews.
fn compare(older: &str, newer: &str, language: &'static str) -> (Comparison, Vec<DiffFile>) {
    if !comparison_size_ok(older) || !comparison_size_ok(newer) {
        return (Comparison::TooLarge, Vec::new());
    }
    if older == newer {
        return (Comparison::Equal, Vec::new());
    }
    let diff = TextDiff::configure()
        .algorithm(Algorithm::Myers)
        .timeout(Duration::from_millis(30))
        .diff_lines(older, newer);
    let (mut added, mut removed, mut lines) = (0, 0, 0);
    for change in diff.iter_all_changes() {
        lines += 1;
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let patch = diff
        .unified_diff()
        .context_radius(MAX_LINES)
        .header("a/payload", "b/payload")
        // MQTT values often have no final newline. The git-only hint would
        // take up an extra display row; the decoded preview remains exact.
        .missing_newline_hint(false)
        .to_string();
    match DiffFile::parse(&patch) {
        Ok(files) if !files.is_empty() => (
            Comparison::Changes {
                added,
                removed,
                lines,
            },
            files
                .into_iter()
                .map(|file| file.with_language(language))
                .collect(),
        ),
        _ => (Comparison::Unavailable, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Comparison, Format, VALUE_DIFF_PATH, compare, compare_values, ordered_pair,
        reference_message,
    };
    use domain::{ConnectionId, MessageId, MessageMeta, PayloadState, QoS, TopicId};

    #[test]
    fn reference_tracks_history_selection_without_crossing_topics() {
        let connection_id = ConnectionId::new();
        let first = TopicId(1);
        let other = TopicId(2);
        let make = |topic_id| MessageMeta {
            id: MessageId::new(),
            connection_id,
            topic_id,
            received_at: std::time::SystemTime::now(),
            qos: QoS::AtMostOnce,
            retain: false,
            duplicate: false,
            payload_len: 1,
            properties: None,
            payload_state: PayloadState::PendingArchive,
        };
        let rows = [make(first), make(other), make(first), make(first)];
        let reference = |index: usize| {
            reference_message(&rows, first, rows[index].id)
                .map(|(message, is_latest)| (message.id, is_latest))
        };
        assert_eq!(reference(0), Some((rows[2].id, true)));
        assert_eq!(reference(3), Some((rows[0].id, false)));
        assert_eq!(reference(1), None);
        let pair = |index| {
            reference(index).map(|(id, is_latest)| ordered_pair(rows[index].id, id, is_latest))
        };
        assert_eq!(pair(0), Some([rows[2].id, rows[0].id]));
        assert_eq!(pair(3), Some([rows[3].id, rows[0].id]));
    }

    #[test]
    fn comparison_produces_renderable_changes_including_empty_values() {
        for (older, newer, expected) in [
            ("温度: 21", "温度: 22", (1, 1)),
            ("", "online\n", (1, 0)),
            ("online\n", "", (0, 1)),
            ("a\n\nlast\n", "a\n\nother\n", (1, 1)),
        ] {
            let (comparison, files) = compare(older, newer, "text");
            let Comparison::Changes { added, removed, .. } = comparison else {
                panic!("expected renderable changes for {older:?} and {newer:?}");
            };
            assert_eq!((added, removed), expected);
            assert_eq!(files.len(), 1);
        }
        assert!(matches!(
            compare("same", "same", "text").0,
            Comparison::Equal
        ));
        assert!(matches!(
            compare(&"x\n".repeat(513), "short", "text").0,
            Comparison::TooLarge
        ));
    }

    #[test]
    fn duplicate_json_keys_are_preserved_and_compared_in_both_views() {
        let (status, _, _) =
            compare_values(r#"{"x":1,"x":2}"#, r#"{"x":3,"x":2}"#, Format::Utf8, true);
        assert!(matches!(
            status,
            Comparison::Changes {
                added: 1,
                removed: 1,
                ..
            }
        ));
        let older = r#"{"x":1,"x":2,"nested":{"v":3,"v":4},"safe":5}"#;
        let newer = r#"{"x":9,"x":2,"nested":{"v":8,"v":4},"safe":5}"#;
        for chartable in [false, true] {
            let (status, files, fields) = compare_values(older, newer, Format::Json, chartable);
            assert!(matches!(
                status,
                Comparison::Changes {
                    added: 2,
                    removed: 2,
                    ..
                }
            ));
            assert_eq!(files.len(), 1);
            if chartable {
                assert_eq!(
                    fields.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
                    ["safe"]
                );
            } else {
                assert!(fields.is_empty());
            }
        }
    }

    #[test]
    fn decoded_value_keeps_numeric_field_markers_in_plain_and_diff_views() {
        use super::{
            ChartField, ChartablePayload, Content, MAX_NUMERIC_PAYLOAD_BYTES, ValuePreview,
            ValueSource, chart_fields, chartable_preview,
        };
        let text = r#"{"info":{"alarmCnt":0,"sign":31},"seq":14548,"time":1795404103}"#;
        let mut preview = ValuePreview {
            preview: app_core::Preview {
                content: Content::Text(text.into()),
                total_input_bytes: text.len(),
                truncated: false,
            },
            source: ValueSource::Decompressed {
                codec: app_core::Codec::Lz4Block,
                bytes: text.len() + 1,
            },
            format: Format::Utf8,
            fallback: None,
        };
        assert!(chartable_preview(&preview, 111));
        let paths = |fields: Vec<ChartField>| {
            fields
                .into_iter()
                .map(|field| field.path)
                .collect::<Vec<_>>()
        };
        let ChartablePayload::Json { fields, .. } = chart_fields::inspect(text) else {
            panic!("expected chartable JSON");
        };
        let expected = ["info.alarmCnt", "info.sign", "seq", "time"];
        assert_eq!(paths(fields), expected);
        let (_, _, fields) = compare_values(
            &text.replace("14548", "14547"),
            text,
            preview.format,
            chartable_preview(&preview, 111),
        );
        assert_eq!(paths(fields), expected);
        assert!(!chartable_preview(
            &preview,
            MAX_NUMERIC_PAYLOAD_BYTES as u64 + 1
        ));
        preview.source = ValueSource::Decompressed {
            codec: app_core::Codec::Lz4Block,
            bytes: MAX_NUMERIC_PAYLOAD_BYTES + 1,
        };
        assert!(!chartable_preview(&preview, 111));
    }

    #[test]
    fn chart_fields_use_the_modified_source_positions_not_the_diff_row_index() {
        let older = r#"{"count":10,"removed":7,"status":"idle"}"#;
        let newer = r#"{"count":11,"nested":[true],"status":"idle"}"#;
        let (comparison, files, fields) = compare_values(older, newer, Format::Utf8, true);
        assert!(matches!(
            comparison,
            Comparison::Changes {
                added: 4,
                removed: 2,
                ..
            }
        ));
        assert_eq!(files[0].path().as_ref(), VALUE_DIFF_PATH);
        assert_eq!(
            fields
                .iter()
                .map(|field| (field.line, field.path.as_str()))
                .collect::<Vec<_>>(),
            [(2, "count"), (4, "nested[0]")]
        );
        assert!(
            compare_values(older, newer, Format::Utf8, false)
                .2
                .is_empty()
        );
    }

    #[test]
    fn equal_json_comparison_does_not_supply_markers_to_the_selected_value() {
        // The selected value exceeds the chart limit due to whitespace. It
        // still compares equal, but cannot use the latest value's row numbers.
        let padding = " ".repeat(super::MAX_NUMERIC_PAYLOAD_BYTES);
        let latest = r#"{"count":11}"#;
        let selected = format!("{padding}\n\n{latest}");
        let (status, files, fields) = compare_values(&selected, latest, Format::Utf8, true);
        assert!(matches!(status, Comparison::Equal));
        assert!(files.is_empty());
        assert!(fields.is_empty());
    }
}

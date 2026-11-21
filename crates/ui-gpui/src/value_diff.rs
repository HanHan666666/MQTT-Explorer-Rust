//! A bounded message comparison for the Value panel.

use std::{rc::Rc, time::Duration};

use app_core::{Content, Format};
use domain::{MessageId, MessageMeta, TopicId};
use gpui_kit::{
    AppContext as _, Context, Entity, SharedString, Task, Window,
    component::{
        ActiveTheme as _,
        diff::{DiffFile, DiffState},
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
    Loading,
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
            Self::None | Self::Loading => None,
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
    selected_is_latest: bool,
}

pub(super) struct ValueComparison {
    pub(super) enabled: bool,
    pub(super) status: Comparison,
    pub(super) selected_is_latest: bool,
    pub(super) model: Entity<DiffState>,
    /// One-based source positions on the modified side (the latest message).
    pub(super) chart_fields: Rc<[ChartField]>,
    pub(super) json_lines: Option<usize>,
    highlight_theme: Option<SharedString>,
    task: Option<Task<()>>,
}

impl ValueComparison {
    pub(super) fn new(cx: &mut Context<Explorer>) -> Self {
        Self {
            enabled: true,
            status: Comparison::None,
            selected_is_latest: true,
            model: cx.new(|cx| {
                DiffState::new([], cx)
                    .with_context_lines(None)
                    .with_inline_unit(None)
            }),
            chart_fields: Rc::default(),
            json_lines: None,
            highlight_theme: None,
            task: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.task = None;
        self.status = Comparison::None;
        self.chart_fields = Rc::default();
        self.json_lines = None;
    }

    pub(super) fn set_json(
        &mut self,
        pretty: &str,
        fields: Vec<ChartField>,
        cx: &mut Context<Explorer>,
    ) {
        if fields.is_empty() || !comparison_size_ok(pretty) {
            return;
        }
        self.json_lines = Some(pretty.lines().count());
        self.chart_fields = fields.into();
        self.model.update(cx, |model, cx| {
            model.set_files(
                [DiffFile::unchanged(VALUE_DIFF_PATH, pretty).with_language("json")],
                cx,
            );
        });
    }

    pub(super) fn visible_lines(&self) -> Option<usize> {
        match self.status {
            Comparison::Changes { lines, .. } => Some(lines),
            _ => self.json_lines,
        }
    }

    pub(super) fn start(
        &mut self,
        rows: &[MessageMeta],
        topic: Option<TopicId>,
        selected: MessageId,
    ) -> Option<DiffTarget> {
        self.reset();
        if !self.enabled {
            return None;
        }
        let (reference, selected_is_latest) = reference_message(rows, topic?, selected)?;
        let selected = rows.iter().find(|message| message.id == selected)?;
        self.selected_is_latest = selected_is_latest;
        if selected.payload_len.max(reference.payload_len) > MAX_INPUT_BYTES {
            self.status = Comparison::TooLarge;
            return None;
        }
        self.status = Comparison::Loading;
        Some(DiffTarget {
            reference: reference.id,
            selected_is_latest,
        })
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
    pub(super) fn set_value_comparison(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.value_comparison.enabled == enabled {
            return;
        }
        self.value_comparison.enabled = enabled;
        if let Some(id) = self.selected_message {
            let paused = self.paused;
            self.select_message(id, window, cx);
            self.paused = paused;
        } else {
            self.value_comparison.reset();
        }
        cx.notify();
    }

    pub(super) fn load_value_diff(
        &mut self,
        target: DiffTarget,
        text: String,
        format: Format,
        chartable: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let revision = self.decode_revision;
        self.value_comparison.task = Some(cx.spawn(async move |view, cx| {
            let reference = core.decode(target.reference, format).await;
            let (status, files, fields) = match reference {
                Ok(app_core::Preview {
                    content: Content::Text(reference),
                    truncated: false,
                    total_input_bytes,
                    ..
                }) => {
                    cx.background_executor()
                        .spawn(async move {
                            let (older, newer, chartable) = if target.selected_is_latest {
                                (reference, text, chartable)
                            } else {
                                (
                                    text,
                                    reference,
                                    total_input_bytes <= MAX_NUMERIC_PAYLOAD_BYTES,
                                )
                            };
                            compare_values(&older, &newer, format, chartable)
                        })
                        .await
                }
                _ => (Comparison::Unavailable, Vec::new(), Vec::new()),
            };
            let _ = view.update(cx, |this, cx| {
                if this.decode_revision != revision || !this.value_comparison.enabled {
                    return;
                }
                this.value_comparison.status = status;
                if matches!(this.value_comparison.status, Comparison::Changes { .. }) {
                    this.value_comparison.chart_fields = fields.into();
                    this.value_comparison
                        .model
                        .update(cx, |model, cx| model.set_files(files, cx));
                }
                cx.notify();
            });
        }));
    }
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
            let value = serde_json::from_str::<serde_json::Value>(text).ok()?;
            (value.is_object() || value.is_array())
                .then(|| serde_json::to_string_pretty(&value).ok())
                .flatten()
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
    use super::{Comparison, Format, VALUE_DIFF_PATH, compare, compare_values, reference_message};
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
}

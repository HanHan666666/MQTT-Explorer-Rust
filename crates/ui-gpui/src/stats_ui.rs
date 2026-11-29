//! Topic statistics and workspace diagnostics.

use super::*;
use app_core::{ConnectionSummary, QuotaLevel, TopicStats};
use gpui_kit::component::{Icon, tooltip::Tooltip};
use sidebar_ui::{card, card_header};

const DIAGNOSTICS: &str = "Connection & storage diagnostics";

impl Explorer {
    pub(super) fn stats_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        card("statistics-panel", "Statistics", cx)
            .child(card_header(
                "stats-panel",
                "Stats",
                self.stats_open,
                |this, _| this.stats_open = !this.stats_open,
                [],
                cx,
            ))
            .when(self.stats_open, |panel| {
                let topic = match self.selection.topic_stats() {
                    Some(stats) => section("stats-selected-topic", "Selected topic", cx)
                        .child(hint("Branch totals include this topic.", cx))
                        .children(topic_metrics(stats).map(|row| row.render(cx))),
                    None => section("stats-selected-topic", "Selected topic", cx).child(hint(
                        if self.selection.topic().is_some() {
                            "Waiting for topic totals…"
                        } else {
                            "Select a topic to see its local history totals."
                        },
                        cx,
                    )),
                };
                panel.child(
                    div()
                        .px(ui_px(24., cx))
                        .pb(ui_px(24., cx))
                        .flex()
                        .flex_col()
                        .gap(ui_px(8., cx))
                        .child(topic)
                        .child(self.diagnostics_toggle(cx))
                        .when_some(self.snapshot.as_ref(), |body, snapshot| {
                            let theme = cx.theme();
                            let (quota_message, quota_color) = match snapshot.quota_level {
                                QuotaLevel::Normal => (None, theme.foreground),
                                QuotaLevel::Warning => (
                                    Some("Archive usage has reached 80% of its limit."),
                                    theme.warning,
                                ),
                                QuotaLevel::Critical => (
                                    Some("Archive usage has reached 95% of its limit."),
                                    theme.danger,
                                ),
                            };
                            body.when_some(quota_message, |body, message| {
                                body.child(storage_warning("stats-quota", message, quota_color, cx))
                            })
                            .when(snapshot.degraded, |body| {
                                body.child(storage_warning(
                                    "stats-storage-degraded",
                                    "Archive writes are degraded. Check storage, then retry.",
                                    theme.danger,
                                    cx,
                                ))
                                .child(
                                    Button::new("retry-archive")
                                        .label("Retry archive")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(core) = this.core.clone() {
                                                this.action(
                                                    async move { core.flush().await },
                                                    "Archive retry completed",
                                                    cx,
                                                );
                                            }
                                        })),
                                )
                            })
                            .when(self.diagnostics_open, |body| {
                                body.child(connection_section(&snapshot.connections, cx))
                                    .child(storage_section(snapshot, cx))
                            })
                        })
                        .when(self.diagnostics_open && self.snapshot.is_none(), |body| {
                            body.child(hint("Waiting for application service…", cx))
                        }),
                )
            })
            .into_any_element()
    }

    fn diagnostics_toggle(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id("stats-diagnostics")
            .focusable()
            .tab_stop(true)
            .role(Role::Button)
            .aria_label(DIAGNOSTICS)
            .aria_expanded(self.diagnostics_open)
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(ui_px(6., cx))
            .px(ui_px(4., cx))
            .py(ui_px(5., cx))
            .rounded_sm()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .hover(|row| row.bg(cx.theme().muted))
            .focus(|row| row.bg(rgba(0x335c6730)))
            .child(
                Icon::new(if self.diagnostics_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(ui_px(14., cx))
                .flex_shrink_0(),
            )
            .child(div().min_w_0().child(DIAGNOSTICS))
            .on_click(cx.listener(|this, _, _, cx| {
                this.diagnostics_open = !this.diagnostics_open;
                cx.notify();
            }))
    }
}

fn section(id: &'static str, title: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(title)
        .min_w_0()
        .flex()
        .flex_col()
        .gap(ui_px(3., cx))
        .px(ui_px(10., cx))
        .py(ui_px(7., cx))
        .rounded_md()
        .bg(cx.theme().muted)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
}

fn hint(message: &'static str, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(message)
}

fn storage_warning(
    id: &'static str,
    message: &'static str,
    color: Hsla,
    cx: &App,
) -> Stateful<Div> {
    div()
        .id(id)
        .px(ui_px(8., cx))
        .py(ui_px(5., cx))
        .rounded_sm()
        .bg(color.opacity(0.12))
        .text_sm()
        .text_color(color)
        .child(message)
}

fn topic_metrics(stats: TopicStats) -> [Metric; 3] {
    [
        Metric::count(
            "Messages on this topic",
            stats.messages,
            "Local messages on the exact topic, including empty payloads.",
        ),
        Metric::count(
            "Messages in this branch",
            stats.subtree_messages,
            "Local messages on this topic and all descendants, including empty payloads.",
        ),
        Metric::count(
            "Topics with a value",
            stats.topics_with_payload as u64,
            "Topics in this branch whose latest payload is nonempty, including this topic if it has one.",
        ),
    ]
}

fn connection_section(connections: &[ConnectionSummary], cx: &App) -> Stateful<Div> {
    let group = section("stats-connection-activity", "Connection activity", cx);
    if connections.is_empty() {
        group.child(hint("No tracked sessions.", cx))
    } else {
        group
            .child(hint("Totals across tracked sessions, not rates.", cx))
            .children(connection_metrics(connections).map(|row| row.render(cx)))
    }
}

fn connection_metrics(connections: &[ConnectionSummary]) -> [Metric; 9] {
    let total = |count: fn(&ConnectionSummary) -> u64| {
        connections.iter().map(count).fold(0, u64::saturating_add)
    };
    [
        Metric::count(
            "Messages accepted",
            total(|session| session.received_messages),
            "Incoming messages accepted by the app, not necessarily saved to disk.",
        ),
        Metric::bytes(
            "Payload data accepted",
            total(|session| session.received_bytes),
            "Raw payload bytes accepted by the app, excluding protocol overhead.",
        ),
        Metric::issue(
            "QoS 0 drops",
            total(|session| session.qos0_dropped),
            "Incoming QoS 0 messages dropped by the app.",
        ),
        Metric::issue(
            "QoS 1/2 refused",
            total(|session| session.unacknowledged_rejected),
            "Incoming QoS 1 or 2 messages refused without acknowledgement. Redelivery is not guaranteed.",
        ),
        Metric::issue(
            "Oversized payloads",
            total(|session| session.oversized),
            "Payloads above the configured size limit. These also count as drops or refusals.",
        ),
        Metric::issue(
            "Invalid topic names",
            total(|session| session.invalid_messages),
            "Messages with invalid topic names. These also count as drops or refusals.",
        ),
        Metric::issue(
            "Subscription errors",
            total(|session| session.subscription_errors),
            "Failures setting up, syncing or acknowledging subscriptions.",
        ),
        Metric::issue(
            "Publish request errors",
            total(|session| session.request_errors),
            "Local publish request admission failures or timeouts, not broker rejections.",
        ),
        Metric::count(
            "Successful retries",
            total(|session| session.reconnects),
            "Successful connections on the second or a later attempt.",
        ),
    ]
}

fn storage_section(snapshot: &Snapshot, cx: &App) -> Stateful<Div> {
    section("stats-local-storage", "Local storage", cx)
        .child(hint("Shared by all profiles in this workspace.", cx))
        .children(
            [
                Metric::bytes("Payload cache in RAM", snapshot.hot_bytes as u64, "Current hot payload bytes, not total application memory."),
                Metric::bytes("Archive on disk", snapshot.archive_bytes, "Disk space used by the history database and its SQLite sidecar files."),
                Metric::count("Old messages pruned", snapshot.evicted_messages, "Archive rows removed to stay within the storage quota since startup. Not incoming drops."),
            ]
            .map(|row| row.render(cx)),
        )
}

#[derive(Debug, PartialEq, Eq)]
enum ValueTone {
    Normal,
    Zero,
    Issue,
}

struct Metric {
    label: &'static str,
    value: String,
    detail: SharedString,
    tone: ValueTone,
}

impl Metric {
    fn count(label: &'static str, count: u64, detail: &'static str) -> Self {
        Self {
            label,
            value: format_count(count),
            detail: detail.into(),
            tone: if count == 0 {
                ValueTone::Zero
            } else {
                ValueTone::Normal
            },
        }
    }

    fn issue(label: &'static str, count: u64, detail: &'static str) -> Self {
        let mut metric = Self::count(label, count, detail);
        if count != 0 {
            metric.tone = ValueTone::Issue;
        }
        metric
    }

    fn bytes(label: &'static str, bytes: u64, detail: &'static str) -> Self {
        Self {
            label,
            value: format_bytes(bytes),
            detail: format!("{detail} Exact size: {} bytes.", format_count(bytes)).into(),
            tone: if bytes == 0 {
                ValueTone::Zero
            } else {
                ValueTone::Normal
            },
        }
    }

    fn render(self, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let color = match self.tone {
            ValueTone::Normal => theme.foreground,
            ValueTone::Zero => theme.muted_foreground,
            ValueTone::Issue => theme.warning,
        };
        div()
            .id(self.label)
            .role(Role::Label)
            .aria_label(format!("{}: {}", self.label, self.value))
            .aria_description(self.detail.clone())
            .tooltip(move |window, cx| {
                Tooltip::new(self.detail.clone())
                    .max_w(px(280.))
                    .build(window, cx)
            })
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap(ui_px(6., cx))
            .text_size(ui_px(13., cx))
            .child(div().flex_1().min_w(ui_px(96., cx)).child(self.label))
            .child(
                div()
                    .ml_auto()
                    .flex_shrink_0()
                    .text_right()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(self.value),
            )
    }
}

fn format_count(count: u64) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + (digits.len() - 1) / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let unit = (bytes.checked_ilog2().unwrap_or(0) / 10) as usize;
    if unit == 0 {
        return format!("{bytes} B");
    }
    let scale = 1u128 << (10 * unit);
    let tenths = (u128::from(bytes) * 10 + scale / 2) / scale;
    if tenths == 10_240 && unit + 1 < UNITS.len() {
        return format!("1.0 {}", UNITS[unit + 1]);
    }
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::{Metric, ValueTone, format_bytes, format_count, topic_metrics};
    use app_core::TopicStats;

    #[test]
    fn groups_counts_without_rounding() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(999), "999");
        assert_eq!(format_count(1_712_455), "1,712,455");
        assert_eq!(format_count(u64::MAX), "18,446,744,073,709,551,615");
    }

    #[test]
    fn displays_storage_in_binary_units_and_keeps_exact_bytes() {
        for (bytes, expected) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1.0 KiB"),
            (1536, "1.5 KiB"),
            (1024 * 1024 - 1, "1.0 MiB"),
            (351_698_773, "335.4 MiB"),
            (1_652_277_536, "1.5 GiB"),
            (u64::MAX, "16.0 EiB"),
        ] {
            assert_eq!(format_bytes(bytes), expected);
        }
        let metric = Metric::bytes("Archive on disk", 1_652_277_536, "History file sizes.");
        assert!(metric.detail.contains("1,652,277,536 bytes"));
    }

    #[test]
    fn selected_topic_and_branch_totals_use_distinct_fields() {
        let rows = topic_metrics(TopicStats {
            messages: 1,
            topics_with_payload: 2,
            subtree_messages: 5,
        });
        assert_eq!(
            rows.map(|metric| (metric.label, metric.value)),
            [
                ("Messages on this topic", "1".into()),
                ("Messages in this branch", "5".into()),
                ("Topics with a value", "2".into()),
            ]
        );
    }

    #[test]
    fn zero_issues_are_quiet_and_nonzero_issues_are_distinct_from_successes() {
        assert_eq!(Metric::issue("QoS 0 drops", 0, "").tone, ValueTone::Zero);
        assert_eq!(Metric::issue("QoS 0 drops", 1, "").tone, ValueTone::Issue);
        assert_eq!(
            Metric::count("Successful retries", 1, "").tone,
            ValueTone::Normal
        );
    }
}

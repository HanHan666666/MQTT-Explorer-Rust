//! The stacked Topic, Value, Publish and Stats workspace.

use super::*;
use gpui_kit::component::{
    Icon, Sizable as _,
    button::ButtonRounded,
    diff::{Diff, DiffHunkSeparator},
    theme::Theme,
};
use value_diff::Comparison;

const TEAL: u32 = 0x335c67;
pub(super) const VALUE_CARD_INDEX: usize = 1;
pub(super) const PUBLISH_CARD_INDEX: usize = 2;

fn card(id: &'static str, label: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label)
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(cx.theme().background)
        .border_b_1()
        .border_color(cx.theme().border)
}

/// Use a real disclosure control for keyboard and screen-reader activation.
/// Header tools are siblings, so using Copy or Delete never folds the card.
fn card_header(
    id: &'static str,
    title: &'static str,
    open: bool,
    state: fn(&mut Explorer) -> &mut bool,
    tools: impl IntoIterator<Item = AnyElement>,
    cx: &mut Context<Explorer>,
) -> Div {
    let toggle =
        move |this: &mut Explorer, _: &ClickEvent, _: &mut Window, cx: &mut Context<Explorer>| {
            let open = state(this);
            *open = !*open;
            cx.notify();
        };
    div()
        .flex()
        .items_center()
        .px(ui_px(24., cx))
        .h(ui_px(if open { 68. } else { 48. }, cx))
        .gap(ui_px(6., cx))
        .child(
            div()
                .id((id, 0usize))
                .role(Role::Button)
                .aria_label(title)
                .aria_expanded(open)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus(|d| d.bg(rgba(0x335c6730)))
                .h_full()
                .flex()
                .items_center()
                .text_size(ui_px(15., cx))
                .child(title)
                .on_click(cx.listener(toggle)),
        )
        .children(tools)
        .child(
            div()
                .id((id, 1usize))
                .h_full()
                .flex()
                .flex_1()
                .justify_end()
                .items_center()
                .cursor_pointer()
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(toggle))
                .child(
                    Icon::new(if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .size(ui_px(18., cx)),
                ),
        )
}

fn icon_button(id: &'static str, icon: IconName, label: &'static str, cx: &App) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .icon(icon)
        .accessibility_label(label)
        .tooltip(label)
        .w(ui_px(30., cx))
        .h(ui_px(30., cx))
}

fn editor_surface(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().muted
    } else {
        rgb(0xf6f6f6).into()
    }
}

fn gutter_surface(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().border
    } else {
        rgb(0xe8e8e8).into()
    }
}

/// Let the editor paint its own gutter and caret row. Putting a strip beside
/// it would create two gutters and would misalign the highlight when scrolling.
pub(super) fn sync_editor_palette(cx: &mut App) {
    let gutter = Some(gutter_surface(cx));
    let active = Some(if cx.theme().is_dark() {
        rgb(0x34404c).into()
    } else {
        rgb(0xdfe4ee).into()
    });
    let current = &cx.theme().highlight_theme.style;
    if current.editor_gutter_background != gutter || current.editor_active_line != active {
        Theme::update(cx, |theme| {
            let style = &mut std::sync::Arc::make_mut(&mut theme.highlight_theme).style;
            style.editor_gutter_background = gutter;
            style.editor_active_line = active;
        });
    }
}

fn history_bar(
    id: &'static str,
    label: &'static str,
    open: bool,
    count: usize,
    truncated: bool,
    state: fn(&mut Explorer) -> &mut bool,
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let accessible_count = if truncated {
        format!("at least {count} entries")
    } else {
        format!("{count} entries")
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("{label}, {accessible_count}"))
        .aria_expanded(open)
        .focusable()
        .tab_stop(true)
        .flex()
        .flex_1()
        .min_w_0()
        .h(ui_px(24., cx))
        .items_center()
        .gap(ui_px(6., cx))
        .pl(ui_px(3., cx))
        .cursor_pointer()
        .text_size(ui_px(14., cx))
        .hover(|d| d.bg(cx.theme().border))
        .focus(|d| d.bg(rgba(0x335c6730)))
        .child(if open { "▾" } else { "▸" })
        .child("History")
        .when(!open && count > 0, |d| {
            d.child(
                div()
                    .h(ui_px(18., cx))
                    .min_w(ui_px(18., cx))
                    .px(ui_px(4., cx))
                    .rounded_full()
                    .bg(rgb(TEAL))
                    .text_color(rgb(0xffffff))
                    .text_size(ui_px(11., cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if truncated {
                        format!("{count}+")
                    } else {
                        count.to_string()
                    }),
            )
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            *state(this) = !*state(this);
            cx.notify();
        }))
}

impl Explorer {
    pub(super) fn value_focus(&self, cx: &App) -> Option<FocusHandle> {
        if self.selected_message.is_some() {
            if matches!(self.value_comparison.status, Comparison::Changes { .. }) {
                return Some(self.value_comparison.model.focus_handle(cx));
            }
            if self
                .history
                .rows
                .iter()
                .any(|message| self.selected_message == Some(message.id) && message.payload_len > 0)
            {
                return Some(self.fields.preview.focus_handle(cx));
            }
        }
        None
    }

    pub(super) fn detail_sidebar(
        &mut self,
        width: Pixels,
        connected: bool,
        stats: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scrollbar = self.detail_scroll.clone();
        let topic = self.topic_details(connected, cx);
        let value = self.value_details(connected, cx);
        let publish = self.publish_details(cx);
        let stats = self.topic_stats(stats, cx);
        div()
            .w(width)
            .h_full()
            .min_w_0()
            .flex_shrink_0()
            .relative()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .child(
                div()
                    .id("detail-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scrollbar)
                    .flex()
                    .flex_col()
                    .gap(ui_px(14., cx))
                    .pr(px(12.))
                    .child(topic)
                    .child(value)
                    .child(publish)
                    .child(stats),
            )
            .child(
                Scrollbar::vertical(&scrollbar)
                    .mode(ScrollbarMode::Always)
                    .styles(|style| style.track(|track| track.width(px(12.)))),
            )
            .into_any_element()
    }

    fn topic_details(&self, connected: bool, cx: &mut Context<Self>) -> AnyElement {
        let path = &self.selected_topic_name;
        let tools = [
            icon_button("copy-topic", IconName::Copy, "Copy topic", cx)
                .disabled(path.is_empty())
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        this.selected_topic_name.clone(),
                    ));
                }))
                .into_any_element(),
            icon_button(
                "clear-retained-topic",
                IconName::Trash,
                "Clear retained topic",
                cx,
            )
            .disabled(path.is_empty() || !connected)
            .on_click(cx.listener(|this, _, window, cx| this.confirm_clear_retained(window, cx)))
            .into_any_element(),
        ];
        card("topic-details", "Selected topic", cx)
            .child(card_header(
                "topic-panel",
                "Topic",
                self.topic_open,
                |this| &mut this.topic_open,
                tools,
                cx,
            ))
            .when(self.topic_open, |d| {
                let chunks = breadcrumb_parts(path);
                d.child(
                    div()
                        .id("topic-path")
                        .min_h(ui_px(65., cx))
                        .px(ui_px(24., cx))
                        .pt(ui_px(12., cx))
                        .pb(ui_px(22., cx))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(4., cx))
                        .when(self.selected_topic.is_some(), |d| {
                            d.children(chunks.into_iter().enumerate().map(
                                |(index, (part, end))| {
                                    let path = path[..end].to_owned();
                                    let label = if part.is_empty() { " " } else { part };
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(ui_px(4., cx))
                                        .max_w_full()
                                        .min_w_0()
                                        .when(index > 0, |d| {
                                            d.child(div().flex_shrink_0().child("/"))
                                        })
                                        .child(
                                            Button::new(("topic-crumb", index))
                                                .ghost()
                                                .compact()
                                                .min_w(ui_px(28., cx))
                                                .max_w_full()
                                                .min_h(ui_px(28., cx))
                                                .h_auto()
                                                .px(ui_px(5., cx))
                                                .py(ui_px(4., cx))
                                                .rounded_sm()
                                                .bg(rgb(TEAL))
                                                .text_color(rgb(0xffffff))
                                                .shadow_sm()
                                                .label(label.to_owned())
                                                .accessibility_label(if path.is_empty() {
                                                    "Select empty topic level".to_owned()
                                                } else {
                                                    format!("Select topic: {path}")
                                                })
                                                .tooltip(path.clone())
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.select_topic_path(
                                                            path.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    },
                                                )),
                                        )
                                },
                            ))
                        }),
                )
            })
            .into_any_element()
    }

    fn value_details(&mut self, connected: bool, cx: &mut Context<Self>) -> AnyElement {
        let meta = self
            .history
            .rows
            .iter()
            .find(|m| Some(m.id) == self.selected_message)
            .cloned();
        let count = self.history.rows.len();
        let more = count > 0 && self.history.more;
        let tools = [
            icon_button("copy-preview", IconName::Copy, "Copy value", cx)
                .disabled(meta.is_none())
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        this.fields.preview.read(cx).value().to_string(),
                    ));
                }))
                .into_any_element(),
        ];
        card("value-details", "Message value and history", cx)
            .child(card_header(
                "value-panel",
                "Value",
                self.value_open,
                |this| &mut this.value_open,
                tools,
                cx,
            ))
            .when(self.value_open, |d| {
                d.child(
                    div()
                        .px(ui_px(24., cx))
                        .pb(ui_px(24., cx))
                        .min_h(ui_px(27., cx))
                        .flex()
                        .flex_col()
                        .gap(ui_px(14., cx))
                        .when_some(meta.as_ref(), |d, meta| {
                            d.child(self.value_view(meta, connected, cx))
                        })
                        .when(self.chart_open && self.selected_topic.is_some(), |d| {
                            d.child(self.inline_chart(cx))
                        })
                        .when(self.selected_topic.is_some(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .bg(gutter_surface(cx))
                                            .child(history_bar(
                                                "value-history",
                                                "Value history",
                                                self.history_open,
                                                count,
                                                more,
                                                |this| &mut this.history_open,
                                                cx,
                                            ))
                                            .when(meta.is_some() || self.chart_open, |d| {
                                                d.child(self.chart_toggle(cx))
                                            })
                                            .when(!self.chart_fields.is_empty(), |d| {
                                                d.child(self.plot_menu(cx))
                                            }),
                                    )
                                    .when(self.history_open, |d| {
                                        d.child(self.history_details(count, more, cx))
                                    }),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    fn value_view(
        &mut self,
        meta: &MessageMeta,
        connected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let timestamp = display_time(
            meta.received_at,
            self.settings
                .as_ref()
                .map(|s| s.time_format)
                .unwrap_or_default(),
        );
        let format = self.format;
        let view = cx.weak_entity();
        let format_menu = icon_button("value-format", IconName::Ellipsis, "Value format", cx)
            .h(ui_px(36., cx))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                [
                    ("Text (UTF-8)", Format::Utf8),
                    ("Formatted JSON", Format::Json),
                    ("Hex", Format::Hex),
                    ("Base64", Format::Base64),
                ]
                .into_iter()
                .fold(menu, |menu, (label, mode)| {
                    let view = view.clone();
                    menu.item(PopupMenuItem::new(label).checked(mode == format).on_click(
                        move |_, window, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if this.format == mode {
                                    return;
                                }
                                this.format = mode;
                                if let Some(id) = this.selected_message {
                                    let paused = this.paused;
                                    this.select_message(id, window, cx);
                                    this.paused = paused;
                                }
                                cx.notify();
                            });
                        },
                    ))
                })
            });
        let dark = cx.theme().is_dark();
        let mode_controls = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .child(
                div()
                    .id("value-view-mode")
                    .role(Role::Group)
                    .aria_label("Value display mode")
                    .flex()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_sm()
                    .overflow_hidden()
                    .children(
                        [
                            ("value-diff", IconName::Code, "Show differences", true),
                            (
                                "value-plain",
                                IconName::TextAlignStart,
                                "Show message value",
                                false,
                            ),
                        ]
                        .into_iter()
                        .map(|(id, icon, label, compare)| {
                            let active = self.value_comparison.enabled == compare;
                            icon_button(id, icon, label, cx)
                                .toggled(active)
                                .h(ui_px(34., cx))
                                .w(ui_px(46., cx))
                                .rounded(ButtonRounded::None)
                                .when(active, |d| {
                                    d.bg(if dark {
                                        cx.theme().border
                                    } else {
                                        rgb(0xe0e0e0).into()
                                    })
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_value_comparison(compare, window, cx)
                                }))
                        }),
                    ),
            )
            .child(format_menu);

        let details = div()
            .text_size(ui_px(14., cx))
            .ml_auto()
            .text_right()
            .min_w_0()
            .child(format!("QoS: {}", qos_number(meta.qos)))
            .child(div().italic().child(timestamp));
        let changed = if let Comparison::Changes { lines, .. } = self.value_comparison.status {
            Some(lines)
        } else {
            None
        };
        let summary = self
            .value_comparison
            .status
            .label(self.value_comparison.selected_is_latest);
        let value = if let Some(lines) = changed {
            self.value_comparison.sync_highlighting(cx);
            div()
                .h(ui_px(4. + lines.clamp(2, 8) as f32 * 21., cx))
                .min_w_0()
                .child(
                    Diff::new(&self.value_comparison.model)
                        .header_visible(false)
                        .line_number(false)
                        .hunk_separator(DiffHunkSeparator::Simple)
                        .bg(editor_surface(cx))
                        .border_0(),
                )
                .into_any_element()
        } else if meta.payload_len == 0 {
            div()
                .px(ui_px(6., cx))
                .py(ui_px(3., cx))
                .bg(editor_surface(cx))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Empty payload (0 bytes)")
                .into_any_element()
        } else {
            div()
                .flex()
                .bg(editor_surface(cx))
                .min_w_0()
                .child(
                    div()
                        .w(ui_px(32., cx))
                        .flex_shrink_0()
                        .bg(gutter_surface(cx)),
                )
                .child(
                    div().flex_1().min_w_0().overflow_hidden().child(
                        Editor::new(&self.fields.preview)
                            .xsmall()
                            .appearance(false)
                            .readonly(true)
                            .text_size(ui_px(12., cx))
                            .line_height(ui_px(16., cx))
                            .h(ui_px(8. + self.preview_lines as f32 * 16., cx))
                            .aria_label("Message payload preview"),
                    ),
                )
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap(ui_px(10., cx))
            .min_w_0()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(ui_px(6., cx))
                    .child(mode_controls)
                    .when(meta.retain, |d| {
                        d.child(
                            Button::new("clear-retained-value")
                                .ghost()
                                .compact()
                                .h(ui_px(24., cx))
                                .px(ui_px(6., cx))
                                .bg(rgb(0xffc107))
                                .text_color(rgb(0x262000))
                                .label(if connected { "RETAINED ×" } else { "RETAINED" })
                                .accessibility_label("Clear retained value on broker")
                                .tooltip("Clear this topic's retained payload")
                                .disabled(!connected)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_clear_retained(window, cx)
                                })),
                        )
                    })
                    .child(details),
            )
            .child(value)
            .when_some(summary, |d, summary| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary),
                )
            })
            .into_any_element()
    }

    fn chart_toggle(&self, cx: &mut Context<Self>) -> Button {
        icon_button(
            "toggle-chart",
            IconName::ChartLine,
            if self.chart_open {
                "Hide chart"
            } else {
                "Show chart"
            },
            cx,
        )
        .h(ui_px(24., cx))
        .toggled(self.chart_open)
        .on_click(cx.listener(|this, _, _, cx| {
            this.chart_cancel
                .store(true, std::sync::atomic::Ordering::Relaxed);
            this.chart_revision = this.chart_revision.wrapping_add(1);
            this.chart_loading = false;
            this.chart_open = !this.chart_open;
            if this.chart_open {
                this.refresh_chart(cx);
            }
            cx.notify();
        }))
    }

    fn plot_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let fields = self.chart_fields.clone();
        let view = cx.weak_entity();
        Button::new("chart-numeric-field")
            .ghost()
            .compact()
            .label("Plot ▾")
            .h(ui_px(24., cx))
            .accessibility_label("Add numeric value to charts")
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                fields.iter().fold(menu, |menu, (path, value)| {
                    let path = path.clone();
                    let view = view.clone();
                    let label = if path.is_empty() {
                        format!("Value: {value}")
                    } else {
                        format!("{path}: {value}")
                    };
                    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.chart_path = (!path.is_empty()).then_some(path.clone());
                            this.fields
                                .chart_path
                                .update(cx, |state, cx| state.set_value(path.clone(), window, cx));
                            this.chart_cancel
                                .store(true, std::sync::atomic::Ordering::Relaxed);
                            this.chart_revision = this.chart_revision.wrapping_add(1);
                            this.chart_loading = false;
                            this.chart = None;
                            this.chart_newest = None;
                            if this.chart_open && !this.chart_paused {
                                this.refresh_chart(cx);
                            }
                            this.pin_chart(cx);
                        });
                    }))
                })
            })
            .into_any_element()
    }

    fn history_details(&self, count: usize, more: bool, cx: &mut Context<Self>) -> AnyElement {
        let has_properties = self
            .history
            .rows
            .iter()
            .any(|meta| Some(meta.id) == self.selected_message && meta.properties.is_some());
        div()
            .flex()
            .flex_col()
            .gap(ui_px(6., cx))
            .pt(ui_px(8., cx))
            .min_w_0()
            .when(count == 0, |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().muted_foreground)
                        .child("No messages for this topic"),
                )
            })
            .when(count > 0, |d| {
                d.child(self.history_list(cx)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(4., cx))
                        .child(
                            Button::new("older")
                                .ghost()
                                .compact()
                                .label(if self.history_loading {
                                    "Loading…"
                                } else {
                                    "Load older"
                                })
                                .disabled(
                                    self.history_loading
                                        || !more
                                        || count >= history_ui::MAX_HISTORY_ROWS,
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
                        )
                        .children(
                            [
                                ("export-csv", "Export CSV", app_core::ExportFormat::Csv),
                                (
                                    "export-jsonl",
                                    "Export JSONL",
                                    app_core::ExportFormat::Jsonl,
                                ),
                            ]
                            .into_iter()
                            .map(|(id, label, format)| {
                                Button::new(id).ghost().compact().label(label).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.export(format, window, cx)
                                    }),
                                )
                            }),
                        ),
                )
            })
            .when(count > 0, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(if more && count >= history_ui::MAX_HISTORY_ROWS {
                            "Showing up to 500 messages"
                        } else if more {
                            "Showing recent messages"
                        } else {
                            "End of history"
                        }),
                )
            })
            .when(has_properties, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("MQTT 5 properties"),
                )
                .child(
                    Textarea::new(&self.fields.properties_preview)
                        .readonly(true)
                        .h(ui_px(70., cx))
                        .aria_label("Message MQTT 5 properties"),
                )
            })
            .into_any_element()
    }

    fn publish_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self
            .published
            .iter()
            .filter(|entry| Some(entry.connection) == self.selected_connection)
            .count();
        card("publish-details", "Publish message", cx)
            .child(card_header("publish-panel", "Publish", self.publish_open, |this| &mut this.publish_open, [], cx))
            .when(self.publish_open, |d| d.child(
                div().id("publish-composer").role(Role::Group).aria_label("Publish message composer")
                    .aria_description("Control+Enter publishes the current draft. Control+Shift+P focuses the payload editor.")
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform) {
                            window.prevent_default(); cx.stop_propagation(); this.publish_composer(cx);
                        }
                    }))
                    .px(ui_px(24., cx)).pt(ui_px(5., cx)).pb(ui_px(22., cx)).min_w_0().flex().flex_col()
                    .child(div().flex().flex_col().border_b_1().border_color(cx.theme().muted_foreground.opacity(0.65))
                        .child(div().text_size(ui_px(11., cx)).text_color(cx.theme().muted_foreground).child("Topic"))
                        .child(Input::new(&self.fields.topic).appearance(false).cleanable(true).px_0()
                            .h(ui_px(32., cx)).aria_label("Publish topic")))
                    .child(div().mt(ui_px(12., cx)).child(self.publish_mode_row(cx)))
                    .child(Editor::new(&self.fields.payload).xsmall().appearance(false)
                        .bg(editor_surface(cx)).h(ui_px(200., cx)).text_size(ui_px(12., cx))
                        .line_height(ui_px(16., cx)).aria_label("Publish payload"))
                    .child(self.publish_footer(cx))
                    .child(div().flex().items_center().mt(ui_px(16., cx)).bg(gutter_surface(cx))
                        .child(history_bar("publish-history", "Publish history", self.publish_history_open, count, false, |this| &mut this.publish_history_open, cx)))
                    .when(self.publish_history_open, |d| d.child(self.publish_history(cx)))
                    .when(self.publish_options_open, |d| d.child(self.publish_options(cx)))
            )).into_any_element()
    }

    fn publish_mode_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let radio = if cx.theme().is_dark() {
            rgb(0x77a6b1)
        } else {
            rgb(TEAL)
        };
        let inactive = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(ui_px(4., cx))
            .child(
                div()
                    .id("publish-modes")
                    .role(Role::Group)
                    .aria_label("Publish text format")
                    .flex()
                    .children(
                        [
                            ("payload-utf8", "raw", PayloadInputMode::Utf8),
                            ("payload-xml", "xml", PayloadInputMode::Xml),
                            ("payload-json", "json", PayloadInputMode::Json),
                        ]
                        .into_iter()
                        .map(|(id, label, mode)| {
                            let active = self.payload_mode == mode;
                            Button::new(id)
                                .ghost()
                                .compact()
                                .accessibility_label(format!("Publish format: {label}"))
                                .toggled(active)
                                .w(ui_px(56., cx))
                                .h(ui_px(58., cx))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(ui_px(8., cx))
                                        .child(div().text_size(ui_px(14., cx)).child(label))
                                        .child(
                                            div()
                                                .size(ui_px(20., cx))
                                                .rounded_full()
                                                .border_2()
                                                .border_color(if active {
                                                    radio.into()
                                                } else {
                                                    inactive
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(active, |d| {
                                                    d.child(
                                                        div()
                                                            .size(ui_px(10., cx))
                                                            .rounded_full()
                                                            .bg(radio),
                                                    )
                                                }),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.payload_mode = mode;
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(ui_px(6., cx))
                    .when(self.payload_mode == PayloadInputMode::Json, |d| {
                        d.child(
                            icon_button(
                                "format-publish-json",
                                IconName::TextAlignStart,
                                "Format JSON",
                                cx,
                            )
                            .rounded(ui_px(15., cx))
                            .bg(gutter_surface(cx))
                            .shadow_sm()
                            .on_click(cx.listener(
                                |this, _, window, cx| this.format_composer_json(window, cx),
                            )),
                        )
                    })
                    .child(
                        icon_button(
                            "import-payload-file",
                            IconName::Paperclip,
                            "Open payload file",
                            cx,
                        )
                        .tooltip("Open a payload file (up to 16 MiB)")
                        .disabled(self.import_pending)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.import_publish_file(window, cx)),
                        ),
                    ),
            )
            .child(
                Button::new("publish")
                    .bg(rgb(TEAL))
                    .text_color(rgb(0xffffff))
                    .icon(IconName::Navigation)
                    .h(ui_px(34., cx))
                    .shadow_sm()
                    .label("PUBLISH")
                    .disabled(self.selected_connection.is_none() || self.import_pending)
                    .on_click(cx.listener(|this, _, _, cx| this.publish_composer(cx))),
            )
            .into_any_element()
    }

    fn format_composer_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fields.payload.read(cx).text().len() > 1024 * 1024 {
            self.error = Some(
                "JSON formatting is limited to 1 MiB; publishing keeps the 16 MiB limit".into(),
            );
        } else {
            let value = self.fields.payload.read(cx).value();
            match serde_json::from_str::<serde_json::Value>(&value)
                .and_then(|v| serde_json::to_string_pretty(&v))
            {
                Ok(value) => {
                    self.error = None;
                    self.fields
                        .payload
                        .update(cx, |state, cx| state.set_value(value, window, cx));
                }
                Err(error) => self.error = Some(format!("Format error: {error}")),
            }
        }
        cx.notify();
    }

    fn publish_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let qos_view = cx.weak_entity();
        let encoding_view = cx.weak_entity();
        let mode = self.payload_mode;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(ui_px(10., cx))
            .mt(ui_px(12., cx))
            .child(
                Button::new("publish-options")
                    .ghost()
                    .compact()
                    .icon(IconName::Ellipsis)
                    .accessibility_label("Additional publish options")
                    .tooltip("MQTT 5 properties and saved subscriptions")
                    .toggled(self.publish_options_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.publish_options_open = !this.publish_options_open;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("binary-encoding")
                    .ghost()
                    .compact()
                    .label(match mode {
                        PayloadInputMode::Hex => "Hex ▾",
                        PayloadInputMode::Base64 => "Base64 ▾",
                        _ => "UTF-8 ▾",
                    })
                    .accessibility_label("Publish byte encoding")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        [
                            ("UTF-8", PayloadInputMode::Utf8),
                            ("Hex", PayloadInputMode::Hex),
                            ("Base64", PayloadInputMode::Base64),
                        ]
                        .into_iter()
                        .fold(menu, |menu, (label, encoding)| {
                            let view = encoding_view.clone();
                            let selected = match encoding {
                                PayloadInputMode::Utf8 => !matches!(
                                    mode,
                                    PayloadInputMode::Hex | PayloadInputMode::Base64
                                ),
                                _ => mode == encoding,
                            };
                            menu.item(PopupMenuItem::new(label).checked(selected).on_click(
                                move |_, _, cx| {
                                    let _ = view.update(cx, |this, cx| {
                                        this.payload_mode = encoding;
                                        cx.notify();
                                    });
                                },
                            ))
                        })
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui_px(4., cx))
                    .child(div().text_sm().child("QoS"))
                    .child(
                        Button::new("qos")
                            .ghost()
                            .compact()
                            .rounded(ButtonRounded::None)
                            .border_b_1()
                            .border_color(cx.theme().border)
                            .min_w(ui_px(44., cx))
                            .label(format!("{}  ▾", qos_number(self.qos)))
                            .accessibility_label(format!("Publish QoS: {}", qos_number(self.qos)))
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                [
                                    ("0", QoS::AtMostOnce),
                                    ("1", QoS::AtLeastOnce),
                                    ("2", QoS::ExactlyOnce),
                                ]
                                .into_iter()
                                .fold(
                                    menu,
                                    |menu, (label, qos)| {
                                        let view = qos_view.clone();
                                        menu.item(PopupMenuItem::new(label).on_click(
                                            move |_, _, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.qos = qos;
                                                    cx.notify();
                                                });
                                            },
                                        ))
                                    },
                                )
                            }),
                    ),
            )
            .child(
                Checkbox::new("retain")
                    .label("retain")
                    .checked(self.retain)
                    .on_change(cx.listener(|this, value, _, cx| {
                        this.retain = *value;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn publish_options(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(ui_px(6., cx))
            .pt(ui_px(12., cx))
            .min_w_0()
            .child(
                Button::new("publish-properties-toggle")
                    .toggled(self.publish_properties_open)
                    .label(if self.publish_properties_open {
                        "▾ MQTT 5 properties"
                    } else {
                        "▸ MQTT 5 properties"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.publish_properties_open = !this.publish_properties_open;
                        cx.notify();
                    })),
            )
            .when(self.publish_properties_open, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("Optional JSON, up to 16 KiB"),
                )
                .child(
                    Textarea::new(&self.fields.publish_properties)
                        .h(ui_px(60., cx))
                        .aria_label("MQTT 5 publish properties JSON"),
                )
            })
            .child(
                Button::new("subscriptions-toggle")
                    .toggled(self.subscriptions_open)
                    .label(format!(
                        "{} Saved subscriptions ({})",
                        if self.subscriptions_open {
                            "▾"
                        } else {
                            "▸"
                        },
                        self.saved_subscriptions.len()
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subscriptions_open = !this.subscriptions_open;
                        cx.notify();
                    })),
            )
            .when(self.subscriptions_open, |d| {
                d.child(self.subscription_controls(cx))
            })
            .into_any_element()
    }

    fn publish_history(&self, cx: &mut Context<Self>) -> AnyElement {
        let entries = self
            .published
            .iter()
            .filter(|entry| Some(entry.connection) == self.selected_connection);
        div()
            .flex()
            .flex_col()
            .gap(ui_px(4., cx))
            .pt(ui_px(8., cx))
            .min_w_0()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if entries.clone().next().is_some() {
                        "Queued in this session; broker acceptance is not confirmed"
                    } else {
                        "No publishes queued in this session"
                    }),
            )
            .children(entries.cloned().enumerate().map(|(index, entry)| {
                let label = format!(
                    "{}  ·  {} B  ·  QoS {}{}",
                    entry.topic,
                    entry.bytes,
                    qos_number(entry.qos),
                    if entry.retain { "  ·  retained" } else { "" }
                );
                let reusable = entry.input.is_some();
                Button::new(("published", index))
                    .ghost()
                    .compact()
                    .bg(editor_surface(cx))
                    .label(label)
                    .tooltip(if reusable {
                        "Reuse publish draft"
                    } else {
                        "Payload is too large to reuse"
                    })
                    .disabled(!reusable)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(input) = &entry.input else { return };
                        this.fields.topic.update(cx, |state, cx| {
                            state.set_value(entry.topic.clone(), window, cx)
                        });
                        this.fields
                            .payload
                            .update(cx, |state, cx| state.set_value(input.clone(), window, cx));
                        this.fields.publish_properties.update(cx, |state, cx| {
                            state.set_value(entry.properties.clone(), window, cx)
                        });
                        if !entry.properties.trim().is_empty() {
                            this.publish_options_open = true;
                            this.publish_properties_open = true;
                        }
                        this.payload_mode = entry.mode;
                        this.qos = entry.qos;
                        this.retain = entry.retain;
                        cx.notify();
                    }))
            }))
            .into_any_element()
    }

    fn subscription_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.selected_connection;
        let muted = cx.theme().muted_foreground;
        let subscription_needle = self.subscription_search.read(cx).value().to_lowercase();
        let matching_subscriptions: Vec<_> = self
            .saved_subscriptions
            .iter()
            .filter(|subscription| {
                subscription
                    .filter
                    .as_str()
                    .to_lowercase()
                    .contains(&subscription_needle)
            })
            .take(21)
            .cloned()
            .collect();
        let subscriptions_truncated = matching_subscriptions.len() > 20;
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div().flex().gap_2().child(
                    div()
                        .flex_1()
                        .child(Input::new(&self.fields.filter).aria_label("Subscription filter")),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("subscription-qos")
                            .label(format!("Subscribe QoS: {:?}", self.subscription_qos))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.subscription_qos = match this.subscription_qos {
                                    QoS::AtMostOnce => QoS::AtLeastOnce,
                                    QoS::AtLeastOnce => QoS::ExactlyOnce,
                                    QoS::ExactlyOnce => QoS::AtMostOnce,
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("subscribe")
                            .label("Subscribe")
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let filter = this.fields.filter.read(cx).value().to_string();
                                match TopicFilter::new(filter) {
                                    Ok(filter) => {
                                        if let (Some(core), Some(id)) =
                                            (this.core.clone(), this.selected_connection)
                                        {
                                            let qos = this.subscription_qos;
                                            this.subscription_action(
                                                        id,
                                                        async move {
                                                            core.subscribe(id, filter, qos).await
                                                        },
                                                        "Subscription requested",
                                                        cx,
                                                    )
                                        }
                                    }
                                    Err(error) => {
                                        this.error = Some(error.to_string());
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("unsubscribe")
                            .label("Unsubscribe")
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let filter = this.fields.filter.read(cx).value().to_string();
                                match TopicFilter::new(filter) {
                                    Ok(filter) => {
                                        if let (Some(core), Some(id)) =
                                            (this.core.clone(), this.selected_connection)
                                        {
                                            this.subscription_action(
                                                id,
                                                async move { core.unsubscribe(id, filter).await },
                                                "Unsubscribe requested",
                                                cx,
                                            )
                                        }
                                    }
                                    Err(error) => {
                                        this.error = Some(error.to_string());
                                        cx.notify();
                                    }
                                }
                            })),
                    ),
            )
            .when(selected.is_some(), |d| {
                d.child(
                    Input::new(&self.subscription_search).aria_label("Search saved subscriptions"),
                )
                .children(
                    matching_subscriptions
                        .into_iter()
                        .take(20)
                        .map(|subscription| {
                            let filter = subscription.filter.as_str().to_owned();
                            let label = format!("{}  ·  {:?}", filter, subscription.qos);
                            Button::new(SharedString::from(format!("saved-filter-{filter}")))
                                .label(label)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.fields.filter.update(cx, |state, cx| {
                                        state.set_value(filter.clone(), window, cx)
                                    });
                                    this.subscription_qos = subscription.qos;
                                    cx.notify();
                                }))
                        }),
                )
                .when(subscriptions_truncated, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child("Showing first 20 matching filters; refine the search"),
                    )
                })
            })
            .into_any_element()
    }

    fn inline_chart(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let curve_view = cx.weak_entity();
        let color_view = cx.weak_entity();
        let height_view = cx.weak_entity();
        let display = self
            .chart
            .clone()
            .unwrap_or_default()
            .filtered(self.chart_range, std::time::SystemTime::now());
        div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Input::new(&self.fields.chart_path)
                                .aria_label("Chart JSON path")
                                .appearance(false),
                        )
                        .child(
                            Button::new("chart-path-apply")
                                .ghost()
                                .label("Apply")
                                .disabled(self.chart_loading)
                                .on_click(
                                    cx.listener(|this, _, _, cx| {
                                        let path=this.fields.chart_path.read(cx).value().trim().to_owned();
                                        this.chart_path=(!path.is_empty()).then_some(path);
                                        this.chart_paused=false;
                                        this.refresh_chart(cx)
                                    }),
                                ),
                        )
                        .child(
                            Button::new("chart-pause")
                                .toggled(self.chart_paused)
                                .ghost()
                                .icon(if self.chart_paused {
                                    IconName::Play
                                } else {
                                    IconName::Pause
                                })
                                .accessibility_label(if self.chart_paused{"Resume chart"}else{"Pause chart"})
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.chart_paused = !this.chart_paused;
                                    if this.chart_paused {
                                        this.chart_cancel.store(true,std::sync::atomic::Ordering::Relaxed);
                                        this.chart_revision =
                                            this.chart_revision.wrapping_add(1);
                                        this.chart_loading = false;
                                    }
                                    if !this.chart_paused {
                                        this.refresh_chart(cx);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("chart-clear")
                                .ghost()
                                .icon(IconName::Trash)
                                .accessibility_label("Clear chart")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.chart_cleared_at =
                                        Some(std::time::SystemTime::now());
                                    this.chart = Some(Default::default());
                                    cx.notify();
                                })),
                        )
                        .child(Button::new("pin-chart").ghost().icon(IconName::Plus).accessibility_label("Add to charts panel").on_click(cx.listener(|this,_,_,cx|this.pin_chart(cx))))
                        .child(Button::new("chart-settings-toggle").toggled(self.chart_settings_open).ghost().icon(IconName::Settings).accessibility_label("Chart settings").on_click(cx.listener(|this,_,_,cx|{this.chart_settings_open = !this.chart_settings_open;cx.notify();}))),
                )
                .when(self.chart_settings_open, |d| d.child(div().flex().flex_col().gap_1()
                    .child(div().flex().flex_wrap().gap_1()
                        .child(Button::new("chart-interpolation").ghost().label(format!("{:?} ▾",self.chart_options.interpolation)).dropdown_menu(move |menu,_,_| {
                            use chart_ui::Interpolation::*;
                            [("curve",Curve),("linear",Linear),("step before",StepBefore),("step after",StepAfter),("cubic basis spline",Basis)].into_iter().fold(menu,|menu,(name,value)|{let view=curve_view.clone();menu.item(PopupMenuItem::new(name).on_click(move|_,_,cx|{let _=view.update(cx,|this,cx|{this.chart_options.interpolation=value;cx.notify();});}))})
                        }))
                        .child(Button::new("chart-color").ghost().label("Color ▾").dropdown_menu(move|menu,_,_|{
                            [("Teal",0x335c67),("Blue",0x1976d2),("Orange",0xed6c02),("Green",0x2e7d32),("Purple",0x9c27b0)].into_iter().fold(menu,|menu,(name,color)|{let view=color_view.clone();menu.item(PopupMenuItem::new(name).on_click(move|_,_,cx|{let _=view.update(cx,|this,cx|{this.chart_options.color=Some(rgb(color).into());cx.notify();});}))})
                        }))
                        .child(Button::new("chart-height").ghost().label("Height ▾").dropdown_menu(move|menu,_,_|{
                            [("Small",110.),("Medium",180.),("Large",280.)].into_iter().fold(menu,|menu,(name,height)|{let view=height_view.clone();menu.item(PopupMenuItem::new(name).on_click(move|_,_,cx|{let _=view.update(cx,|this,cx|{this.chart_options.height=px(height);cx.notify();});}))})
                        })))
                    .child(div().flex().items_center().gap_1()
                        .child(div().text_xs().child("Y min"))
                        .child(Input::new(&self.fields.chart_y_min).aria_label("Chart Y minimum"))
                        .child(div().text_xs().child("Y max"))
                        .child(Input::new(&self.fields.chart_y_max).aria_label("Chart Y maximum"))
                        .child(Button::new("chart-y-apply").ghost().label("Apply").on_click(cx.listener(|this,_,_,cx|{
                            let parse=|text:SharedString|->Result<Option<f64>,()> {if text.trim().is_empty(){Ok(None)}else{text.parse::<f64>().ok().filter(|n|n.is_finite()).map(Some).ok_or(())}};
                            match (parse(this.fields.chart_y_min.read(cx).value()),parse(this.fields.chart_y_max.read(cx).value())) {
                                (Ok(min),Ok(max)) if min.zip(max).is_none_or(|(a,b)|a<b)=>{this.chart_options.y_min=min;this.chart_options.y_max=max;this.error=None;}
                                _=>this.error=Some("Chart bounds must be finite numbers with minimum below maximum".into()),
                            }cx.notify();
                        }))))))
                .child(
                    div().flex().gap_1().children(
                        [
                            ("All", None),
                            ("1m", Some(Duration::from_secs(60))),
                            ("5m", Some(Duration::from_secs(300))),
                            ("1h", Some(Duration::from_secs(3600))),
                        ]
                        .into_iter()
                        .map(
                            |(label, duration)| {
                                Button::new(label).ghost().label(label).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.chart_range = duration;
                                        cx.notify();
                                    }),
                                )
                            },
                        ),
                    ),
                )
                .when(self.chart_loading, |d| {
                    d.child(div().text_xs().child("Loading chart…"))
                })
                .child(chart_ui::render_chart(
                    &display,
                    self.chart_hover,
                    self.chart_bounds.clone(),
                    chart_ui::ChartOptions{height:ui_px(f32::from(self.chart_options.height),cx),..self.chart_options},
                    cx,
                ))
                .when(display.skipped > 0, |d| {
                    d.child(div().text_xs().text_color(muted).child(format!(
                        "{} messages omitted (non-numeric, expired or above 4 KiB)",
                        display.skipped
                    )))
                })
        .into_any_element()
    }

    fn topic_stats(&self, stats: String, cx: &mut Context<Self>) -> AnyElement {
        let degraded = self.snapshot.as_ref().is_some_and(|s| s.degraded);
        card("statistics-panel", "Topic statistics", cx)
            .child(card_header(
                "stats-panel",
                "Stats",
                self.stats_open,
                |this| &mut this.stats_open,
                [],
                cx,
            ))
            .when(self.stats_open, |d| {
                d.child(
                    div()
                        .px(ui_px(24., cx))
                        .pb(ui_px(24., cx))
                        .flex()
                        .flex_col()
                        .gap(ui_px(8., cx))
                        .when_some(self.selected_topic_stats, |d, topic| {
                            d.child(
                                div()
                                    .pt(ui_px(3., cx))
                                    .text_size(ui_px(14., cx))
                                    .child(div().child(format!("Messages: #{}", topic.messages)))
                                    .child(
                                        div().child(format!(
                                            "Subtopics: {}",
                                            topic.topics_with_payload
                                        )),
                                    )
                                    .child(div().child(format!(
                                        "Messages Subtopics: #{}",
                                        topic.subtree_messages
                                    ))),
                            )
                        })
                        .child(
                            div()
                                .id("stats-diagnostics")
                                .focusable()
                                .tab_stop(true)
                                .role(Role::Button)
                                .aria_label("Connection diagnostics")
                                .aria_expanded(self.diagnostics_open)
                                .cursor_pointer()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .focus(|d| d.bg(rgba(0x335c6730)))
                                .child(if self.diagnostics_open {
                                    "▾ Connection diagnostics"
                                } else {
                                    "▸ Connection diagnostics"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.diagnostics_open = !this.diagnostics_open;
                                    cx.notify();
                                })),
                        )
                        .when(self.diagnostics_open, |d| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .children(
                                        stats
                                            .split("  ·  ")
                                            .map(|line| div().child(line.to_owned())),
                                    ),
                            )
                        })
                        .when(degraded, |d| {
                            d.child(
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
                        }),
                )
            })
            .into_any_element()
    }
}

/// Keep MQTT's empty segments and byte offsets intact for breadcrumb clicks.
/// On deeply nested paths, retain the first and final levels without building
/// thousands of buttons or repeatedly splitting the path for each prefix.
fn breadcrumb_parts(path: &str) -> Vec<(&str, usize)> {
    let mut end = 0;
    let mut chunks = path.split('/').map(|part| {
        end += part.len();
        let result = (part, end);
        end += 1;
        result
    });
    let mut parts: Vec<_> = chunks.by_ref().take(63).collect();
    if let Some(last) = chunks.last() {
        parts.push(last);
    }
    parts
}

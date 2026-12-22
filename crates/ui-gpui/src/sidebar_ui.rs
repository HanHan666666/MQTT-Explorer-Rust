//! The stacked Topic, Value and Publish panels and shared sidebar layout.

use super::*;
use app_core::{Compression, CompressionError, ValueFallback, ValueSource, codecs};
use button_ui::{ButtonPalette, TEAL};
use gpui_kit::component::{
    Icon, Sizable as _,
    button::ButtonRounded,
    diff::{Diff, DiffHunkSeparator},
    input::{Copy, SelectAll},
    menu::{ContextMenuExt as _, PopupMenu},
    theme::Theme,
};

pub(super) const VALUE_CARD_INDEX: usize = 1;
pub(super) const PUBLISH_CARD_INDEX: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyTarget {
    Topic(selection::TopicRevision),
    Value(selection::ValueRevision, MessageId),
    Agent(&'static str, selection::TopicRevision),
}

fn decode_menu(
    menu: PopupMenu,
    view: WeakEntity<Explorer>,
    current: Compression,
    selection: Option<(ConnectionId, TopicId)>,
) -> PopupMenu {
    let menu = [
        ("Auto", Compression::Auto),
        ("Original", Compression::Original),
    ]
    .into_iter()
    .fold(menu, |menu, (label, mode)| {
        decode_item(menu, &view, label, mode, current, selection)
    })
    .separator();
    codecs().fold(menu, |menu, codec| {
        decode_item(
            menu,
            &view,
            codec.label(),
            Compression::Codec(codec),
            current,
            selection,
        )
    })
}

fn decode_item(
    menu: PopupMenu,
    view: &WeakEntity<Explorer>,
    label: &'static str,
    mode: Compression,
    current: Compression,
    selection: Option<(ConnectionId, TopicId)>,
) -> PopupMenu {
    let view = view.clone();
    menu.item(
        PopupMenuItem::new(label)
            .checked(mode == current)
            .on_click(move |_, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.selected_connection.zip(this.selection.topic()) == selection {
                        this.set_value_compression(mode, window, cx);
                    }
                });
            }),
    )
}

pub(super) fn card(id: &'static str, label: &'static str, cx: &App) -> Stateful<Div> {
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
pub(super) fn card_header(
    id: &'static str,
    title: &'static str,
    open: bool,
    toggle: fn(&mut Explorer, &mut Context<Explorer>),
    tools: impl IntoIterator<Item = AnyElement>,
    cx: &mut Context<Explorer>,
) -> Div {
    let on_click =
        move |this: &mut Explorer, _: &ClickEvent, _: &mut Window, cx: &mut Context<Explorer>| {
            toggle(this, cx);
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
                .on_click(cx.listener(on_click)),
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
                .on_click(cx.listener(on_click))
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

pub(super) fn icon_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    cx: &App,
) -> Button {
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
    toggle: fn(&mut Explorer, &mut Context<Explorer>),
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
            toggle(this, cx);
            cx.notify();
        }))
}

impl Explorer {
    pub(super) fn show_copy_feedback(&mut self, target: CopyTarget, cx: &mut Context<Self>) {
        let reset = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = view.update(cx, |this, cx| {
                this.copy_feedback = None;
                cx.notify();
            });
        });
        self.copy_feedback = Some((target, reset));
        cx.notify();
    }

    pub(super) fn recently_copied(&self, target: CopyTarget) -> bool {
        self.copy_feedback
            .as_ref()
            .is_some_and(|(copied, _)| *copied == target)
    }

    fn sidebar_copy_button(
        &self,
        id: &'static str,
        target: Option<CopyTarget>,
        label: &'static str,
        copied_label: &'static str,
        cx: &App,
    ) -> Button {
        let copied = target.is_some_and(|target| self.recently_copied(target));
        icon_button(
            id,
            if copied {
                IconName::Check
            } else {
                IconName::Copy
            },
            if copied { copied_label } else { label },
            cx,
        )
        .disabled(target.is_none())
    }

    pub(super) fn value_focus(&self, cx: &App) -> Option<FocusHandle> {
        if self.selection.message().is_some() {
            if self.value_comparison.diff_lines().is_some() {
                return Some(self.value_comparison.model.focus_handle(cx));
            }
            if self.history.rows.iter().any(|message| {
                self.selection.message() == Some(message.id) && message.payload_len > 0
            }) {
                return Some(self.fields.preview.focus_handle(cx));
            }
        }
        None
    }

    pub(super) fn detail_sidebar(
        &mut self,
        width: Pixels,
        connected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scrollbar = self.detail_scroll.clone();
        let topic = self.topic_details(connected, cx);
        let value = self.value_details(connected, cx);
        let publish = self.publish_details(cx);
        let stats = self.stats_panel(cx);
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
        let path = self.selection.topic_path();
        let copy = (!path.is_empty()).then_some(CopyTarget::Topic(self.selection.topic_revision()));
        let tools = self
            .copy_for_ai_button("copy-ai-topic", cx)
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain([
                self.sidebar_copy_button("copy-topic", copy, "Copy topic", "Topic copied", cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let path = this.selection.topic_path();
                        if !path.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
                            this.show_copy_feedback(
                                CopyTarget::Topic(this.selection.topic_revision()),
                                cx,
                            );
                        }
                    }))
                    .into_any_element(),
                icon_button(
                    "clear-retained-topic",
                    IconName::Trash,
                    "Clear retained topic",
                    cx,
                )
                .disabled(
                    path.is_empty()
                        || !connected
                        || self.retained_clear_pending()
                        || self.clearing_all_history,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.confirm_clear_retained(window, cx)),
                )
                .into_any_element(),
            ]);
        card("topic-details", "Selected topic", cx)
            .child(card_header(
                "topic-panel",
                "Topic",
                self.topic_open,
                |this, _| this.topic_open = !this.topic_open,
                tools,
                cx,
            ))
            .when_some(
                self.retained_clear.as_ref().filter(|clear| {
                    Some(clear.connection) == self.selected_connection
                        && clear.topic.as_str() == path
                }),
                |card, clear| {
                    card.child(
                        div()
                            .id("retained-clear-status")
                            .role(Role::Status)
                            .a11y_synthetic_children(|builder| {
                                builder
                                    .parent_node()
                                    .set_live(gpui_kit::accesskit::Live::Polite);
                            })
                            .px(ui_px(24., cx))
                            .py_2()
                            .bg(cx.theme().muted)
                            .text_sm()
                            .child(clear.status()),
                    )
                },
            )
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
                        .when(self.selection.topic().is_some(), |d| {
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
                                            ButtonPalette::teal()
                                                .button(("topic-crumb", index), cx)
                                                .compact()
                                                .min_w(ui_px(28., cx))
                                                .max_w_full()
                                                .min_h(ui_px(28., cx))
                                                .h_auto()
                                                .px(ui_px(5., cx))
                                                .py(ui_px(4., cx))
                                                .rounded_sm()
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
            .find(|m| Some(m.id) == self.value_comparison.displayed)
            .cloned();
        let count = self.history.rows.len();
        let more = count > 0 && self.history.more;
        let copy = meta
            .as_ref()
            .filter(|_| !self.value_comparison.loading())
            .map(|meta| CopyTarget::Value(self.selection.value_revision(), meta.id));
        let tools = [self
            .sidebar_copy_button("copy-preview", copy, "Copy value", "Value copied", cx)
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(CopyTarget::Value(revision, message)) = copy
                    && revision == this.selection.value_revision()
                    && this.value_comparison.displayed == Some(message)
                    && !this.value_comparison.loading()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        this.value_comparison
                            .copy_value(this.fields.preview.read(cx))
                            .to_string(),
                    ));
                    this.show_copy_feedback(CopyTarget::Value(revision, message), cx);
                }
            }))
            .into_any_element()];
        card("value-details", "Message value and history", cx)
            .child(card_header(
                "value-panel",
                "Value",
                self.value_open,
                |this, cx| {
                    this.value_open = !this.value_open;
                    this.chart_preview = None;
                    this.sync_scalar_chart(cx);
                },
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
                        .when(
                            meta.is_none()
                                && (self.value_comparison.loading()
                                    || self.topic_head_task.is_some()),
                            |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Loading…"),
                                )
                            },
                        )
                        .when(self.selection.topic().is_some(), |d| {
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
                                                |this, cx| {
                                                    this.history_open = !this.history_open;
                                                    this.sync_scalar_chart(cx);
                                                },
                                                cx,
                                            ))
                                            .when(self.scalar_chart.eligible, |d| {
                                                d.child(self.scalar_chart_button(cx))
                                            }),
                                    )
                                    .when(self.history_open, |d| {
                                        d.when(self.scalar_chart.eligible, |d| {
                                            d.child(self.scalar_plot(cx))
                                        })
                                        .child(self.history_details(count, more, cx))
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
        let compression = self.value_compression();
        let selection = self.selected_connection.zip(self.selection.topic());
        let format_menu = icon_button("value-format", IconName::Ellipsis, "Value format", cx)
            .w(ui_px(36., cx))
            .h(ui_px(36., cx))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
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
                                this.reload_message_value(window, cx);
                            });
                        },
                    ))
                })
                .separator()
                .submenu("Decode as…", window, cx, {
                    let view = view.clone();
                    move |menu, _, _| decode_menu(menu, view.clone(), compression, selection)
                })
            });
        let open_value = self.external_value_controls(meta.id, cx);
        let source = self.value_comparison.source;
        let decode_label = match source {
            ValueSource::Decompressed { codec, bytes } => Some(format!(
                "{} · {} B → {bytes} B",
                codec.label(),
                meta.payload_len
            )),
            ValueSource::Original => None,
        };
        let fallback = self
            .value_comparison
            .fallback
            .as_ref()
            .map(|fallback| match fallback {
                ValueFallback::Binary if source == ValueSource::Original => {
                    "Binary payload shown as Hex".into()
                }
                ValueFallback::Binary => "Decoded binary shown as Hex".into(),
                ValueFallback::InvalidJson => "Invalid JSON; showing text".into(),
                ValueFallback::Compression { codec, error } => {
                    let guidance = if compression == Compression::Auto
                        && matches!(error, CompressionError::OutputLimit { .. })
                    {
                        format!(
                            " Choose {} from the Decode as menu to try a larger message.",
                            codec.label()
                        )
                    } else {
                        String::new()
                    };
                    format!(
                        "{}: {error}. Showing original Hex.{guidance}",
                        codec.label()
                    )
                }
            });
        let dark = cx.theme().is_dark();
        let mode_controls = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(ui_px(6., cx))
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
                                    let fill = if dark {
                                        cx.theme().border
                                    } else {
                                        rgb(0xe0e0e0).into()
                                    };
                                    ButtonPalette::surface(fill, cx.theme().secondary_foreground)
                                        .apply(d, cx)
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.set_value_comparison(compare, window, cx)
                                }))
                        }),
                    ),
            )
            .child(format_menu)
            .child(open_value)
            .child({
                let message = meta.id;
                icon_button("edit-value", IconName::Pencil, "Edit and republish", cx)
                    .disabled(self.import_pending || self.value_comparison.loading())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.edit_message(message, window, cx);
                    }))
            });

        let details = div()
            .text_size(ui_px(14., cx))
            .ml_auto()
            .text_right()
            .min_w_0()
            .child(format!("QoS: {}", qos_number(meta.qos)))
            .child(div().italic().child(timestamp));
        let summary = self
            .value_comparison
            .status
            .label(self.value_comparison.selected_is_latest);
        let value = if let Some(lines) = self.value_comparison.diff_lines() {
            self.value_comparison.sync_highlighting(cx);
            let changes = Diff::new(&self.value_comparison.model)
                .header_visible(false)
                .line_number(false)
                .hunk_separator(DiffHunkSeparator::Simple)
                .bg(editor_surface(cx))
                .border_0();
            let model = self.value_comparison.model.clone();
            let preview = self.fields.preview.clone();
            // GPUI's diff scales the monospace size by the window rem size.
            let row_px = f32::from(cx.theme().mono_font_size) * 1.6;
            div()
                .id("value-code")
                // Show the whole short payload, and let the diff scroll when it gets longer.
                .h(ui_px(lines.clamp(1, 10) as f32 * row_px + 2., cx))
                .min_w_0()
                .child(self.diff_chart_markers(changes, cx))
                // Diff has no editor context menu of its own.
                .context_menu(move |menu, _, cx| {
                    let model = model.read(cx);
                    // Capture what the user opened the menu on. Clicking a menu
                    // item can clear the window text selection before it runs.
                    let selected = model.selected_text(cx);
                    menu.action_context(model.focus_handle(cx))
                        .item(
                            PopupMenuItem::new("Copy")
                                .action(Box::new(Copy))
                                .disabled(selected.is_empty())
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        selected.clone(),
                                    ));
                                }),
                        )
                        .menu("Select All", Box::new(SelectAll))
                        .separator()
                        .item(text_menu::copy_value_item(preview.read(cx).value()))
                })
                .into_any_element()
        } else if meta.payload_len == 0 && fallback.is_none() {
            div()
                .px(ui_px(6., cx))
                .py(ui_px(3., cx))
                .bg(editor_surface(cx))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("Empty payload (0 bytes)")
                .into_any_element()
        } else {
            let gutter_width = ui_px(32., cx);
            let editor = text_menu::value_preview(
                &self.fields.preview,
                self.value_comparison.copy_override.clone(),
                |editor| {
                    editor
                        .xsmall()
                        .appearance(false)
                        .text_size(ui_px(12., cx))
                        .line_height(ui_px(16., cx))
                        .h(ui_px(8. + self.preview_lines as f32 * 16., cx))
                        .aria_label("Message payload preview")
                },
            );
            div()
                .relative()
                .pl(gutter_width)
                .bg(editor_surface(cx))
                .min_w_0()
                .child(div().min_w_0().overflow_hidden().child(editor))
                // Prepaint the gutter after the editor so scrolling and resizing
                // position the chart buttons using the current frame's rows.
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(gutter_width)
                        .bg(gutter_surface(cx))
                        .overflow_hidden()
                        .when(!self.value_comparison.chart_fields.is_empty(), |gutter| {
                            gutter.child(self.preview_chart_markers(cx))
                        }),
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
                            ButtonPalette::amber()
                                .button("clear-retained-value", cx)
                                .compact()
                                .h(ui_px(24., cx))
                                .px(ui_px(6., cx))
                                .label(if connected { "RETAINED ×" } else { "RETAINED" })
                                .accessibility_label("Clear retained value on broker")
                                .tooltip("This message arrived with the retained flag. Click to clear the broker's retained value for this topic.")
                                .disabled(!connected || self.retained_clear_pending() || self.clearing_all_history)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_clear_retained(window, cx)
                                })),
                        )
                    })
                    .child(details),
            )
            .when_some(decode_label, |d, label| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(label),
                )
            })
            .when_some(fallback, |d, label| {
                d.child(
                    div().text_xs().text_color(cx.theme().muted_foreground).child(label),
                )
            })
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

    fn history_details(&self, count: usize, more: bool, cx: &mut Context<Self>) -> AnyElement {
        let has_properties = self.history.rows.iter().any(|meta| {
            Some(meta.id) == self.value_comparison.displayed && meta.properties.is_some()
        });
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
                        .child(if self.topic_head_task.is_some() {
                            "Loading history…"
                        } else {
                            "No messages for this topic"
                        }),
                )
            })
            .when(count > 0, |d| {
                d.child(self.history_list(cx)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(4., cx))
                        .children(self.copy_for_ai_button("copy-ai-history", cx))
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
                .child(text_menu::textarea(
                    &self.fields.properties_preview,
                    |field| {
                        field
                            .readonly(true)
                            .h(ui_px(70., cx))
                            .aria_label("Message MQTT 5 properties")
                    },
                ))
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
            .child(card_header("publish-panel", "Publish", self.publish_open, |this, _| this.publish_open = !this.publish_open, [], cx))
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
                        .child(text_menu::input(&self.fields.topic, |input| input.appearance(false).cleanable(true).px_0()
                            .h(ui_px(32., cx)).aria_label("Publish topic"))))
                    .child(div().mt(ui_px(12., cx)).child(self.publish_mode_row(cx)))
                    .child(text_menu::editor(&self.fields.payload, |editor| editor.xsmall().appearance(false)
                        .bg(editor_surface(cx)).h(ui_px(200., cx)).text_size(ui_px(12., cx))
                        .line_height(ui_px(16., cx)).aria_label("Publish payload")))
                    .child(self.publish_footer(cx))
                    .child(div().flex().items_center().mt(ui_px(16., cx)).bg(gutter_surface(cx))
                        .child(history_bar("publish-history", "Publish history", self.publish_history_open, count, false, |this, _| this.publish_history_open = !this.publish_history_open, cx)))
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
                        let format = icon_button(
                            "format-publish-json",
                            IconName::TextAlignStart,
                            "Format JSON",
                            cx,
                        );
                        d.child(
                            ButtonPalette::surface(
                                gutter_surface(cx),
                                cx.theme().secondary_foreground,
                            )
                            .apply(format, cx)
                            .rounded(ui_px(15., cx))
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
                ButtonPalette::teal()
                    .button("publish", cx)
                    .icon(IconName::Navigation)
                    .h(ui_px(34., cx))
                    .border_1()
                    .border_color(cx.theme().input)
                    .shadow_sm()
                    .label("PUBLISH")
                    .disabled(
                        self.selected_connection.is_none()
                            || self.import_pending
                            || self.preparing_publish,
                    )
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
        let compression_view = cx.weak_entity();
        let encoding = self.publish_encoding;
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
                Button::new("publish-compression")
                    .ghost()
                    .compact()
                    .label(format!("{} ▾", encoding.label()))
                    .tooltip("Publish compression")
                    .accessibility_label(format!("Publish compression: {}", encoding.label()))
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let terminator_view = compression_view.clone();
                        let menu = std::iter::once(None).chain(codecs().map(Some)).fold(
                            menu,
                            |menu, codec| {
                                let view = compression_view.clone();
                                let label = codec.map_or("No compression", |codec| codec.label());
                                menu.item(
                                    PopupMenuItem::new(label)
                                        .checked(codec == encoding.codec)
                                        .on_click(move |_, _, cx| {
                                            let _ = view.update(cx, |this, cx| {
                                                this.publish_encoding.codec = codec;
                                                cx.notify();
                                            });
                                        }),
                                )
                            },
                        );
                        menu.separator().item(
                            PopupMenuItem::new("Append trailing NUL")
                                .checked(encoding.trailing_nul)
                                .on_click(move |_, _, cx| {
                                    let _ = terminator_view.update(cx, |this, cx| {
                                        this.publish_encoding.trailing_nul =
                                            !this.publish_encoding.trailing_nul;
                                        cx.notify();
                                    });
                                }),
                        )
                    }),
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
                .child(text_menu::textarea(
                    &self.fields.publish_properties,
                    |field| {
                        field
                            .h(ui_px(60., cx))
                            .aria_label("MQTT 5 publish properties JSON")
                    },
                ))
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
            .when(entries.clone().next().is_none(), |history| {
                history.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("No publishes in this session"),
                )
            })
            .children(entries.map(|entry| {
                let label = format!(
                    "{}  ·  {} B  ·  QoS {}{}",
                    entry.topic,
                    entry.bytes,
                    qos_number(entry.qos),
                    if entry.retain { "  ·  retained" } else { "" }
                );
                let status = entry.status();
                let id = entry.id;
                let reusable = entry.input.is_some();
                div()
                    .min_w_0()
                    .child(
                        ButtonPalette::surface(editor_surface(cx), cx.theme().secondary_foreground)
                            .button(SharedString::from(format!("published-{}", id.0)), cx)
                            .w_full()
                            .min_w_0()
                            .compact()
                            .label(label.clone())
                            .accessibility_label(format!("{label}. {status}"))
                            .tooltip(if reusable {
                                "Reuse publish draft"
                            } else {
                                "Payload is too large to reuse"
                            })
                            .disabled(!reusable)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let Some(entry) =
                                    this.published.iter().find(|entry| entry.id == id)
                                else {
                                    return;
                                };
                                let Some(input) = &entry.input else { return };
                                this.fields.topic.update(cx, |state, cx| {
                                    state.set_value(entry.topic.clone(), window, cx)
                                });
                                this.fields.payload.update(cx, |state, cx| {
                                    state.set_value(input.clone(), window, cx)
                                });
                                this.fields.publish_properties.update(cx, |state, cx| {
                                    state.set_value(entry.properties.clone(), window, cx)
                                });
                                if !entry.properties.trim().is_empty() {
                                    this.publish_options_open = true;
                                    this.publish_properties_open = true;
                                }
                                this.payload_mode = entry.mode;
                                this.publish_encoding = entry.encoding;
                                this.qos = entry.qos;
                                this.retain = entry.retain;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(status),
                    )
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
                        .child(text_menu::input(&self.fields.filter, |input| {
                            input.aria_label("Subscription filter")
                        })),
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
                d.child(text_menu::input(&self.subscription_search, |input| {
                    input.aria_label("Search saved subscriptions")
                }))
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

use super::*;
use gpui_kit::component::{Sizable as _, menu::ContextMenuExt as _};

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

impl Explorer {
    pub(super) fn value_details(&mut self, connected: bool, cx: &mut Context<Self>) -> AnyElement {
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
                    .disabled(self.draft_load_pending || self.value_comparison.loading())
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
}

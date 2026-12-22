use super::*;
use gpui_kit::component::Sizable as _;

impl Explorer {
    pub(super) fn publish_details(&self, cx: &mut Context<Self>) -> AnyElement {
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
                            .disabled(self.draft_load_pending)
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
                        .disabled(self.draft_load_pending)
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
                            || self.draft_load_pending
                            || self.preparing_publish,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.publish_composer(cx))),
            )
            .into_any_element()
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

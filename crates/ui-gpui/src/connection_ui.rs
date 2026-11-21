use super::*;
use button_ui::ButtonPalette;
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::{button::ButtonVariants as _, switch::Switch};

fn field(label: &'static str, state: &Entity<InputState>, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(Input::new(state).appearance(false).aria_label(label)),
        )
        .into_any_element()
}

fn uri(profile: &ConnectionProfile) -> String {
    match &profile.transport {
        Transport::Tcp { host, port } => format!("mqtt://{host}:{port}"),
        Transport::Tls { host, port, .. } => format!("mqtts://{host}:{port}"),
        Transport::WebSocket { url } | Transport::SecureWebSocket { url, .. } => url.clone(),
    }
}

impl Explorer {
    pub(super) fn connection_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let profiles = self
            .snapshot
            .as_ref()
            .map(|s| s.profiles.clone())
            .unwrap_or_default();
        let current_uri = profiles
            .iter()
            .find(|p| Some(p.id) == self.edit_id)
            .map(uri)
            .unwrap_or_default();
        let tls = self.transport % 2 == 1;
        let can_subscribe = self.editor_subscriptions_loaded && !self.editor_saving;
        let subscriptions = self.editor_subscriptions.clone();
        let width = (window.viewport_size().width - ui_px(24., cx))
            .max(px(1.))
            .min(ui_px(850., cx));
        let height = (window.viewport_size().height - ui_px(24., cx))
            .max(px(1.))
            .min(ui_px(440., cx));
        let compact = width < ui_px(820., cx);
        let muted = cx.theme().muted_foreground;
        let background = cx.theme().background;
        let foreground = cx.theme().foreground;
        let surface = cx.theme().muted;
        let border = cx.theme().border;

        let sidebar = div()
            .w(ui_px(if compact { 160. } else { 190. }, cx))
            .flex_shrink_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(surface)
            .border_r_1()
            .border_color(border)
            .child(
                div()
                    .h(ui_px(64., cx))
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        ButtonPalette::amber()
                            .button("modal-add-profile", cx)
                            .disabled(self.editor_saving || self.connecting_profile.is_some())
                            .accessibility_label("Add connection")
                            .tooltip("Add connection")
                            .cursor_pointer()
                            .size(ui_px(32., cx))
                            .rounded_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(ui_px(25., cx))
                            .child("+")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit(None, window, cx);
                                this.editor_page = 0;
                            })),
                    )
                    .child(div().text_size(ui_px(16., cx)).child("Connections")),
            )
            .child(
                div()
                    .id("modal-profiles")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(profiles.into_iter().map(|profile| {
                        let id = profile.id;
                        let active = Some(id) == self.edit_id;
                        let address = uri(&profile);
                        Button::new(SharedString::from(format!("modal-profile-{}", id.0)))
                            .disabled(self.editor_saving || self.connecting_profile.is_some())
                            .ghost()
                            .w_full()
                            .h(ui_px(56., cx))
                            .accessibility_label(format!(
                                "Connection: {}. {}{}",
                                profile.name,
                                address,
                                if active { ". Selected" } else { "" }
                            ))
                            .cursor_pointer()
                            .px_4()
                            .py_2()
                            .when(active, |d| {
                                ButtonPalette::surface(border, cx.theme().secondary_foreground)
                                    .apply(d, cx)
                            })
                            .tooltip(profile.name.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.editor_saving || this.connecting_profile.is_some() {
                                    return;
                                }
                                this.select_connection(id, window, cx);
                                this.edit(Some(id), window, cx);
                                this.editor_page = 0;
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .flex_col()
                                    .items_start()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(ui_px(14., cx))
                                            .truncate()
                                            .child(profile.name),
                                    )
                                    .child(
                                        div()
                                            .text_size(ui_px(10., cx))
                                            .text_color(muted)
                                            .truncate()
                                            .child(address),
                                    ),
                            )
                    })),
            );

        let header = div()
            .h(ui_px(64., cx))
            .flex_shrink_0()
            .px_6()
            .flex()
            .items_center()
            .gap_3()
            .child(div().text_size(ui_px(20., cx)).child("MQTT Connection"))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(current_uri),
            );

        let body = match self.editor_page {
            1 => {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .child(field("Topic filter", &self.fields.filter, cx))
                            .child(
                                Button::new("modal-sub-qos")
                                    .label(format!("QoS {}", qos_number(self.subscription_qos)))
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
                                ButtonPalette::amber()
                                    .button("modal-sub-add", cx)
                                    .icon(IconName::Plus)
                                    .label("ADD")
                                    .border_1()
                                    .border_color(cx.theme().input)
                                    .disabled(!can_subscribe)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let value = this.fields.filter.read(cx).value().to_string();
                                        match TopicFilter::new(value) {
                                            Ok(filter) => {
                                                if let Some(existing) = this
                                                    .editor_subscriptions
                                                    .iter_mut()
                                                    .find(|s| s.filter == filter)
                                                {
                                                    existing.qos = this.subscription_qos;
                                                } else if this.editor_subscriptions.len() < 1_000 {
                                                    this.editor_subscriptions.push(
                                                        domain::Subscription {
                                                            filter,
                                                            qos: this.subscription_qos,
                                                        },
                                                    );
                                                } else {
                                                    this.error = Some(
                                                        "At most 1,000 subscriptions are allowed"
                                                            .into(),
                                                    );
                                                }
                                                cx.notify();
                                            }
                                            Err(error) => {
                                                this.error = Some(error.to_string());
                                                cx.notify();
                                            }
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .id("modal-saved-subscriptions")
                            .h(ui_px(180., cx))
                            .overflow_y_scroll()
                            .bg(surface)
                            .when(!can_subscribe, |d| {
                                d.child(
                                    div()
                                        .p_3()
                                        .text_sm()
                                        .text_color(muted)
                                        .child("Loading saved subscriptions…"),
                                )
                            })
                            .children(subscriptions.into_iter().enumerate().map(
                                |(index, subscription)| {
                                    let filter = subscription.filter.clone();
                                    div()
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .border_b_1()
                                        .border_color(border)
                                        .child(
                                            Button::new(SharedString::from(format!(
                                                "modal-unsubscribe-{index}"
                                            )))
                                            .ghost()
                                            .icon(IconName::Trash)
                                            .accessibility_label(format!(
                                                "Unsubscribe from {}",
                                                filter.as_str()
                                            ))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.editor_subscriptions
                                                    .retain(|s| s.filter != filter);
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_sm()
                                                .child(subscription.filter.as_str().to_owned()),
                                        )
                                        .child(
                                            div().text_xs().text_color(muted).child(format!(
                                                "QoS {}",
                                                qos_number(subscription.qos)
                                            )),
                                        )
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_3()
                            .child(field("MQTT Client ID", &self.fields.client, cx))
                            .child(
                                Button::new("modal-certificates")
                                    .icon(IconName::Lock)
                                    .label("CERTIFICATES")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editor_page = 2;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("modal-session")
                                    .label("Session / Will")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editor_page = 3;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element()
            }
            2 => div()
                .flex()
                .flex_col()
                .gap_4()
                .child(field("CA certificate path", &self.fields.ca, cx))
                .child(field("Client certificate path", &self.fields.cert, cx))
                .child(field("Client private key path", &self.fields.key, cx))
                .into_any_element(),
            3 => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_3()
                        .child(
                            Button::new("modal-proxy-kind")
                                .label(match self.proxy_kind {
                                    0 => "HTTP",
                                    1 => "HTTPS",
                                    _ => "SOCKS5",
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.proxy_kind = (this.proxy_kind + 1) % 3;
                                    cx.notify();
                                })),
                        )
                        .child(field("Proxy host", &self.fields.proxy_host, cx))
                        .child(field("Proxy port", &self.fields.proxy_port, cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_3()
                        .child(field("Session expiry seconds", &self.fields.expiry, cx))
                        .child(
                            Checkbox::new("modal-clean-start")
                                .label("Clean start")
                                .checked(self.clean_start)
                                .on_change(cx.listener(|this, value, _, cx| {
                                    this.clean_start = *value;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("modal-mqtt-version")
                                .label(format!("MQTT {:?}", self.protocol))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.protocol = if this.protocol == ProtocolVersion::V5 {
                                        ProtocolVersion::V311
                                    } else {
                                        ProtocolVersion::V5
                                    };
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(field("Will topic", &self.fields.will_topic, cx))
                        .child(field("Will payload", &self.fields.will_payload, cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Button::new("modal-will-qos")
                                .label(format!("Will QoS {}", qos_number(self.will_qos)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.will_qos = match this.will_qos {
                                        QoS::AtMostOnce => QoS::AtLeastOnce,
                                        QoS::AtLeastOnce => QoS::ExactlyOnce,
                                        QoS::ExactlyOnce => QoS::AtMostOnce,
                                    };
                                    cx.notify();
                                })),
                        )
                        .child(
                            Checkbox::new("modal-will-retain")
                                .label("Retain")
                                .checked(self.will_retain)
                                .on_change(cx.listener(|this, value, _, cx| {
                                    this.will_retain = *value;
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .h_full()
                .justify_between()
                .pb_3()
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_5()
                        .child(div().flex_1().child(field("Name", &self.fields.name, cx)))
                        .child(
                            div()
                                .w(ui_px(195., cx))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_1()
                                .child(
                                    Switch::new("modal-certificate-validation")
                                        .checked(true)
                                        .disabled(true)
                                        .color(rgb(0x335c67))
                                        .accessibility_label("Certificate validation on")
                                        .tooltip("TLS certificates are always verified"),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child("Validate certificate"),
                                ),
                        )
                        .child(
                            div()
                                .w(ui_px(130., cx))
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_1()
                                .child(
                                    Switch::new("modal-tls")
                                        .checked(tls)
                                        .color(rgb(0x335c67))
                                        .accessibility_label("TLS")
                                        .on_change(cx.listener(|this, value, window, cx| {
                                            this.transport =
                                                (this.transport / 2) * 2 + usize::from(*value);
                                            if this.transport >= 2 {
                                                let url =
                                                    this.fields.host.read(cx).value().to_string();
                                                let changed = if *value {
                                                    url.strip_prefix("ws://")
                                                        .map(|rest| format!("wss://{rest}"))
                                                } else {
                                                    url.strip_prefix("wss://")
                                                        .map(|rest| format!("ws://{rest}"))
                                                };
                                                if let Some(url) = changed {
                                                    this.fields.host.update(cx, |state, cx| {
                                                        state.set_value(url, window, cx)
                                                    });
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(div().text_xs().text_color(muted).child("Encryption (tls)")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap_5()
                        .child(
                            div()
                                .w(ui_px(85., cx))
                                .flex()
                                .flex_col()
                                .child(div().text_xs().text_color(muted).child("Protocol"))
                                .child(
                                    Button::new("modal-transport")
                                        .ghost()
                                        .label(if self.transport < 2 {
                                            "mqtt ▾"
                                        } else {
                                            "ws ▾"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.transport = if this.transport < 2 {
                                                this.transport + 2
                                            } else {
                                                this.transport - 2
                                            };
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(field(
                            if self.transport < 2 {
                                "Host"
                            } else {
                                "WebSocket URL (including port and path)"
                            },
                            &self.fields.host,
                            cx,
                        ))
                        .when(self.transport < 2, |d| {
                            d.child(div().w(ui_px(140., cx)).child(field(
                                "Port",
                                &self.fields.port,
                                cx,
                            )))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap_5()
                        .child(field("Username", &self.fields.username, cx))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_xs().text_color(muted).child("Password"))
                                .child(
                                    div().border_b_1().border_color(rgb(0xbdbdbd)).child(
                                        Input::new(&self.fields.password)
                                            .appearance(false)
                                            .mask_toggle()
                                            .aria_label("Password"),
                                    ),
                                ),
                        ),
                )
                .into_any_element(),
        };

        let footer = div()
            .min_h(ui_px(62., cx))
            .flex_shrink_0()
            .px_3()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .when(self.editor_page == 0, |d| {
                d.child(
                    Button::new("modal-delete")
                        .w(ui_px(if compact { 85. } else { 112. }, cx))
                        .h(ui_px(36., cx))
                        .label("DELETE")
                        .icon(IconName::Trash)
                        .disabled(
                            self.edit_id.is_none()
                                || self.editor_saving
                                || self.connecting_profile.is_some(),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.edit_id == this.selected_connection {
                                this.confirm_clear(true, window, cx);
                            }
                        })),
                )
                .child(
                    Button::new("modal-advanced")
                        .w(ui_px(if compact { 112. } else { 136. }, cx))
                        .h(ui_px(36., cx))
                        .label("ADVANCED")
                        .icon(IconName::Settings)
                        .disabled(self.editor_saving || self.connecting_profile.is_some())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editor_page = 1;
                            cx.notify();
                        })),
                )
                .child(div().flex_1())
                .child(
                    ButtonPalette::amber()
                        .button("modal-save", cx)
                        .w(ui_px(if compact { 80. } else { 94. }, cx))
                        .h(ui_px(36., cx))
                        .label("SAVE")
                        .icon(IconName::Save)
                        .disabled(self.editor_saving || self.connecting_profile.is_some())
                        .border_1()
                        .border_color(cx.theme().input)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.connect_after_save = false;
                            this.save(window, cx);
                        })),
                )
                .child(
                    ButtonPalette::teal()
                        .button("modal-connect", cx)
                        .w(ui_px(if compact { 112. } else { 128. }, cx))
                        .h(ui_px(36., cx))
                        .label(if self.connecting_profile.is_some() {
                            "CANCEL"
                        } else if self.editor_saving {
                            "SAVING…"
                        } else {
                            "CONNECT"
                        })
                        .disabled(self.editor_saving)
                        .icon(IconName::Power)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.connecting_profile.is_some() {
                                this.cancel_connection_attempt(cx);
                                return;
                            }
                            this.connect_after_save = true;
                            this.save(window, cx);
                        })),
                )
            })
            .when(self.editor_page != 0, |d| {
                d.child(div().flex_1()).child(
                    Button::new("modal-back")
                        .icon(IconName::CornerUpLeft)
                        .label("BACK")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editor_page = if this.editor_page == 1 { 0 } else { 1 };
                            cx.notify();
                        })),
                )
            });

        div()
            .id("connection-modal-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000080))
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_editor(window, cx);
            }))
            .child(
                div()
                    .id("connection-modal-content")
                    .role(Role::Dialog)
                    .a11y_synthetic_children(|builder|builder.parent_node().set_modal())
                    .aria_label("MQTT Connection")
                    .aria_description("Connection profiles and broker settings. Tab and Shift+Tab move within this dialog. Escape closes it.")
                    .on_key_down(cx.listener(|this,event:&KeyDownEvent,window,cx|{
                        if event.keystroke.key=="escape" && !window.has_active_dialog(cx) {this.close_editor(window,cx);cx.stop_propagation();}
                    }))
                    .track_focus(&self.modal_focus)
                    .focus_trap("connection-editor", &self.modal_focus)
                    .w(width)
                    .h(height)
                    .flex()
                    .rounded(ui_px(4., cx))
                    .bg(background)
                    .text_color(foreground)
                    .shadow_lg()
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(header)
                            .child(
                                div()
                                    .id("modal-editor-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .relative()
                                    .overflow_y_scroll()
                                    .px_6()
                                    .py_4()
                                    .child(body)
                                    .when(
                                        self.editor_saving || self.connecting_profile.is_some(),
                                        |d| {
                                            // Keep the captured draft stable until its save/connection
                                            // completes. The footer still exposes connection Cancel.
                                            d.child(
                                                div().absolute().inset_0().occlude().on_mouse_down(
                                                    MouseButton::Left,
                                                    |_, _, cx| cx.stop_propagation(),
                                                ),
                                            )
                                        },
                                    ),
                            )
                            .when_some(self.error.clone(), |d, error| {
                                d.child(
                                    div()
                                        .id("connection-error")
                                        .role(Role::Alert)
                                        .aria_label(error.clone())
                                        .px_6()
                                        .h(ui_px(28., cx))
                                        .flex_shrink_0()
                                        .text_xs()
                                        .text_color(rgb(0xc0392b))
                                        .child(error),
                                )
                            })
                            .child(footer),
                    ),
            )
            .into_any_element()
    }
}

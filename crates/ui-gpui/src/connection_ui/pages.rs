use super::*;

impl Explorer {
    pub(super) fn general_page(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let TransportChoice { endpoint, tls } = self.transport;
        let ws = endpoint == EndpointKind::WebSocket;
        let protocol_view = cx.weak_entity();
        let muted = cx.theme().muted_foreground;
        div()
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
                        .child(connection_switch(
                            "modal-certificate-validation",
                            "Validate certificate",
                            self.validate_certificate,
                            Some(if tls {
                                "Verify the broker's identity. Turning this off leaves the broker unauthenticated."
                            } else {
                                "This setting applies when TLS encryption is on."
                            }),
                            |this, checked| this.validate_certificate = checked,
                            cx,
                        ).w(ui_px(if compact { 155. } else { 195. }, cx)))
                        .child(connection_switch(
                            "modal-tls",
                            "Encryption (tls)",
                            tls,
                            None,
                            |this, checked| this.transport.tls = checked,
                            cx,
                        ).w(ui_px(130., cx))),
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
                                        .label(if ws {
                                            "ws ▾"
                                        } else {
                                            "mqtt ▾"
                                        })
                                        .accessibility_label("Protocol")
                                        .dropdown_menu(move |menu, _, _| {
                                            [("mqtt:// (Standard)", EndpointKind::Mqtt, ""), ("ws:// (WebSocket)", EndpointKind::WebSocket, "ws")].into_iter().fold(menu, |menu, (label, choice, basepath)| {
                                                let view = protocol_view.clone();
                                                menu.item(PopupMenuItem::new(label).checked(choice == endpoint).on_click(move |_, window, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        if choice != this.transport.endpoint {
                                                            this.transport.endpoint = choice;
                                                            this.fields.basepath.update(cx, |state, cx| state.set_value(basepath, window, cx));
                                                            cx.notify();
                                                        }
                                                    });
                                                }))
                                            })
                                        }),
                                ),
                        )
                        .child(field("Host", &self.fields.host, cx))
                        .child(div().w(ui_px(140., cx)).child(field("Port", &self.fields.port, cx))),
                )
                .child(
                    div()
                        .flex()
                        .gap_5()
                        .when(ws, |row| row.child(field("Basepath", &self.fields.basepath, cx)))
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
                                        text_menu::input(&self.fields.password, |input| {
                                            input.appearance(false).mask_toggle().aria_label("Password")
                                        }),
                                    ),
                                )
                                .when(self.original_profile.as_ref().is_some_and(|p| p.password.is_some()), |column| {
                                    column.child(
                                        Checkbox::new("modal-clear-saved-password")
                                            .label("Remove saved password")
                                            .checked(self.clear_saved_password)
                                            .on_click(cx.listener(|this, value: &bool, _, cx| {
                                                this.clear_saved_password = *value;
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                )
                .into_any_element()
    }

    pub(super) fn subscriptions_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let can_subscribe = self.editor_subscriptions_loaded && !self.editor_saving;
        let subscription_qos = self.editor_subscription_qos;
        let qos_view = cx.weak_entity();
        let muted = cx.theme().muted_foreground;
        let surface = cx.theme().muted;
        let border = cx.theme().border;
        div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(!self.clean_start, |d| {
                        d.child(
                            div().text_xs().text_color(muted).child(
                                if self.protocol == ProtocolVersion::V311 {
                                    "The app updates filters it has tracked. To discard all previous filters on this Client ID, use Clean start."
                                } else {
                                    "A saved MQTT 5 session may not resume after restarting the app. Clean start clears the previous broker session."
                                },
                            ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_2()
                            .child(field("Topic", &self.fields.editor_filter, cx))
                            .child(
                                div().flex().flex_col()
                                    .child(div().text_xs().text_color(muted).child("QoS"))
                                    .child(Button::new("modal-sub-qos")
                                        .label(format!("{} ▾", qos_number(subscription_qos)))
                                        .accessibility_label(format!("Subscription QoS {}", qos_number(subscription_qos)))
                                        .dropdown_menu(move |menu, _, _| {
                                            [QoS::AtMostOnce, QoS::AtLeastOnce, QoS::ExactlyOnce].into_iter().fold(menu, |menu, qos| {
                                                let view = qos_view.clone();
                                                menu.item(PopupMenuItem::new(qos_number(qos).to_string()).checked(qos == subscription_qos).on_click(move |_, _, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        this.editor_subscription_qos = qos;
                                                        cx.notify();
                                                    });
                                                }))
                                            })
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
                                        let value = this.fields.editor_filter.read(cx).value().to_string();
                                        match TopicFilter::new(value) {
                                            Ok(filter) => {
                                                if let Some(existing) = this
                                                    .editor_subscriptions
                                                    .iter_mut()
                                                    .find(|s| s.filter == filter)
                                                {
                                                    existing.qos = this.editor_subscription_qos;
                                                    this.error = None;
                                                } else if this.editor_subscriptions.len() < 1_000 {
                                                    this.editor_subscriptions.push(
                                                        domain::Subscription {
                                                            filter,
                                                            qos: this.editor_subscription_qos,
                                                        },
                                                    );
                                                    this.error = None;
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
                            .h(ui_px(196., cx))
                            .overflow_y_scroll()
                            .bg(surface)
                            .child(div().flex().items_center().px_3().h(ui_px(26., cx))
                                .border_b_1().border_color(border).text_xs().text_color(muted)
                                .child(div().w(ui_px(40., cx)))
                                .child(div().flex_1().child("Topic"))
                                .child("QoS"))
                            .when(!can_subscribe, |d| {
                                d.child(
                                    div()
                                        .p_3()
                                        .text_sm()
                                        .text_color(muted)
                                        .child("Loading saved subscriptions…"),
                                )
                            })
                            .children(self.editor_subscriptions.iter().enumerate().map(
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
                                            div().text_sm().child(qos_number(subscription.qos).to_string()),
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
                                        this.editor_page = EditorPage::Certificates;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("modal-back-advanced")
                                    .icon(IconName::CornerUpLeft)
                                    .label("BACK")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editor_page = EditorPage::General;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Button::new("modal-session")
                            .ghost()
                            .compact()
                            .label("Session / Will")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editor_page = EditorPage::Session;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
    }

    pub(super) fn certificates_page(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_start()
            .gap_4()
            .child(certificate_row(
                "modal-select-ca",
                "Server Certificate (CA)",
                &self.fields.ca,
                cx,
            ))
            .child(certificate_row(
                "modal-select-cert",
                "Client Certificate",
                &self.fields.cert,
                cx,
            ))
            .child(certificate_row(
                "modal-select-key",
                "Client Key",
                &self.fields.key,
                cx,
            ))
            .child(
                Button::new("modal-certificates-back")
                    .mt_4()
                    .icon(IconName::CornerUpLeft)
                    .label("BACK")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.editor_page = EditorPage::Subscriptions;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    pub(super) fn session_page(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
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
            .into_any_element()
    }
}

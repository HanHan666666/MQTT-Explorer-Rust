use super::*;
use button_ui::ButtonPalette;
use gpui_kit::base::FocusTrapElement as _;
use gpui_kit::component::{button::ButtonVariants as _, switch::Switch};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum EndpointKind {
    #[default]
    Mqtt,
    WebSocket,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct TransportChoice {
    pub(super) endpoint: EndpointKind,
    pub(super) tls: bool,
}

impl From<&Transport> for TransportChoice {
    fn from(transport: &Transport) -> Self {
        let (endpoint, tls) = match transport {
            Transport::Tcp { .. } => (EndpointKind::Mqtt, false),
            Transport::Tls { .. } => (EndpointKind::Mqtt, true),
            Transport::WebSocket { .. } => (EndpointKind::WebSocket, false),
            Transport::SecureWebSocket { .. } => (EndpointKind::WebSocket, true),
        };
        Self { endpoint, tls }
    }
}

impl TransportChoice {
    pub(super) fn build(
        self,
        host: &str,
        port: u16,
        basepath: &str,
        tls: TlsOptions,
    ) -> Result<(Transport, Option<TlsOptions>), &'static str> {
        let (active_tls, inactive_tls) = if self.tls {
            (Some(tls), None)
        } else if tls.ca_certificate.is_some()
            || tls.client_certificate.is_some()
            || tls.client_key.is_some()
            || tls.key_passphrase.is_some()
        {
            (None, Some(tls))
        } else {
            (None, None)
        };
        let transport = match self.endpoint {
            EndpointKind::Mqtt => {
                let host = tcp_host(host)?.to_owned();
                match active_tls {
                    Some(tls) => Transport::Tls { host, port, tls },
                    None => Transport::Tcp { host, port },
                }
            }
            EndpointKind::WebSocket => {
                let url = websocket_url(host, port, basepath, self.tls)?;
                match active_tls {
                    Some(tls) => Transport::SecureWebSocket { url, tls },
                    None => Transport::WebSocket { url },
                }
            }
        };
        Ok((transport, inactive_tls))
    }
}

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
                .child(text_menu::input(state, |input| {
                    input.appearance(false).aria_label(label)
                })),
        )
        .into_any_element()
}

fn connection_switch(
    id: &'static str,
    label: &'static str,
    checked: bool,
    tooltip: Option<&'static str>,
    set_checked: fn(&mut Explorer, bool),
    cx: &mut Context<Explorer>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .child(
            Switch::new(id)
                .checked(checked)
                .color(rgb(0x335c67))
                .accessibility_label(label)
                .when_some(tooltip, |switch, tooltip| switch.tooltip(tooltip))
                .on_change(cx.listener(move |this, value, _, cx| {
                    set_checked(this, *value);
                    cx.notify();
                })),
        )
        .child(
            div()
                .id((id, 1_u32))
                .cursor_pointer()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!("{label} ({})", if checked { "On" } else { "Off" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Match the classic form label without adding a second tab stop.
                    set_checked(this, !checked);
                    cx.notify();
                })),
        )
}

fn uri(profile: &ConnectionProfile) -> String {
    match &profile.transport {
        Transport::Tcp { host, port } => format!("mqtt://{}:{port}", uri_host(host)),
        Transport::Tls { host, port, .. } => format!("mqtts://{}:{port}", uri_host(host)),
        Transport::WebSocket { url } | Transport::SecureWebSocket { url, .. } => url.clone(),
    }
}

fn uri_host(host: &str) -> String {
    if let Some(ip) = ipv6_literal(host) {
        format!("[{ip}]")
    } else {
        host.to_owned()
    }
}

fn ipv6_literal(host: &str) -> Option<&str> {
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.strip_suffix(']')?,
        None => host,
    };
    let address = match host.split_once('%') {
        Some((address, scope)) if !scope.is_empty() => address,
        Some(_) => return None,
        None => host,
    };
    address.parse::<std::net::Ipv6Addr>().ok().map(|_| host)
}

fn tcp_host(host: &str) -> Result<&str, &'static str> {
    const ERROR: &str =
        "Enter only the broker hostname or IP in Host. Set Protocol and Port separately.";
    let host = host.trim();
    if host.is_empty()
        || host.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#')
        })
    {
        return Err(ERROR);
    }
    // Colons and brackets are allowed only in IPv6 literals. Preserve an
    // optional zone ID for scoped TCP addresses and omit the URI brackets.
    if host.contains([':', '[', ']', '%']) {
        let address = ipv6_literal(host).ok_or(ERROR)?;
        if address.contains(['[', ']'])
            || address
                .split_once('%')
                .is_some_and(|(_, scope)| scope.contains(['%', ':']))
        {
            return Err(ERROR);
        }
        Ok(address)
    } else {
        Ok(host)
    }
}

fn websocket_url(host: &str, port: u16, path: &str, tls: bool) -> Result<String, &'static str> {
    let ipv6 = host.parse::<std::net::Ipv6Addr>().ok();
    let host = ipv6.map_or_else(|| host.to_owned(), |ip| format!("[{ip}]"));
    let host = url::Host::parse(&host)
        .map_err(|_| "Enter a WebSocket host without a URL scheme, port, or path")?;
    let scheme = if tls { "wss" } else { "ws" };
    let url = url::Url::parse(&format!(
        "{scheme}://{host}:{port}/{}",
        path.trim().strip_prefix('/').unwrap_or(path.trim())
    ))
    .map_err(|_| "Enter a valid WebSocket address")?;
    if port == 0 || url.fragment().is_some() {
        return Err("Enter a valid WebSocket port and a Basepath without a fragment");
    }
    Ok(url.into())
}

pub(super) fn websocket_fields(url: String) -> (String, String, String) {
    let Ok(parsed) = url::Url::parse(&url) else {
        return (url, String::new(), String::new());
    };
    let path = parsed.path();
    // The form accepts either "mqtt" or "/mqtt". Keep both slashes in a
    // stored double-slash path so saving it does not change the endpoint.
    let mut path = if path.starts_with("//") {
        path
    } else {
        path.strip_prefix('/').unwrap_or(path)
    }
    .to_owned();
    if let Some(query) = parsed.query() {
        path.push('?');
        path.push_str(query);
    }
    (
        parsed.host_str().unwrap_or_default().to_owned(),
        parsed
            .port_or_known_default()
            .map(|port| port.to_string())
            .unwrap_or_default(),
        path,
    )
}

fn certificate_row(
    id: &'static str,
    label: &'static str,
    state: &Entity<InputState>,
    cx: &mut Context<Explorer>,
) -> Div {
    let path = state.read(cx).value();
    let filename = std::path::Path::new(path.as_str())
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    let choose = state.clone();
    let clear = state.clone();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .items_start()
        .child(
            Button::new(id)
                .icon(IconName::Lock)
                .label(label)
                .tooltip("Select a file")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_certificate(label, choose.clone(), window, cx)
                })),
        )
        .when(!filename.is_empty(), |row| {
            row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .w_full()
                    .child(
                        Button::new((id, 1_u32))
                            .ghost()
                            .compact()
                            .icon(IconName::X)
                            .accessibility_label(format!("Clear {label}"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                clear.update(cx, |state, cx| state.set_value("", window, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(filename),
                    ),
            )
        })
}

impl Explorer {
    fn browse_profile(&mut self, id: ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_connection != Some(id) {
            self.select_connection(id, window, cx);
        }
        if self.edit_id != Some(id) {
            self.edit(Some(id), window, cx);
        }
    }

    pub(super) fn toggle_editor_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting_profile.is_some() {
            self.cancel_connection_attempt(cx);
        } else if !self.editor_saving {
            self.connect_after_save = true;
            // A newly selected saved profile loads its filters asynchronously.
            // That load resumes this action once its draft is complete.
            if self.editor_subscriptions_loaded || self.error.is_some() {
                self.save(window, cx);
            }
        }
    }

    fn select_certificate(
        &mut self,
        label: &'static str,
        field: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.editor_generation;
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(label.into()),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = result.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if !this.editing
                    || this.editor_generation != generation
                    || this.editor_saving
                    || this.connecting_profile.is_some()
                {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            if let Some(path) = path.to_str() {
                                field.update(cx, |state, cx| state.set_value(path, window, cx));
                                this.error = None;
                            } else {
                                this.error =
                                    Some("Choose a certificate file with a Unicode path".into());
                            }
                        }
                    }
                    Ok(Err(error)) => this.error = Some(format!("Open dialog failed: {error}")),
                    Ok(Ok(None)) | Err(_) => return,
                }
                cx.notify();
            });
        })
        .detach();
    }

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
        let TransportChoice { endpoint, tls } = self.transport;
        let ws = endpoint == EndpointKind::WebSocket;
        let host = self.fields.host.read(cx).value();
        let port = self.fields.port.read(cx).value();
        let current_uri = if host.is_empty() {
            String::new()
        } else if ws {
            port.parse()
                .ok()
                .and_then(|port| {
                    websocket_url(&host, port, &self.fields.basepath.read(cx).value(), tls).ok()
                })
                .unwrap_or_default()
        } else {
            let scheme = if tls { "mqtts" } else { "mqtt" };
            tcp_host(&host)
                .map(|host| format!("{scheme}://{}:{port}", uri_host(host)))
                .unwrap_or_default()
        };
        let can_subscribe = self.editor_subscriptions_loaded && !self.editor_saving;
        let subscriptions = self.editor_subscriptions.clone();
        let subscription_qos = self.editor_subscription_qos;
        let qos_view = cx.weak_entity();
        let protocol_view = cx.weak_entity();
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
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                if this.editor_saving || this.connecting_profile.is_some() {
                                    return;
                                }
                                this.browse_profile(id, window, cx);
                                if event.click_count() == 2 {
                                    this.toggle_editor_connection(window, cx);
                                }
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
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(ui_px(20., cx))
                    .child("MQTT Connection"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(current_uri),
            )
            .child(
                Button::new("modal-close")
                    .ghost()
                    .compact()
                    .flex_shrink_0()
                    .icon(IconName::X)
                    .accessibility_label("Close connection settings")
                    .tooltip("Close connection settings (Esc)")
                    .disabled(self.editor_saving)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close_editor(window, cx);
                    })),
            );

        let body = match self.editor_page {
            1 => {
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
                                        this.editor_page = 2;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("modal-back-advanced")
                                    .icon(IconName::CornerUpLeft)
                                    .label("BACK")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editor_page = 0;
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
                                this.editor_page = 3;
                                cx.notify();
                            })),
                    )
                    .into_any_element()
            }
            2 => div()
                .flex()
                .flex_col()
                .items_start()
                .gap_4()
                .child(certificate_row("modal-select-ca", "Server Certificate (CA)", &self.fields.ca, cx))
                .child(certificate_row("modal-select-cert", "Client Certificate", &self.fields.cert, cx))
                .child(certificate_row("modal-select-key", "Client Key", &self.fields.key, cx))
                .child(
                    Button::new("modal-certificates-back")
                        .mt_4()
                        .icon(IconName::CornerUpLeft)
                        .label("BACK")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editor_page = 1;
                            cx.notify();
                        })),
                )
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
                            self.original_profile.is_none()
                                || self.editor_saving
                                || self.connecting_profile.is_some(),
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.confirm_clear(true, window, cx)),
                        ),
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
                            this.toggle_editor_connection(window, cx)
                        })),
                )
            })
            .when(self.editor_page == 3, |d| {
                d.child(
                    Button::new("modal-back")
                        .icon(IconName::CornerUpLeft)
                        .label("BACK")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.editor_page = 1;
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
                        if window.has_active_dialog(cx) || window.default_prevented() { return; }
                        if event.keystroke.key == "escape" {
                            this.close_editor(window, cx);
                            cx.stop_propagation();
                            return;
                        }
                        if this.editor_page != 0 || this.editor_saving || this.connecting_profile.is_some()
                            || event.keystroke.modifiers != Modifiers::default() { return; }
                        let direction = match event.keystroke.key.as_str() {
                            "up" => -1,
                            "down" => 1,
                            _ => return,
                        };
                        if let Some(id) = this.snapshot.as_ref().and_then(|s| {
                            let index = s.profiles.iter().position(|p| Some(p.id) == this.edit_id)?;
                            s.profiles.get(index.checked_add_signed(direction)?).map(|p| p.id)
                        }) {
                            this.browse_profile(id, window, cx);
                            window.prevent_default();
                            cx.stop_propagation();
                        }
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
                            .children(update_ui::banner(cx))
                            .child(
                                div()
                                    .id("modal-editor-scroll")
                                    .flex_1()
                                    .min_h_0()
                                    .relative()
                                    .overflow_y_scroll()
                                    .px_6()
                                    .when(self.editor_page == 1, |d| d.py_2())
                                    .when(self.editor_page != 1, |d| d.py_4())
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
                            .when(matches!(self.editor_page, 0 | 3), |d| d.child(footer)),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        EndpointKind, TlsOptions, Transport, TransportChoice, tcp_host, uri_host, websocket_fields,
        websocket_url,
    };

    #[test]
    fn transport_choice_round_trips_each_protocol_and_tls_combination() {
        let tls = TlsOptions {
            ca_certificate: Some("fixture-ca.pem".into()),
            client_certificate: Some("fixture-cert.pem".into()),
            client_key: Some("fixture-key.pem".into()),
            key_passphrase: Some(domain::CredentialReference("fixture-reference".into())),
        };
        let host = "broker.example";
        let port = 1884;
        let basepath = "mqtt?version=2";
        for (endpoint, encrypted, expected) in [
            (
                EndpointKind::Mqtt,
                false,
                Transport::Tcp {
                    host: host.into(),
                    port,
                },
            ),
            (
                EndpointKind::Mqtt,
                true,
                Transport::Tls {
                    host: host.into(),
                    port,
                    tls: tls.clone(),
                },
            ),
            (
                EndpointKind::WebSocket,
                false,
                Transport::WebSocket {
                    url: "ws://broker.example:1884/mqtt?version=2".into(),
                },
            ),
            (
                EndpointKind::WebSocket,
                true,
                Transport::SecureWebSocket {
                    url: "wss://broker.example:1884/mqtt?version=2".into(),
                    tls: tls.clone(),
                },
            ),
        ] {
            let choice = TransportChoice {
                endpoint,
                tls: encrypted,
            };
            assert_eq!(TransportChoice::from(&expected), choice);
            let (transport, inactive_tls) =
                choice.build(host, port, basepath, tls.clone()).unwrap();
            assert_eq!(transport, expected);
            assert_eq!(inactive_tls.as_ref(), (!encrypted).then_some(&tls));
        }
        let empty_tls = TlsOptions {
            ca_certificate: None,
            client_certificate: None,
            client_key: None,
            key_passphrase: None,
        };
        assert_eq!(
            TransportChoice::default()
                .build(host, port, basepath, empty_tls)
                .unwrap()
                .1,
            None
        );
    }

    #[test]
    fn stored_websocket_urls_round_trip_through_the_classic_form() {
        for (address, tls) in [
            ("ws://localhost:8080/ws", false),
            ("wss://[::1]/mqtt%20test?version=2", true),
            ("wss://localhost//nested", true),
        ] {
            let (host, port, path) = websocket_fields(address.into());
            assert_eq!(
                websocket_url(&host, port.parse().unwrap(), &path, tls),
                Ok(address.into())
            );
        }
        assert!(websocket_url("ws://localhost/mqtt", 8080, "ws", false).is_err());
        assert!(websocket_url("localhost", 0, "ws", false).is_err());
        assert!(websocket_url("localhost", 8080, "ws#fragment", false).is_err());
    }

    #[test]
    fn literal_ipv6_host_is_normalized_for_tcp_and_formatted_for_uri() {
        assert_eq!(tcp_host("[::1]"), Ok("::1"));
        assert_eq!(tcp_host("::1"), Ok("::1"));
        assert_eq!(tcp_host(" [fe80::1%3] "), Ok("fe80::1%3"));
        assert_eq!(uri_host("fe80::1%3"), "[fe80::1%3]");
        assert_eq!(uri_host("::1"), "[::1]");
        assert_eq!(
            websocket_url("::1", 1883, "mqtt", false),
            Ok("ws://[::1]:1883/mqtt".into())
        );
        assert_eq!(
            websocket_url("[::1]", 1883, "mqtt", false),
            Ok("ws://[::1]:1883/mqtt".into())
        );
    }

    #[test]
    fn tcp_host_accepts_hosts_but_not_complete_endpoints() {
        for host in ["broker.example", "localhost", "192.0.2.5", "mqtt-broker"] {
            assert_eq!(tcp_host(host), Ok(host));
        }
        for host in [
            "mqtt://broker.example:1883",
            "broker.example:1883",
            "broker.example/path",
            "[not-an-ip]",
            "[::1]:1883",
            "user@localhost",
            "broker name",
        ] {
            assert!(tcp_host(host).is_err(), "accepted {host}");
        }
    }
}

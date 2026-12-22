use super::*;

impl Explorer {
    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_saving || self.connecting_profile.is_some() {
            return;
        }
        let connect_after_save = std::mem::take(&mut self.connect_after_save);
        if !self.editor_subscriptions_loaded {
            self.error = Some("Wait for the saved subscriptions to load".into());
            cx.notify();
            return;
        }
        let name = self.fields.name.read(cx).value().trim().to_owned();
        let host = self.fields.host.read(cx).value().trim().to_owned();
        let client = self.fields.client.read(cx).value().trim().to_owned();
        let user = self.fields.username.read(cx).value().trim().to_owned();
        let password = self.fields.password.read(cx).value().to_string();
        let clear_saved_password = self.clear_saved_password;
        if clear_saved_password && !password.is_empty() {
            self.error = Some("Clear the new password or uncheck Remove saved password".into());
            cx.notify();
            return;
        }
        if name.is_empty() || host.is_empty() || client.is_empty() {
            self.error = Some("Name, host and client ID are required".into());
            cx.notify();
            return;
        }
        let port = match self.fields.port.read(cx).value().parse::<u16>() {
            Ok(p) if p > 0 => p,
            _ => {
                self.error = Some("Enter a valid port".into());
                cx.notify();
                return;
            }
        };
        let id = self.edit_id.unwrap_or_default();
        let old = self.original_profile.as_ref();
        let path = |state: &Entity<InputState>| {
            let value = state.read(cx).value().trim().to_owned();
            (!value.is_empty()).then(|| std::path::PathBuf::from(value))
        };
        let tls = TlsOptions {
            ca_certificate: path(&self.fields.ca),
            client_certificate: path(&self.fields.cert),
            client_key: path(&self.fields.key),
            key_passphrase: old
                .and_then(ConnectionProfile::saved_tls)
                .and_then(|tls| tls.key_passphrase.clone()),
        };
        let basepath = self.fields.basepath.read(cx).value();
        let (transport, inactive_tls) = match self.transport.build(&host, port, &basepath, tls) {
            Ok(transport) => transport,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let proxy_host = self.fields.proxy_host.read(cx).value().trim().to_owned();
        let proxy = if proxy_host.is_empty() {
            None
        } else {
            let proxy_port = match self.fields.proxy_port.read(cx).value().parse::<u16>() {
                Ok(port) if port > 0 => port,
                _ => {
                    self.error = Some("Enter a valid proxy port".into());
                    cx.notify();
                    return;
                }
            };
            Some(ProxyOptions {
                kind: match self.proxy_kind {
                    0 => ProxyKind::Http,
                    1 => ProxyKind::Https,
                    _ => ProxyKind::Socks5,
                },
                host: proxy_host,
                port: proxy_port,
                username: old.and_then(|p| p.proxy.as_ref()?.username.clone()),
                password: old.and_then(|p| p.proxy.as_ref()?.password.clone()),
            })
        };
        let expiry = self.fields.expiry.read(cx).value().trim().to_owned();
        let session_expiry_seconds = if expiry.is_empty() {
            None
        } else {
            match expiry.parse::<u32>() {
                Ok(value) => Some(value),
                Err(_) => {
                    self.error = Some("Enter a valid session expiry".into());
                    cx.notify();
                    return;
                }
            }
        };
        let will_topic = self.fields.will_topic.read(cx).value().to_string();
        let will_payload = self.fields.will_payload.read(cx).value().to_string();
        let will = if will_topic.is_empty() {
            if !will_payload.is_empty() {
                self.error = Some("Enter a will topic or clear the will payload".into());
                cx.notify();
                return;
            }
            None
        } else {
            match TopicName::new(will_topic) {
                Ok(topic) => Some(WillConfig {
                    topic,
                    payload: will_payload,
                    qos: self.will_qos,
                    retain: self.will_retain,
                }),
                Err(error) => {
                    self.error = Some(format!("Invalid will topic: {error}"));
                    cx.notify();
                    return;
                }
            }
        };
        let profile = ConnectionProfile {
            id,
            name,
            protocol: self.protocol,
            client_id: client,
            transport,
            validate_certificate: self.validate_certificate,
            inactive_tls,
            username: (!user.is_empty()).then_some(user),
            password: old.and_then(|p| p.password.clone()),
            proxy,
            keep_alive_seconds: old.map_or(30, |p| p.keep_alive_seconds),
            clean_start: self.clean_start,
            session_expiry_seconds,
            will,
        };
        let Some(core) = self.core.clone() else {
            return;
        };
        let editor_generation = self.editor_generation;
        // Allocate a draft ID once, including when a later credential or
        // connection step fails, so retries never create duplicate profiles.
        self.edit_id = Some(id);
        self.editor_saving = true;
        self.modal_focus.focus(window, cx);
        let subscriptions = self.editor_subscriptions.clone();
        let original = self.original_profile.clone();
        let original_filters = self.original_filters.clone();
        cx.spawn_in(window, async move |view, cx| {
            let saved = core
                .save_profile_edit_with_password_clear(
                    profile,
                    (!password.is_empty()).then_some(password),
                    original,
                    original_filters,
                    subscriptions.clone(),
                    clear_saved_password,
                )
                .await;
            let connect = if saved.is_ok() && connect_after_save {
                core.connect_interactive(id).await
            } else {
                Ok(())
            };
            let _ = view.update_in(cx, |this, _, cx| {
                if this.editor_generation != editor_generation || this.edit_id != Some(id) {
                    return;
                }
                this.editor_saving = false;
                match saved {
                    Ok(profile) => {
                        this.original_profile = Some(profile);
                        this.clear_saved_password = false;
                        let mut filters = subscriptions;
                        filters.sort_by(|a, b| a.filter.as_str().cmp(b.filter.as_str()));
                        this.original_filters = filters;
                        if let Err(error) = connect {
                            this.error = Some(error.to_string());
                            cx.notify();
                            return;
                        }
                        if this.selected_connection == Some(id) {
                            this.refresh_subscriptions(cx);
                        }
                        if connect_after_save {
                            // A poll started before Connect could report the
                            // session as missing or still stopped.
                            this.revision = this.revision.wrapping_add(1);
                            this.history_loading = false;
                            this.connecting_profile = Some(id);
                        }
                        this.error = None;
                        this.notice = if connect_after_save {
                            "Connecting…"
                        } else {
                            "Connection saved"
                        }
                        .into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn open_connection_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.snapshot.is_none()
            || self.editing
            || self.editor_saving
            || self.disconnecting_profile.is_some()
            || window.has_active_dialog(cx)
        {
            return;
        }
        self.open_connections_on_start = false;
        let id = self.snapshot.as_ref().and_then(|snapshot| {
            self.selected_connection
                .filter(|selected| {
                    snapshot
                        .profiles
                        .iter()
                        .any(|profile| profile.id == *selected)
                })
                .or_else(|| snapshot.profiles.first().map(|profile| profile.id))
        });
        if let Some(id) = id.filter(|id| self.selected_connection != Some(*id)) {
            // Selecting a stored profile makes its local history available
            // when the dialog is dismissed. It does not start a session.
            self.select_connection(id, window, cx);
        }
        self.edit(id, window, cx);
    }
    pub(super) fn edit(
        &mut self,
        id: Option<ConnectionId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editor_saving || self.connecting_profile.is_some() {
            return;
        }
        if !self.editing {
            self.previous_focus = window.focused(cx);
            self.modal_focus.focus(window, cx);
        }
        self.editor_page = EditorPage::General;
        self.drawer_open = false;
        self.connect_after_save = false;
        self.settings_open = false;
        self.editor_generation = self.editor_generation.wrapping_add(1);
        let profile = id.and_then(|id| {
            self.snapshot
                .as_ref()?
                .profiles
                .iter()
                .find(|p| p.id == id)
                .cloned()
        });
        self.edit_id = profile.as_ref().map(|p| p.id);
        self.original_profile = profile.clone();
        self.clear_saved_password = false;
        self.original_filters.clear();
        self.editor_subscriptions.clear();
        self.editor_subscription_qos = QoS::AtMostOnce;
        self.editor_subscriptions_loaded = self.edit_id.is_none();
        if let (Some(core), Some(id)) = (self.core.clone(), self.edit_id) {
            let generation = self.editor_generation;
            cx.spawn_in(window, async move |view, cx| {
                let result = core.subscriptions(id).await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.editor_generation != generation || this.edit_id != Some(id) {
                        return;
                    }
                    match result {
                        Ok(filters) => {
                            this.original_filters = filters.clone();
                            this.editor_subscriptions = filters;
                            this.editor_subscriptions_loaded = true;
                            if this.connect_after_save {
                                this.save(window, cx);
                            }
                        }
                        Err(error) => {
                            this.connect_after_save = false;
                            this.error = Some(format!("Unable to load subscriptions: {error}"))
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.editor_subscriptions = ["#", "$SYS/#"]
                .into_iter()
                .map(|filter| domain::Subscription {
                    filter: TopicFilter::new(filter).expect("valid default filter"),
                    qos: QoS::AtMostOnce,
                })
                .collect();
        }
        let mut ca = String::new();
        let mut cert = String::new();
        let mut key = String::new();
        let mut proxy_host = String::new();
        let mut proxy_port = String::new();
        let mut expiry = String::new();
        let mut will_topic = String::new();
        let mut will_payload = String::new();
        let mut basepath = String::new();
        self.will_qos = QoS::AtMostOnce;
        self.will_retain = false;
        let (name, host, port, client, user) = if let Some(p) = profile {
            self.protocol = p.protocol;
            self.validate_certificate = p.validate_certificate;
            self.clean_start = p.clean_start;
            if let Some(will) = &p.will {
                will_topic = will.topic.as_str().to_owned();
                will_payload = will.payload.clone();
                self.will_qos = will.qos;
                self.will_retain = will.retain;
            }
            expiry = p
                .session_expiry_seconds
                .map(|v| v.to_string())
                .unwrap_or_default();
            if let Some(proxy) = &p.proxy {
                proxy_host = proxy.host.clone();
                proxy_port = proxy.port.to_string();
                self.proxy_kind = match proxy.kind {
                    ProxyKind::Http => 0,
                    ProxyKind::Https => 1,
                    ProxyKind::Socks5 => 2,
                };
            }
            if let Some(tls) = p.saved_tls() {
                let path = |value: &Option<std::path::PathBuf>| {
                    value
                        .as_ref()
                        .map(|v| v.to_string_lossy().into_owned())
                        .unwrap_or_default()
                };
                ca = path(&tls.ca_certificate);
                cert = path(&tls.client_certificate);
                key = path(&tls.client_key);
            }
            self.transport = TransportChoice::from(&p.transport);
            let (host, port) = match p.transport {
                Transport::Tcp { host, port } | Transport::Tls { host, port, .. } => {
                    (host, port.to_string())
                }
                Transport::WebSocket { url } | Transport::SecureWebSocket { url, .. } => {
                    let (host, port, path) = connection_ui::websocket_fields(url);
                    basepath = path;
                    (host, port)
                }
            };
            (
                p.name,
                host,
                port,
                p.client_id,
                p.username.unwrap_or_default(),
            )
        } else {
            self.protocol = ProtocolVersion::V5;
            self.transport = TransportChoice::default();
            self.validate_certificate = true;
            self.proxy_kind = 0;
            self.clean_start = true;
            (
                "new connection".into(),
                String::new(),
                "1883".into(),
                format!("mqtt-explorer-{}", ConnectionId::new().0),
                String::new(),
            )
        };
        for (state, value) in [
            (&self.fields.name, name),
            (&self.fields.host, host),
            (&self.fields.port, port),
            (&self.fields.basepath, basepath),
            (&self.fields.editor_filter, String::new()),
            (&self.fields.client, client),
            (&self.fields.username, user),
            (&self.fields.password, String::new()),
            (&self.fields.ca, ca),
            (&self.fields.cert, cert),
            (&self.fields.key, key),
            (&self.fields.proxy_host, proxy_host),
            (&self.fields.proxy_port, proxy_port),
            (&self.fields.expiry, expiry),
            (&self.fields.will_topic, will_topic),
            (&self.fields.will_payload, will_payload),
        ] {
            state.update(cx, |s, cx| s.set_value(value, window, cx));
        }
        self.fields
            .password
            .update(cx, |state, cx| state.set_masked(true, window, cx));
        self.editing = true;
        self.error = None;
        // Populate the draft first, then move focus after the dialog has joined
        // the rendered focus tree. Focusing before mounting can be discarded.
        let generation = self.editor_generation;
        cx.on_next_frame(window, move |this, window, cx| {
            if this.editing && this.editor_generation == generation {
                this.fields
                    .name
                    .update(cx, |state, cx| state.focus(window, cx));
            }
        });
        cx.notify();
    }
    pub(super) fn cancel_connection_attempt(&mut self, cx: &mut Context<Self>) {
        if let (Some(id), Some(core)) = (self.connecting_profile.take(), self.core.clone()) {
            // A pending cancel owns the editor gate until DISCONNECT completes,
            // so reopening cannot let an old cancel stop a newer connection.
            self.editor_saving = true;
            cx.spawn(async move |view, cx| {
                let result = core.disconnect(id).await;
                let _ = view.update(cx, |this, cx| {
                    this.editor_saving = false;
                    match result {
                        Ok(()) | Err(app_core::CoreError::NotFound) => {
                            this.notice = "Connection cancelled".into();
                            this.error = None;
                        }
                        Err(error) => this.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
        }
    }
    pub(super) fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_saving {
            return;
        }
        self.cancel_connection_attempt(cx);
        self.editing = false;
        self.editor_page = EditorPage::General;
        self.connect_after_save = false;
        self.drawer_open = false;
        self.last_edit_focus = None;
        self.editor_generation = self.editor_generation.wrapping_add(1);
        if let Some(focus) = self.previous_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }
}

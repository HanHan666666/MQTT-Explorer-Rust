//! Native GPUI presentation over the application facade.
mod publish_payload;

use app_core::{Content, CoreHandle, Format, Snapshot};
use domain::{
    ConnectionId, ConnectionProfile, MessageId, MessageMeta, ProtocolVersion, ProxyKind,
    ProxyOptions, PublishProperties, QoS, TlsOptions, TopicFilter, TopicId, TopicName, Transport,
    WillConfig,
};
use gpui_kit::{
    base::{Disableable as _, StyledExt as _},
    component::{
        ActiveTheme, VirtualListScrollHandle, WindowExt as _,
        button::Button,
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState, Textarea, TextareaState},
        table::{Column, DataTable, TableDelegate, TableEvent, TableState},
        v_virtual_list,
    },
    prelude::FluentBuilder as _,
    *,
};
use publish_payload::{PayloadInputMode, parse_payload};
use std::{collections::HashMap, rc::Rc, time::Duration};

const MAX_PROPERTIES_INPUT: usize = 16 * 1024;
const MAX_PROPERTIES_PREVIEW: usize = 64 * 1024;
const MAX_PUBLISH_HISTORY: usize = 20;
const MAX_HISTORY_INPUT_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct PublishedEntry {
    connection: ConnectionId,
    topic: String,
    bytes: usize,
    qos: QoS,
    retain: bool,
    input: Option<String>,
    properties: String,
    mode: PayloadInputMode,
}

fn parse_properties(text: &str) -> Result<Option<PublishProperties>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    if text.len() > MAX_PROPERTIES_INPUT {
        return Err("Publish properties must be at most 16 KiB".into());
    }
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| format!("Invalid publish properties JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or("Publish properties must be a JSON object")?;
    let mut defaults =
        serde_json::to_value(PublishProperties::default()).map_err(|error| error.to_string())?;
    let fields = defaults
        .as_object_mut()
        .expect("properties serialize as an object");
    for (key, value) in object {
        if !fields.contains_key(key) {
            return Err(format!("Unknown publish property: {key}"));
        }
        fields.insert(key.clone(), value.clone());
    }
    serde_json::from_value(defaults)
        .map(Some)
        .map_err(|error| format!("Invalid publish properties: {error}"))
}

fn properties_preview(properties: &PublishProperties) -> String {
    struct LimitedWriter(Vec<u8>);
    impl std::io::Write for LimitedWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > MAX_PROPERTIES_PREVIEW.saturating_sub(self.0.len()) {
                return Err(std::io::Error::other("properties preview exceeds limit"));
            }
            self.0.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = LimitedWriter(Vec::new());
    match serde_json::to_writer_pretty(&mut output, properties) {
        Ok(()) => String::from_utf8(output.0).unwrap_or_default(),
        Err(_) => "Properties exceed the 64 KiB display limit".into(),
    }
}

// All rendering and input state stays on GPUI; application I/O is delegated
// to the core worker through bounded async requests.
struct MessageTable {
    rows: Vec<MessageMeta>,
    topics: HashMap<TopicId, String>,
}
impl MessageTable {
    fn text(&self, row: usize, col: usize) -> String {
        let Some(m) = self.rows.get(row) else {
            return String::new();
        };
        match col {
            0 => m
                .received_at
                .duration_since(std::time::UNIX_EPOCH)
                .map(|v| format!("{}.{:03}", v.as_secs(), v.subsec_millis()))
                .unwrap_or_else(|_| "Before epoch".into()),
            1 => self
                .topics
                .get(&m.topic_id)
                .cloned()
                .unwrap_or_else(|| "Unknown topic".into()),
            2 => format!("{:?}", m.qos),
            3 => {
                if m.retain {
                    "Yes".into()
                } else {
                    "No".into()
                }
            }
            4 => m.payload_len.to_string(),
            _ => format!("{:?}", m.payload_state),
        }
    }
}
impl TableDelegate for MessageTable {
    fn columns_count(&self, _: &App) -> usize {
        6
    }
    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }
    fn column(&self, col: usize, _: &App) -> Column {
        match col {
            0 => Column::new("time", "Received (UTC epoch)").width(190.),
            1 => Column::new("topic", "Topic").width(260.),
            2 => Column::new("qos", "QoS").width(120.),
            3 => Column::new("retain", "Retain").width(80.),
            4 => Column::new("length", "Bytes").width(90.),
            _ => Column::new("storage", "Payload").width(130.),
        }
    }
    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.text(row, col)
    }
    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        Some(self.text(row, col).into())
    }
}

struct Fields {
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    client: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    search: Entity<InputState>,
    filter: Entity<InputState>,
    topic: Entity<InputState>,
    payload: Entity<TextareaState>,
    publish_properties: Entity<TextareaState>,
    preview: Entity<TextareaState>,
    properties_preview: Entity<TextareaState>,
    will_topic: Entity<InputState>,
    will_payload: Entity<InputState>,
    ca: Entity<InputState>,
    cert: Entity<InputState>,
    key: Entity<InputState>,
    proxy_host: Entity<InputState>,
    proxy_port: Entity<InputState>,
    expiry: Entity<InputState>,
    hot_limit: Entity<InputState>,
    archive_limit: Entity<InputState>,
}
impl Fields {
    fn new(window: &mut Window, cx: &mut Context<Explorer>) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Connection name")),
            host: cx
                .new(|cx| InputState::new(window, cx).placeholder("Broker host or WebSocket URL")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("1883")),
            client: cx.new(|cx| InputState::new(window, cx).placeholder("Client ID")),
            username: cx.new(|cx| InputState::new(window, cx).placeholder("Username (optional)")),
            password: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Password (optional)")
                    .masked(true)
            }),
            search: cx.new(|cx| InputState::new(window, cx).placeholder("Search topics")),
            filter: cx.new(|cx| InputState::new(window, cx).default_value("#")),
            topic: cx.new(|cx| InputState::new(window, cx).placeholder("Publish topic")),
            payload: cx.new(|cx| TextareaState::new(window, cx).placeholder("Payload text")),
            publish_properties: cx.new(|cx| TextareaState::new(window, cx).placeholder(
                r#"Optional MQTT 5 JSON, e.g. {"content_type":"application/json","message_expiry_interval":60,"user_properties":[["source","explorer"]]}"#,
            )),
            preview: cx.new(|cx| TextareaState::new(window, cx).placeholder("Select a message")),
            properties_preview: cx.new(|cx| TextareaState::new(window, cx).placeholder("Select a message")),
            will_topic: cx.new(|cx| InputState::new(window, cx).placeholder("Will topic (optional)")),
            will_payload: cx.new(|cx| InputState::new(window, cx).placeholder("Will payload text")),
            ca: cx.new(|cx| {
                InputState::new(window, cx).placeholder("CA certificate path (optional)")
            }),
            cert: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Client certificate path (optional)")
            }),
            key: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Client private key path (optional)")
            }),
            proxy_host: cx
                .new(|cx| InputState::new(window, cx).placeholder("Proxy host (optional)")),
            proxy_port: cx.new(|cx| InputState::new(window, cx).placeholder("Proxy port")),
            expiry: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Session expiry seconds (optional)")
            }),
            hot_limit: cx.new(|cx| InputState::new(window, cx)),
            archive_limit: cx.new(|cx| InputState::new(window, cx)),
        }
    }
}

pub struct Explorer {
    core: Option<CoreHandle>,
    error: Option<String>,
    notice: String,
    snapshot: Option<Snapshot>,
    selected_connection: Option<ConnectionId>,
    selected_topic: Option<TopicId>,
    selected_topic_name: String,
    selected_message: Option<MessageId>,
    published: Vec<PublishedEntry>,
    publish_generation: HashMap<ConnectionId, u64>,
    saved_subscriptions: Vec<domain::Subscription>,
    subscription_revision: u64,
    subscription_search: Entity<InputState>,
    editing: bool,
    edit_id: Option<ConnectionId>,
    editor_generation: u64,
    protocol: ProtocolVersion,
    transport: usize,
    proxy_kind: usize,
    clean_start: bool,
    qos: QoS,
    subscription_qos: QoS,
    retain: bool,
    payload_mode: PayloadInputMode,
    will_qos: QoS,
    will_retain: bool,
    format: Format,
    settings_open: bool,
    drawer_open: bool,
    topic_open: bool,
    value_open: bool,
    publish_open: bool,
    subscriptions_open: bool,
    publish_properties_open: bool,
    stats_open: bool,
    history_open: bool,
    publish_history_open: bool,
    settings: Option<app_core::config::AppSettings>,
    paused: bool,
    history_loading: bool,
    history_cursor: Option<app_core::HistoryCursor>,
    history_exhausted: bool,
    search: String,
    revision: u64,
    decode_revision: u64,
    sizes: Rc<Vec<Size<Pixels>>>,
    list_scroll: VirtualListScrollHandle,
    table: Entity<TableState<MessageTable>>,
    fields: Fields,
    _subscriptions: Vec<Subscription>,
    _poll: Task<()>,
}
impl Explorer {
    pub fn new(
        core: Result<CoreHandle, app_core::CoreError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (core, error) = match core {
            Ok(core) => (Some(core), None),
            Err(error) => (None, Some(error.to_string())),
        };
        let table = cx.new(|cx| {
            TableState::new(
                MessageTable {
                    rows: Vec::new(),
                    topics: HashMap::new(),
                },
                window,
                cx,
            )
            .row_selectable(true)
        });
        let selection = cx.subscribe_in(&table, window, |view, table, event, window, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(id) = table.read(cx).delegate().rows.get(*row).map(|m| m.id)
            {
                view.select_message(id, window, cx);
            }
        });
        let fields = Fields::new(window, cx);
        let subscription_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter saved subscriptions"));
        let search_subscription = cx.subscribe(&subscription_search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        // One coalesced poll is in flight at a time. The revision rejects
        // results from an older connection, topic, or search selection.
        if let Some(settings_core) = core.clone() {
            cx.spawn(async move |view, cx| {
                let result = settings_core.settings().await;
                let _ = view.update(cx, |this, cx| {
                    match result {
                        Ok(settings) => match settings.theme {
                            app_core::config::ThemeMode::Light => {
                                gpui_kit::component::theme::Theme::change(
                                    gpui_kit::component::theme::ThemeMode::Light,
                                    None,
                                    cx,
                                )
                            }
                            app_core::config::ThemeMode::Dark => {
                                gpui_kit::component::theme::Theme::change(
                                    gpui_kit::component::theme::ThemeMode::Dark,
                                    None,
                                    cx,
                                )
                            }
                            app_core::config::ThemeMode::System => {
                                gpui_kit::component::theme::Theme::sync_system_appearance(None, cx)
                            }
                        },
                        Err(error) => this.error = Some(error.to_string()),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        let poll = cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let query = weak.update(cx, |view, _| {
                    view.core.clone().map(|core| {
                        (
                            core,
                            view.selected_connection,
                            view.selected_topic,
                            view.search.clone(),
                            view.revision,
                        )
                    })
                });
                let Ok(Some((core, connection, topic, search, revision))) = query else {
                    break;
                };
                let result = core.snapshot(connection, topic, search).await;
                if weak
                    .update_in(cx, |view, window, cx| {
                        if revision != view.revision {
                            return;
                        }
                        match result {
                            Ok(snapshot) => view.apply_snapshot(snapshot, window, cx),
                            Err(error) => {
                                view.error = Some(error.to_string());
                                cx.notify();
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            core,
            error,
            notice: String::new(),
            snapshot: None,
            selected_connection: None,
            selected_topic: None,
            selected_topic_name: String::new(),
            selected_message: None,
            published: Vec::new(),
            publish_generation: HashMap::new(),
            saved_subscriptions: Vec::new(),
            subscription_revision: 0,
            subscription_search,
            editing: false,
            edit_id: None,
            editor_generation: 0,
            protocol: ProtocolVersion::V5,
            transport: 0,
            proxy_kind: 0,
            clean_start: true,
            settings_open: false,
            drawer_open: false,
            topic_open: true,
            value_open: true,
            publish_open: true,
            subscriptions_open: false,
            publish_properties_open: false,
            stats_open: true,
            history_open: false,
            publish_history_open: false,
            settings: None,
            paused: false,
            history_loading: false,
            history_cursor: None,
            history_exhausted: false,
            qos: QoS::AtMostOnce,
            subscription_qos: QoS::AtMostOnce,
            retain: false,
            payload_mode: PayloadInputMode::Utf8,
            will_qos: QoS::AtMostOnce,
            will_retain: false,
            format: Format::Utf8,
            search: String::new(),
            revision: 0,
            decode_revision: 0,
            sizes: Rc::new(Vec::new()),
            list_scroll: VirtualListScrollHandle::new(),
            table,
            fields,
            _subscriptions: vec![selection, search_subscription],
            _poll: poll,
        }
    }
    fn apply_snapshot(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        self.sizes = Rc::new(vec![size(px(220.), px(20.)); snapshot.topics.len()]);
        if !self.paused {
            self.table.update(cx, |table, cx| {
                table.delegate_mut().rows = snapshot.messages.clone();
                table.delegate_mut().topics = snapshot.message_topics.clone();
                table.refresh(cx);
                cx.notify();
            });
        }
        let newest = if self.selected_topic.is_some() && !self.paused {
            snapshot
                .messages
                .first()
                .map(|message| message.id)
                .filter(|id| Some(*id) != self.selected_message)
        } else {
            None
        };
        self.snapshot = Some(snapshot);
        if let Some(id) = newest {
            self.select_message(id, window, cx);
            self.paused = false;
        }
        cx.notify();
    }
    fn select_message(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        // Freeze the displayed page while inspecting a message so arrivals do
        // not displace the selected row or move the user's scroll position.
        self.paused = true;
        self.selected_message = Some(id);
        let properties = self
            .table
            .read(cx)
            .delegate()
            .rows
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| m.properties.as_ref())
            .map(properties_preview)
            .unwrap_or_else(|| "No MQTT 5 properties".into());
        self.fields
            .properties_preview
            .update(cx, |state, cx| state.set_value(properties, window, cx));
        self.decode_revision = self.decode_revision.wrapping_add(1);
        let revision = self.decode_revision;
        self.fields
            .preview
            .update(cx, |state, cx| state.set_value("Loading…", window, cx));
        let Some(core) = self.core.clone() else {
            return;
        };
        let format = self.format;
        cx.spawn_in(window, async move |view, cx| {
            let format = if format == Format::Raw {
                Format::Hex
            } else {
                format
            };
            let result = core.decode(id, format).await;
            // UTF-8 is the default inspector view, but MQTT payloads are raw
            // bytes. Fall back to a lossless hexadecimal preview for binary
            // values instead of presenting a generic decoder error.
            let (result, binary_fallback) = if result.is_err() && format == Format::Utf8 {
                (core.decode(id, Format::Hex).await, true)
            } else {
                (result, false)
            };
            let _ = view.update_in(cx, |this, window, cx| {
                if this.decode_revision != revision || this.selected_message != Some(id) {
                    return;
                }
                let text = match result {
                    Ok(preview) => {
                        let content = match preview.content {
                            Content::Text(text) => text,
                            Content::Bytes(bytes) => bytes
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<Vec<_>>()
                                .join(" "),
                        };
                        let content = if binary_fallback {
                            format!("[Binary payload shown as Hex]\n{content}")
                        } else {
                            content
                        };
                        if preview.truncated {
                            format!(
                                "{content}\n\n[Preview truncated; original {} bytes]",
                                preview.total_input_bytes
                            )
                        } else {
                            content
                        }
                    }
                    Err(error) => format!("Unable to load payload: {error}"),
                };
                this.fields
                    .preview
                    .update(cx, |state, cx| state.set_value(text, window, cx));
                cx.notify();
            });
        })
        .detach();
    }
    fn action(
        &mut self,
        future: impl std::future::Future<Output = Result<(), app_core::CoreError>> + 'static,
        success: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |view, cx| {
            let result = future.await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.notice = success.into();
                        this.error = None
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn publish_action(
        &mut self,
        future: impl std::future::Future<Output = Result<(), app_core::CoreError>> + 'static,
        entry: PublishedEntry,
        cx: &mut Context<Self>,
    ) {
        let generation = *self.publish_generation.get(&entry.connection).unwrap_or(&0);
        cx.spawn(async move |view, cx| {
            let result = future.await;
            let _ = view.update(cx, |this, cx| {
                // A delete invalidates pending publishes for that profile.
                if *this.publish_generation.get(&entry.connection).unwrap_or(&0) != generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        // Retain only a small bounded composer history. The
                        // broker may still reject or drop a queued publish.
                        this.published.insert(0, entry);
                        this.published.truncate(MAX_PUBLISH_HISTORY);
                        this.notice = "Publish queued".into();
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn select_connection(&mut self, id: ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_connection = Some(id);
        self.selected_topic = None;
        self.selected_topic_name.clear();
        // The snapshot still contains the previous connection until the next poll.
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.topics.clear();
            snapshot.topics_truncated = false;
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        self.sizes = Rc::new(Vec::new());
        // The composer belongs to the selected broker. Carrying a topic from
        // another profile across this switch makes accidental publish likely.
        self.fields
            .topic
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.fields
            .publish_properties
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.saved_subscriptions.clear();
        self.subscription_search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.reset_selection(window, cx);
        self.refresh_subscriptions(cx);
    }
    fn refresh_subscriptions(&mut self, cx: &mut Context<Self>) {
        self.subscription_revision = self.subscription_revision.wrapping_add(1);
        let revision = self.subscription_revision;
        let (Some(core), Some(id)) = (self.core.clone(), self.selected_connection) else {
            self.saved_subscriptions.clear();
            cx.notify();
            return;
        };
        // A profile switch invalidates an in-flight query. Saved filters are
        // useful even while the broker is disconnected.
        cx.spawn(async move |view, cx| {
            let result = core.subscriptions(id).await;
            let _ = view.update(cx, |this, cx| {
                if this.subscription_revision != revision || this.selected_connection != Some(id) {
                    return;
                }
                match result {
                    Ok(filters) => this.saved_subscriptions = filters,
                    Err(error) => {
                        this.error = Some(format!("Unable to list subscriptions: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn subscription_action(
        &mut self,
        connection: ConnectionId,
        future: impl std::future::Future<Output = Result<(), app_core::CoreError>> + 'static,
        success: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |view, cx| {
            let result = future.await;
            let _ = view.update(cx, |this, cx| {
                if this.selected_connection != Some(connection) {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.notice = success.into();
                        this.error = None;
                        this.refresh_subscriptions(cx);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn select_topic(&mut self, id: TopicId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_topic = Some(id);
        if let Some(name) = self
            .snapshot
            .as_ref()
            .and_then(|s| s.topics.iter().find(|t| t.id == id))
            .map(|t| t.name.clone())
        {
            // A tree search can hide this row while its detail remains selected.
            self.selected_topic_name = name.clone();
            self.fields
                .topic
                .update(cx, |state, cx| state.set_value(name, window, cx));
        }
        self.reset_selection(window, cx);
    }
    fn reset_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected_message = None;
        self.paused = false;
        self.history_loading = false;
        self.history_cursor = None;
        self.history_exhausted = false;
        self.revision = self.revision.wrapping_add(1);
        self.decode_revision = self.decode_revision.wrapping_add(1);
        self.fields
            .preview
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.fields
            .properties_preview
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.table.update(cx, |table, cx| {
            table.delegate_mut().rows.clear();
            table.delegate_mut().topics.clear();
            cx.notify();
        });
        cx.notify();
    }
    fn export(
        &mut self,
        format: app_core::ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(core), Some(connection)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        let topic = self.selected_topic;
        let weak = cx.weak_entity();
        let name = match format {
            app_core::ExportFormat::Csv => "messages.csv",
            app_core::ExportFormat::Jsonl => "messages.jsonl",
        };
        let response = cx.prompt_for_new_path(std::path::Path::new("."), Some(name));
        cx.spawn_in(window, async move |_, cx| {
            let destination = match response.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let _ = weak.update(cx, |this, cx| {
                        this.error = Some(format!("Save dialog failed: {error}"));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let result = core
                .export_messages(connection, topic, destination, format)
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(stats) => {
                        this.notice = format!(
                            "Exported {} messages ({} bytes)",
                            stats.messages, stats.bytes
                        );
                        this.error = None;
                    }
                    Err(error) => this.error = Some(format!("Export failed: {error}")),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn confirm_clear(&mut self, delete_profile: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(core), Some(id)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        let name = self
            .snapshot
            .as_ref()
            .and_then(|s| s.profiles.iter().find(|p| p.id == id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "connection".into());
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let core = core.clone();
            let weak = weak.clone();
            alert
                .title(if delete_profile {
                    format!("Delete {name}?")
                } else {
                    format!("Clear history for {name}?")
                })
                .description(if delete_profile {
                    "The connection profile will be removed."
                } else {
                    "Stored messages for this connection will be removed."
                })
                .confirm()
                .ok_text(if delete_profile {
                    "Delete"
                } else {
                    "Clear history"
                })
                .on_ok(move |_, _, cx| {
                    let core = core.clone();
                    let weak = weak.clone();
                    cx.spawn(async move |cx| {
                        let result = if delete_profile {
                            core.delete_profile(id).await
                        } else {
                            core.clear_history(id).await
                        };
                        let _ = weak.update_in(cx, |this, window, cx| {
                            match result {
                                Ok(()) => {
                                    if delete_profile {
                                        // Invalidate old polls and pending publish callbacks, even
                                        // when the user switched profiles while deletion ran.
                                        this.revision = this.revision.wrapping_add(1);
                                        this.history_loading = false;
                                        this.published.retain(|entry| entry.connection != id);
                                        let generation =
                                            this.publish_generation.entry(id).or_default();
                                        *generation = generation.wrapping_add(1);
                                        if let Some(snapshot) = &mut this.snapshot {
                                            snapshot.profiles.retain(|profile| profile.id != id);
                                        }
                                        if this.edit_id == Some(id) {
                                            this.editing = false;
                                            this.edit_id = None;
                                            this.editor_generation =
                                                this.editor_generation.wrapping_add(1);
                                        }
                                    }
                                    if this.selected_connection == Some(id) {
                                        if delete_profile {
                                            this.selected_connection = None;
                                            this.saved_subscriptions.clear();
                                            this.subscription_revision =
                                                this.subscription_revision.wrapping_add(1);
                                            this.fields.topic.update(cx, |state, cx| {
                                                state.set_value("", window, cx)
                                            });
                                            this.fields
                                                .publish_properties
                                                .update(cx, |state, cx| {
                                                    state.set_value("", window, cx)
                                                });
                                            if let Some(snapshot) = &mut this.snapshot {
                                                snapshot.topics.clear();
                                                snapshot.topics_truncated = false;
                                                snapshot.messages.clear();
                                                snapshot.messages_truncated = false;
                                                snapshot.message_topics.clear();
                                            }
                                            this.sizes = Rc::new(Vec::new());
                                        }
                                        this.selected_topic = None;
                                        this.selected_topic_name.clear();
                                        this.reset_selection(window, cx);
                                    }
                                    this.notice = if delete_profile {
                                        "Connection deleted".into()
                                    } else {
                                        "History cleared".into()
                                    };
                                }
                                Err(error) => this.error = Some(error.to_string()),
                            };
                            cx.notify();
                        });
                    })
                    .detach();
                    true
                })
        });
    }
    fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selected_topic,
        ) else {
            return;
        };
        if self.history_loading || self.history_exhausted {
            return;
        }
        if self.table.read(cx).delegate().rows.len() >= 500 {
            self.notice = "Display limit reached; resume live view to reset".into();
            cx.notify();
            return;
        }
        let cursor = self.history_cursor.clone().or_else(|| {
            self.table
                .read(cx)
                .delegate()
                .rows
                .last()
                .map(|m| app_core::HistoryCursor {
                    received_at: m.received_at,
                    id: m.id,
                })
        });
        let Some(cursor) = cursor else {
            return;
        };
        self.paused = true;
        self.history_loading = true;
        let revision = self.revision;
        let remaining = 500 - self.table.read(cx).delegate().rows.len();
        cx.spawn(async move |view, cx| {
            let result = core
                .history(connection, topic, Some(cursor), remaining.min(200))
                .await;
            let _ = view.update(cx, |this, cx| {
                if revision != this.revision || !this.paused {
                    return;
                }
                this.history_loading = false;
                match result {
                    Ok(page) => {
                        // An absent next cursor marks the final page; it must
                        // not restart from the last displayed row.
                        this.history_exhausted = page.next.is_none();
                        this.history_cursor = page.next;
                        this.table.update(cx, |table, cx| {
                            for message in page.messages {
                                if !table.delegate().rows.iter().any(|old| old.id == message.id) {
                                    table.delegate_mut().rows.push(message);
                                }
                            }
                            cx.notify();
                        });
                        this.notice =
                            "History paused; select Resume live to follow new messages".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        cx.spawn_in(window, async move |view, cx| {
            let result = core.settings().await;
            let _ = view.update_in(cx, |this, window, cx| {
                match result {
                    Ok(settings) => {
                        this.fields.hot_limit.update(cx, |s, cx| {
                            s.set_value(settings.hot_bytes.to_string(), window, cx)
                        });
                        this.fields.archive_limit.update(cx, |s, cx| {
                            s.set_value(settings.archive_bytes.to_string(), window, cx)
                        });
                        this.settings = Some(settings);
                        this.settings_open = true;
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(mut settings) = self.settings.clone() else {
            return;
        };
        let (Ok(hot), Ok(archive)) = (
            self.fields.hot_limit.read(cx).value().parse::<u64>(),
            self.fields.archive_limit.read(cx).value().parse::<u64>(),
        ) else {
            self.error = Some("Enter byte limits as whole numbers".into());
            cx.notify();
            return;
        };
        settings.hot_bytes = hot;
        settings.archive_bytes = archive;
        let Some(core) = self.core.clone() else {
            return;
        };
        cx.spawn(async move |view, cx| {
            let theme = settings.theme;
            let result = core.set_settings(settings).await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(()) => {
                        this.settings_open = false;
                        this.notice = "Settings saved; reconnect sessions to apply changes".into();
                        this.error = None;
                        match theme {
                            app_core::config::ThemeMode::Light => {
                                gpui_kit::component::theme::Theme::change(
                                    gpui_kit::component::theme::ThemeMode::Light,
                                    None,
                                    cx,
                                )
                            }
                            app_core::config::ThemeMode::Dark => {
                                gpui_kit::component::theme::Theme::change(
                                    gpui_kit::component::theme::ThemeMode::Dark,
                                    None,
                                    cx,
                                )
                            }
                            app_core::config::ThemeMode::System => {
                                gpui_kit::component::theme::Theme::sync_system_appearance(None, cx)
                            }
                        }
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.fields.name.read(cx).value().trim().to_owned();
        let host = self.fields.host.read(cx).value().trim().to_owned();
        let client = self.fields.client.read(cx).value().trim().to_owned();
        let user = self.fields.username.read(cx).value().trim().to_owned();
        let password = self.fields.password.read(cx).value().to_string();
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
        let old = self
            .snapshot
            .as_ref()
            .and_then(|s| s.profiles.iter().find(|p| p.id == id));
        let path = |state: &Entity<InputState>| {
            let value = state.read(cx).value().trim().to_owned();
            (!value.is_empty()).then(|| std::path::PathBuf::from(value))
        };
        let tls = || TlsOptions {
            ca_certificate: path(&self.fields.ca),
            client_certificate: path(&self.fields.cert),
            client_key: path(&self.fields.key),
            key_passphrase: old.and_then(|p| match &p.transport {
                Transport::Tls { tls, .. } | Transport::SecureWebSocket { tls, .. } => {
                    tls.key_passphrase.clone()
                }
                _ => None,
            }),
        };
        let transport = match self.transport {
            0 => Transport::Tcp { host, port },
            1 => Transport::Tls {
                host,
                port,
                tls: tls(),
            },
            2 => Transport::WebSocket { url: host },
            _ => Transport::SecureWebSocket {
                url: host,
                tls: tls(),
            },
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
        self.revision = self.revision.wrapping_add(1);
        self.history_loading = false;
        self.history_cursor = None;
        self.history_exhausted = false;
        let revision = self.revision;
        let editor_generation = self.editor_generation;
        let selected_connection = self.selected_connection;
        let edit_id = self.edit_id;
        cx.spawn_in(window, async move |view, cx| {
            let result = core
                .upsert_profile_with_password(profile, (!password.is_empty()).then_some(password))
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => {
                        // A save still persists if the user moves on, but must not
                        // replace a newer selection or close another draft.
                        if this.revision == revision
                            && this.selected_connection == selected_connection
                            && this.editor_generation == editor_generation
                            && this.edit_id == edit_id
                        {
                            this.editing = false;
                            this.select_connection(id, window, cx);
                        }
                        this.error = None;
                        this.notice = "Connection saved".into();
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn edit(&mut self, existing: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_generation = self.editor_generation.wrapping_add(1);
        let profile = if existing {
            self.selected_connection.and_then(|id| {
                self.snapshot
                    .as_ref()?
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
            })
        } else {
            None
        };
        self.edit_id = profile.as_ref().map(|p| p.id);
        let mut ca = String::new();
        let mut cert = String::new();
        let mut key = String::new();
        let mut proxy_host = String::new();
        let mut proxy_port = String::new();
        let mut expiry = String::new();
        let mut will_topic = String::new();
        let mut will_payload = String::new();
        self.will_qos = QoS::AtMostOnce;
        self.will_retain = false;
        let (name, host, port, client, user) = if let Some(p) = profile {
            self.protocol = p.protocol;
            self.clean_start = p.clean_start;
            if let Some(will) = p.will {
                will_topic = will.topic.as_str().to_owned();
                will_payload = will.payload;
                self.will_qos = will.qos;
                self.will_retain = will.retain;
            }
            expiry = p
                .session_expiry_seconds
                .map(|v| v.to_string())
                .unwrap_or_default();
            if let Some(proxy) = p.proxy {
                proxy_host = proxy.host;
                proxy_port = proxy.port.to_string();
                self.proxy_kind = match proxy.kind {
                    ProxyKind::Http => 0,
                    ProxyKind::Https => 1,
                    ProxyKind::Socks5 => 2,
                };
            }
            let mut unpack = |tls: TlsOptions| {
                ca = tls
                    .ca_certificate
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_default();
                cert = tls
                    .client_certificate
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_default();
                key = tls
                    .client_key
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_default();
            };
            let (host, port, transport) = match p.transport {
                Transport::Tcp { host, port } => (host, port.to_string(), 0),
                Transport::Tls { host, port, tls } => {
                    unpack(tls);
                    (host, port.to_string(), 1)
                }
                Transport::WebSocket { url } => (url, "80".into(), 2),
                Transport::SecureWebSocket { url, tls } => {
                    unpack(tls);
                    (url, "443".into(), 3)
                }
            };
            self.transport = transport;
            (
                p.name,
                host,
                port,
                p.client_id,
                p.username.unwrap_or_default(),
            )
        } else {
            self.protocol = ProtocolVersion::V5;
            self.transport = 0;
            self.proxy_kind = 0;
            self.clean_start = true;
            (
                String::new(),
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
        self.editing = true;
        cx.notify();
    }
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let bg = theme.background;
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let surface = theme.sidebar;
        let accent = theme.accent;
        let selected = self.selected_connection;
        let selected_topic = self.selected_topic;
        let profiles = self
            .snapshot
            .as_ref()
            .map(|s| s.profiles.clone())
            .unwrap_or_default();
        let topics = self
            .snapshot
            .as_ref()
            .map(|s| s.topics.clone())
            .unwrap_or_default();
        let connection_state = self
            .snapshot
            .as_ref()
            .and_then(|s| selected.and_then(|id| s.connections.iter().find(|c| c.id == id)))
            .map(|s| format!("{:?}", s.state))
            .unwrap_or_else(|| "Disconnected".into());
        let stats = self
            .snapshot
            .as_ref()
            .map(|s| {
                let (dropped, rejected, oversized, invalid, sub_errors, request_errors, reconnects, received, received_bytes) =
                    s.connections
                        .iter()
                        .fold((0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64, 0u64), |(a, b, c, d, e, f, g, h, i), s| {
                            (
                                a.saturating_add(s.qos0_dropped),
                                b.saturating_add(s.unacknowledged_rejected),
                                c.saturating_add(s.oversized),
                                d.saturating_add(s.invalid_messages),
                                e.saturating_add(s.subscription_errors),
                                f.saturating_add(s.request_errors),
                                g.saturating_add(s.reconnects),
                                h.saturating_add(s.received_messages),
                                i.saturating_add(s.received_bytes),
                            )
                        });
                format!(
                    "Received {} ({} B)  ·  Hot {} B  ·  Archive {} B  ·  Dropped {}  ·  Rejected {}  ·  Oversized {}  ·  Invalid {}  ·  Subscription errors {}  ·  Request errors {}  ·  Reconnects {}  ·  Evicted {}{}{}",
                    received,
                    received_bytes,
                    s.hot_bytes,
                    s.archive_bytes,
                    dropped,
                    rejected,
                    oversized,
                    invalid,
                    sub_errors,
                    request_errors,
                    reconnects,
                    s.evicted_messages,
                    match s.quota_level { app_core::QuotaLevel::Normal => "", app_core::QuotaLevel::Warning => "  ·  Archive quota warning (80%)", app_core::QuotaLevel::Critical => "  ·  ARCHIVE QUOTA CRITICAL (95%)" },
                    if s.degraded {
                        "  ·  Storage degraded"
                    } else {
                        ""
                    }
                )
            })
            .unwrap_or_else(|| "Waiting for application service".into());
        let topics_truncated = self.snapshot.as_ref().is_some_and(|s| s.topics_truncated);
        let messages_truncated = self.snapshot.as_ref().is_some_and(|s| s.messages_truncated);
        let sidebar =
            div()
                .flex()
                .flex_col()
                .w(px(285.))
                .flex_shrink_0()
                .h_full()
                .bg(surface)
                .border_r_1()
                .border_color(border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_4()
                        .pt_4()
                        .pb_2()
                        .child(div().text_xs().text_color(muted).child("CONNECTIONS"))
                        .child(Button::new("new-connection").label("Add").on_click(
                            cx.listener(|this, _, window, cx| this.edit(false, window, cx)),
                        )),
                )
                .children(profiles.into_iter().map(|profile| {
                    let id = profile.id;
                    let active = Some(id) == selected;
                    div()
                        .id(SharedString::from(format!("connection-{}", id.0)))
                        .focusable()
                        .tab_stop(true)
                        .role(Role::Button)
                        .aria_label(profile.name.clone())
                        .mx_3()
                        .px_3()
                        .py_2()
                        .rounded_md()
                        .when(active, |d| d.bg(accent))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_connection(id, window, cx)
                        }))
                        .child(profile.name)
                }))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .px_4()
                        .pt_3()
                        .child(
                            Button::new("edit")
                                .label("Edit")
                                .disabled(selected.is_none())
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.edit(true, window, cx)),
                                ),
                        )
                        .child(
                            Button::new("connect")
                                .label("Connect")
                                .disabled(selected.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let (Some(core), Some(id)) =
                                        (this.core.clone(), this.selected_connection)
                                    {
                                        this.action(
                                            async move { core.connect(id).await },
                                            "Connect requested",
                                            cx,
                                        );
                                    }
                                })),
                        )
                        .child(
                            Button::new("disconnect")
                                .label("Stop")
                                .disabled(selected.is_none())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let (Some(core), Some(id)) =
                                        (this.core.clone(), this.selected_connection)
                                    {
                                        this.action(
                                            async move { core.disconnect(id).await },
                                            "Disconnected",
                                            cx,
                                        );
                                    }
                                })),
                        ),
                )
                .child(
                    div()
                        .px_4()
                        .pt_2()
                        .text_xs()
                        .text_color(muted)
                        .child(connection_state.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .px_4()
                        .pt_2()
                        .child(
                            Button::new("delete-profile")
                                .label("Delete connection")
                                .disabled(selected.is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_clear(true, window, cx)
                                })),
                        )
                        .child(
                            Button::new("clear-history")
                                .label("Clear history")
                                .disabled(selected.is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.confirm_clear(false, window, cx)
                                })),
                        ),
                )
                .into_any_element();
        let tree = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .border_r_1()
            .border_color(border)
            .when(topics_truncated, |d| {
                d.child(
                    div()
                        .px_4()
                        .text_xs()
                        .text_color(muted)
                        .child("Showing first results; refine search"),
                )
            })
            .child(
                div().flex_1().min_h_0().child(
                    v_virtual_list(
                        cx.entity().clone(),
                        "topics",
                        self.sizes.clone(),
                        move |_, range, _, cx| {
                            range
                                .filter_map(|i| topics.get(i))
                                .map(|topic| {
                                    let id = topic.id;
                                    let active = Some(id) == selected_topic;
                                    div()
                                        .id(("topic", id.0))
                                        .focusable()
                                        .tab_stop(true)
                                        .role(Role::Button)
                                        .aria_label(format!(
                                            "{}: {} messages",
                                            if topic.name.is_empty() {
                                                "(empty level)"
                                            } else {
                                                &topic.name
                                            },
                                            topic.count
                                        ))
                                        .h(px(20.))
                                        .w_full()
                                        .pl(px(4. + (topic.depth.min(32) as f32 * 14.)))
                                        .pr_2()
                                        .flex()
                                        .items_center()
                                        .when(active, |d| d.bg(accent))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.select_topic(id, window, cx)
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .min_w_0()
                                                .gap_1()
                                                .when(topic.has_children, |row| {
                                                    let expanded = topic.expanded;
                                                    row.child(
                                                        div()
                                                            .id(("expand-topic", id.0))
                                                            .w(px(12.))
                                                            .cursor_pointer()
                                                            .child(if expanded {
                                                                "▾"
                                                            } else {
                                                                "▸"
                                                            })
                                                            .on_click(cx.listener(
                                                                move |this, event, _, cx| {
                                                                    // The expansion control must not also select the row.
                                                                    cx.stop_propagation();
                                                                    let _ = event;
                                                                    if let (
                                                                        Some(core),
                                                                        Some(connection),
                                                                    ) = (
                                                                        this.core.clone(),
                                                                        this.selected_connection,
                                                                    ) {
                                                                        this.action(
                                                                            async move {
                                                                                core.expand_topic(
                                                                                    connection, id,
                                                                                    !expanded,
                                                                                )
                                                                                .await
                                                                            },
                                                                            "Topic updated",
                                                                            cx,
                                                                        );
                                                                    }
                                                                },
                                                            )),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .truncate()
                                                        .child(if topic.name.is_empty() {
                                                            "(empty level)".to_string()
                                                        } else {
                                                            topic
                                                                .name
                                                                .rsplit('/')
                                                                .next()
                                                                .unwrap_or("")
                                                                .to_string()
                                                        }),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(muted)
                                                .child(format!("  ({} messages)", topic.count)),
                                        )
                                })
                                .collect()
                        },
                    )
                    .track_scroll(&self.list_scroll),
                ),
            )
            .into_any_element();
        let editor = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(border)
            .child(div().font_semibold().child(if self.edit_id.is_some() {
                "Edit connection"
            } else {
                "New connection"
            }))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.name).aria_label("Connection name")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.client).aria_label("Client ID")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().child(
                        Input::new(&self.fields.host).aria_label("Broker host or WebSocket URL"),
                    ))
                    .child(
                        div()
                            .w(px(100.))
                            .child(Input::new(&self.fields.port).aria_label("Port")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.username).aria_label("Username")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.password).aria_label("Password")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.ca).aria_label("CA certificate path")),
                    )
                    .child(
                        div().flex_1().child(
                            Input::new(&self.fields.cert).aria_label("Client certificate path"),
                        ),
                    )
                    .child(
                        div().flex_1().child(
                            Input::new(&self.fields.key).aria_label("Client private key path"),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.proxy_host).aria_label("Proxy host")),
                    )
                    .child(
                        div()
                            .w(px(100.))
                            .child(Input::new(&self.fields.proxy_port).aria_label("Proxy port")),
                    )
                    .child(
                        Button::new("proxy-kind")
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
                    .child(div().flex_1().child(
                        Input::new(&self.fields.expiry).aria_label("Session expiry seconds"),
                    ))
                    .child(
                        Checkbox::new("clean-start")
                            .label("Clean start")
                            .checked(self.clean_start)
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.clean_start = *value;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.will_topic).aria_label("Will topic")),
                    )
                    .child(div().flex_1().child(
                        Input::new(&self.fields.will_payload).aria_label("Will payload text"),
                    ))
                    .child(
                        Button::new("will-qos")
                            .label(format!("Will QoS: {:?}", self.will_qos))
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
                        Checkbox::new("will-retain")
                            .label("Will retain")
                            .checked(self.will_retain)
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.will_retain = *value;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        Button::new("protocol")
                            .label(format!("Protocol: {:?}", self.protocol))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.protocol = if this.protocol == ProtocolVersion::V5 {
                                    ProtocolVersion::V311
                                } else {
                                    ProtocolVersion::V5
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("transport")
                            .label(match self.transport {
                                0 => "Transport: TCP",
                                1 => "Transport: TLS",
                                2 => "Transport: WebSocket",
                                _ => "Transport: Secure WebSocket",
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.transport = (this.transport + 1) % 4;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("save")
                            .label("Save connection")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(Button::new("cancel").label("Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.editing = false;
                            this.editor_generation = this.editor_generation.wrapping_add(1);
                            cx.notify();
                        },
                    ))),
            )
            .into_any_element();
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
        let subscription_controls = div()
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
            .into_any_element();
        let commands = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .pb_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.fields.topic).aria_label("Publish topic")),
                    ),
            )
            .child(
                div().flex().gap_2().items_center()
                    .child(
                        Button::new("qos")
                            .label(format!("QoS: {:?}", self.qos))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.qos = match this.qos {
                                    QoS::AtMostOnce => QoS::AtLeastOnce,
                                    QoS::AtLeastOnce => QoS::ExactlyOnce,
                                    QoS::ExactlyOnce => QoS::AtMostOnce,
                                };
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("retain")
                            .label("Retain")
                            .checked(self.retain)
                            .on_change(cx.listener(|this, value, _, cx| {
                                this.retain = *value;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("publish")
                            .label("Publish")
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let topic = this.fields.topic.read(cx).value().to_string();
                                let payload = match parse_payload(this.payload_mode, &this.fields.payload.read(cx).value(), 16 * 1024 * 1024) {
                                    Ok(payload) => payload,
                                    Err(error) => { this.error = Some(error.to_string()); cx.notify(); return; }
                                };
                                let properties_text = this.fields.publish_properties.read(cx).value();
                                let properties = match parse_properties(&properties_text) {
                                    Ok(properties) => properties,
                                    Err(error) => { this.error = Some(error); cx.notify(); return; }
                                };
                                let protocol = this.snapshot.as_ref().and_then(|s| this.selected_connection.and_then(|id| s.profiles.iter().find(|p| p.id == id))).map(|p| p.protocol);
                                if properties.is_some() && protocol == Some(ProtocolVersion::V311) {
                                    this.error = Some("MQTT 3.1.1 does not support publish properties; clear the properties field".into());
                                    cx.notify();
                                    return;
                                }
                                match TopicName::new(topic) {
                                    Ok(topic) => {
                                        if let (Some(core), Some(id)) =
                                            (this.core.clone(), this.selected_connection)
                                        {
                                            let qos = this.qos;
                                            let retain = this.retain;
                                            let input = this.fields.payload.read(cx).value().to_string();
                                            let entry = PublishedEntry {
                                                connection: id,
                                                topic: topic.as_str().to_owned(),
                                                bytes: payload.len(),
                                                qos,
                                                retain,
                                                input: (input.len() <= MAX_HISTORY_INPUT_BYTES).then_some(input),
                                                properties: properties_text.to_string(),
                                                mode: this.payload_mode,
                                            };
                                            this.publish_action(
                                                async move {
                                                    core.publish_with_properties(id, topic, payload, qos, retain, properties)
                                                        .await
                                                },
                                                entry,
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
            .child(div().flex().items_center().gap_2().child("Payload format:").children([
                ("payload-utf8", "UTF-8", PayloadInputMode::Utf8), ("payload-hex", "Hex", PayloadInputMode::Hex), ("payload-base64", "Base64", PayloadInputMode::Base64),
            ].into_iter().map(|(id, label, mode)| Button::new(id).label(label).on_click(cx.listener(move |this, _, _, cx| {
                this.payload_mode = mode;
                cx.notify();
            })))))
            .child(div().text_xs().text_color(muted).child(match self.payload_mode {
                PayloadInputMode::Utf8 => "Selected payload format: UTF-8",
                PayloadInputMode::Hex => "Selected payload format: Hex",
                PayloadInputMode::Base64 => "Selected payload format: Base64",
            }))
            .child(
                Textarea::new(&self.fields.payload)
                    .h(px(180.))
                    .aria_label("Publish payload"),
            )
            .child(
                Button::new("publish-properties-toggle")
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
                d.child(div().text_xs().text_color(muted).child("Optional JSON, up to 16 KiB"))
                    .child(Textarea::new(&self.fields.publish_properties).h(px(60.)).aria_label("MQTT 5 publish properties JSON"))
            })
            .child(
                Button::new("subscriptions-toggle")
                    .label(format!("{} Saved subscriptions ({})", if self.subscriptions_open { "▾" } else { "▸" }, self.saved_subscriptions.len()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subscriptions_open = !this.subscriptions_open;
                        cx.notify();
                    })),
            )
            .when(self.subscriptions_open, |d| d.child(subscription_controls))
            .into_any_element();
        let settings =
            div()
                .flex()
                .gap_2()
                .items_center()
                .p_3()
                .border_b_1()
                .border_color(border)
                .child("Hot bytes")
                .child(
                    div()
                        .w(px(140.))
                        .child(Input::new(&self.fields.hot_limit).aria_label("Hot budget bytes")),
                )
                .child("Archive bytes")
                .child(div().w(px(140.)).child(
                    Input::new(&self.fields.archive_limit).aria_label("Archive quota bytes"),
                ))
                .child(
                    Button::new("theme")
                        .label(format!(
                            "Theme: {:?}",
                            self.settings
                                .as_ref()
                                .map(|s| s.theme)
                                .unwrap_or(app_core::config::ThemeMode::System)
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(settings) = &mut this.settings {
                                settings.theme = match settings.theme {
                                    app_core::config::ThemeMode::System => {
                                        app_core::config::ThemeMode::Light
                                    }
                                    app_core::config::ThemeMode::Light => {
                                        app_core::config::ThemeMode::Dark
                                    }
                                    app_core::config::ThemeMode::Dark => {
                                        app_core::config::ThemeMode::System
                                    }
                                };
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("save-settings")
                        .label("Save settings")
                        .on_click(cx.listener(|this, _, _, cx| this.save_settings(cx))),
                )
                .child(
                    Button::new("cancel-settings")
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.settings_open = false;
                            cx.notify();
                        })),
                )
                .into_any_element();
        let formats = [
            ("Raw", Format::Raw),
            ("Text", Format::Utf8),
            ("JSON", Format::Json),
            ("Hex", Format::Hex),
            ("Base64", Format::Base64),
        ];
        let topic_name = self.selected_topic_name.clone();
        let selected_meta = self
            .table
            .read(cx)
            .delegate()
            .rows
            .iter()
            .find(|m| Some(m.id) == self.selected_message)
            .cloned();
        let topic_panel =
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap_2()
                .p_4()
                .border_b_1()
                .border_color(border)
                .child(
                    Button::new("topic-panel")
                        .label(if self.topic_open {
                            "Topic  ▴"
                        } else {
                            "Topic  ▾"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.topic_open = !this.topic_open;
                            cx.notify();
                        })),
                )
                .when(self.topic_open, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .children(topic_name.split('/').map(|part| {
                                div().px_2().py_1().bg(accent).rounded_sm().child(
                                    if part.is_empty() {
                                        "(empty)".to_string()
                                    } else {
                                        part.to_string()
                                    },
                                )
                            }))
                            .when(topic_name.is_empty(), |d| {
                                d.child(div().text_color(muted).child("Select a topic"))
                            })
                            .child(
                                Button::new("copy-topic")
                                    .label("Copy")
                                    .disabled(topic_name.is_empty())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.selected_topic.is_some() {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                this.selected_topic_name.clone(),
                                            ));
                                            this.notice = "Topic copied".into();
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                })
                .into_any_element();
        let value_panel = div()
            .flex()
            .flex_col()
            .w_full()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        Button::new("value-panel")
                            .label(if self.value_open {
                                "Value  ▴"
                            } else {
                                "Value  ▾"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.value_open = !this.value_open;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("copy-preview")
                            .label("Copy")
                            .disabled(self.selected_message.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let value = this.fields.preview.read(cx).value().to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(value));
                                this.notice = "Preview copied".into();
                                cx.notify();
                            })),
                    ),
            )
            .when(self.value_open, |d| {
                d.child(div().flex().gap_1().children(formats.into_iter().map(
                    |(label, format)| {
                        Button::new(label).label(label).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.format = format;
                                if let Some(id) = this.selected_message {
                                    let was_paused = this.paused;
                                    this.select_message(id, window, cx);
                                    // Changing a decoder does not change whether live updates
                                    // follow the latest message.
                                    this.paused = was_paused;
                                } else {
                                    cx.notify();
                                }
                            },
                        ))
                    },
                )))
                .child(
                    div().text_xs().text_color(muted).child(
                        selected_meta
                            .as_ref()
                            .map(|m| {
                                format!(
                                    "QoS: {:?}   {}   {} bytes",
                                    m.qos,
                                    if m.retain { "RETAINED" } else { "" },
                                    m.payload_len
                                )
                            })
                            .unwrap_or_else(|| {
                                "Select a topic to inspect its latest message".into()
                            }),
                    ),
                )
                .child(
                    Textarea::new(&self.fields.preview)
                        .readonly(true)
                        .h(px(75.))
                        .aria_label("Message payload preview"),
                )
                .child(
                    Button::new("value-history")
                        .label(if self.history_open {
                            "▾ History"
                        } else {
                            "▸ History"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.history_open = !this.history_open;
                            cx.notify();
                        })),
                )
                .when(self.history_open, |d| {
                    d.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                Button::new("older")
                                    .label("Load older")
                                    .disabled(selected_topic.is_none() || self.history_exhausted)
                                    .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
                            )
                            .child(
                                Button::new("export-csv")
                                    .label("Export CSV")
                                    .disabled(selected.is_none())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export(app_core::ExportFormat::Csv, window, cx)
                                    })),
                            )
                            .child(
                                Button::new("export-jsonl")
                                    .label("Export JSONL")
                                    .disabled(selected.is_none())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.export(app_core::ExportFormat::Jsonl, window, cx)
                                    })),
                            ),
                    )
                    .when(messages_truncated, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child("Showing recent messages"),
                        )
                    })
                    .when(self.history_exhausted, |d| {
                        d.child(div().text_xs().text_color(muted).child("End of history"))
                    })
                    .child(
                        div().h(px(180.)).border_1().border_color(border).child(
                            DataTable::new(&self.table)
                                .accessibility_label("Messages")
                                .bordered(false),
                        ),
                    )
                    .child(div().text_xs().text_color(muted).child("MQTT 5 properties"))
                    .child(
                        Textarea::new(&self.fields.properties_preview)
                            .readonly(true)
                            .h(px(70.))
                            .aria_label("Message MQTT 5 properties"),
                    )
                })
            })
            .into_any_element();
        let publish_panel = div()
            .flex()
            .flex_col()
            .w_full()
            .gap_2()
            .pt_2()
            .border_b_1()
            .border_color(border)
            .child(
                div().px_4().child(
                    Button::new("publish-panel")
                        .label(if self.publish_open {
                            "Publish  ▴"
                        } else {
                            "Publish  ▾"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.publish_open = !this.publish_open;
                            cx.notify();
                        })),
                ),
            )
            .when(self.publish_open, |d| {
                d.child(commands)
                    .child(
                        div().px_4().pb_2().child(
                            Button::new("publish-history")
                                .label(if self.publish_history_open {
                                    "▾ Publish history"
                                } else {
                                    "▸ Publish history"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.publish_history_open = !this.publish_history_open;
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(self.publish_history_open, |d| {
                        let entries: Vec<_> = self
                            .published
                            .iter()
                            .filter(|entry| Some(entry.connection) == selected)
                            .cloned()
                            .collect();
                        d.child(div().px_4().text_xs().text_color(muted).child(
                            "Queued in this app session; broker acceptance is not confirmed",
                        ))
                        .when(entries.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_4()
                                    .pb_3()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("No publishes queued in this session"),
                            )
                        })
                        .children(entries.into_iter().enumerate().map(|(index, entry)| {
                            let label = format!(
                                "{}  ·  {} B  ·  {:?}{}{}",
                                entry.topic,
                                entry.bytes,
                                entry.qos,
                                if entry.retain { "  ·  retained" } else { "" },
                                if entry.input.is_some() {
                                    "  ·  reuse"
                                } else {
                                    "  ·  payload too large to reuse"
                                }
                            );
                            Button::new(SharedString::from(format!("published-{index}")))
                                .label(label)
                                .disabled(entry.input.is_none())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(input) = &entry.input {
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
                                            this.publish_properties_open = true;
                                        }
                                        this.payload_mode = entry.mode;
                                        this.qos = entry.qos;
                                        this.retain = entry.retain;
                                        cx.notify();
                                    }
                                }))
                        }))
                    })
            })
            .into_any_element();
        let stats_panel = div()
            .flex()
            .flex_col()
            .w_full()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(border)
            .child(
                Button::new("stats-panel")
                    .label(if self.stats_open {
                        "Stats  ▴"
                    } else {
                        "Stats  ▾"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.stats_open = !this.stats_open;
                        cx.notify();
                    })),
            )
            .when(self.stats_open, |d| {
                d.child(div().text_sm().child(stats)).when(
                    self.snapshot
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.degraded),
                    |d| {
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
                    },
                )
            })
            .into_any_element();
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(bg)
            .text_color(fg)
            .child(
                div()
                    .h(px(64.))
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_3()
                    .bg(rgb(0x315b64))
                    .text_color(rgb(0xffffff))
                    .child(Button::new("menu").label("☰").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.drawer_open = !this.drawer_open;
                            cx.notify();
                        },
                    )))
                    .child(div().text_lg().font_semibold().child("MQTT Explorer"))
                    .child(
                        div()
                            .w(px(360.))
                            .child(Input::new(&self.fields.search).aria_label("Topic search")),
                    )
                    .child(Button::new("search").label("Search").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.search = this.fields.search.read(cx).value().to_string();
                            this.revision = this.revision.wrapping_add(1);
                            this.history_loading = false;
                            this.history_cursor = None;
                            this.history_exhausted = false;
                            cx.notify();
                        },
                    )))
                    .child(
                        Button::new("live-toggle")
                            .label(if self.paused { "Resume" } else { "Pause" })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.paused = !this.paused;
                                this.history_loading = false;
                                this.revision = this.revision.wrapping_add(1);
                                this.history_cursor = None;
                                this.history_exhausted = false;
                                if !this.paused {
                                    this.selected_message = None;
                                    this.decode_revision = this.decode_revision.wrapping_add(1);
                                    this.fields
                                        .preview
                                        .update(cx, |state, cx| state.set_value("", window, cx));
                                    this.fields
                                        .properties_preview
                                        .update(cx, |state, cx| state.set_value("", window, cx));
                                }
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(div().text_sm().child(connection_state.clone()))
                    .child(
                        Button::new("toolbar-disconnect")
                            .label("Disconnect")
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let (Some(core), Some(id)) =
                                    (this.core.clone(), this.selected_connection)
                                {
                                    this.action(
                                        async move { core.disconnect(id).await },
                                        "Disconnected",
                                        cx,
                                    );
                                }
                            })),
                    )
                    .child(Button::new("settings").label("Settings").on_click(
                        cx.listener(|this, _, window, cx| this.open_settings(window, cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.drawer_open, |d| d.child(sidebar))
                    .when(self.editing || self.settings_open, |d| {
                        d.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .id("editor-scroll")
                                .overflow_y_scroll()
                                .when(self.editing, |d| d.child(editor))
                                .when(self.settings_open, |d| d.child(settings)),
                        )
                    })
                    .when(!self.editing && !self.settings_open, |d| {
                        d.child(tree).child(
                            div()
                                // Keep the detail column at 40% of the available window;
                                // its controls must not shrink it to their intrinsic width.
                                .w(relative(0.4))
                                .flex_shrink_0()
                                .min_w_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .id("detail-scroll")
                                .overflow_y_scroll()
                                .child(topic_panel)
                                .child(value_panel)
                                .child(publish_panel)
                                .child(stats_panel),
                        )
                    }),
            )
            .child(
                div()
                    .h(px(24.))
                    .px_4()
                    .flex()
                    .items_center()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(self.error.clone().unwrap_or_else(|| {
                        if self.notice.is_empty() {
                            "Ready".into()
                        } else {
                            self.notice.clone()
                        }
                    })),
            )
    }
}

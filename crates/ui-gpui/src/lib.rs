//! Native GPUI presentation over the application facade.
mod accessibility_ui;
mod chart_data;
mod chart_fields;
mod chart_ui;
mod chart_workspace;
mod connection_ui;
mod menu_ui;
mod publish_payload;
mod settings_ui;
mod syntax_ui;
mod topic_viewport;

use app_core::{Content, CoreHandle, Format, Snapshot};
use domain::{
    ConnectionId, ConnectionProfile, MessageId, MessageMeta, ProtocolVersion, ProxyKind,
    ProxyOptions, PublishProperties, QoS, TlsOptions, TopicFilter, TopicId, TopicName, Transport,
    WillConfig,
};
use gpui_kit::assets::IconName;
use gpui_kit::{
    base::{Disableable as _, Scrollbar, ScrollbarMode},
    component::{
        ActiveTheme, Selectable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        table::{Column, DataTable, TableDelegate, TableEvent, TableState},
    },
    prelude::FluentBuilder as _,
    *,
};
use publish_payload::{PayloadInputMode, parse_payload};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

const MAX_PROPERTIES_INPUT: usize = 16 * 1024;
const MAX_PROPERTIES_PREVIEW: usize = 64 * 1024;
const MAX_PUBLISH_HISTORY: usize = 20;
const MAX_HISTORY_INPUT_BYTES: usize = 64 * 1024;

/// Scale design pixels with rem units so zoom applies to controls and hit areas.
pub(crate) fn ui_px(value: f32, cx: &App) -> Pixels {
    px(value * f32::from(cx.theme().font_size) / 16.)
}

fn qos_number(qos: QoS) -> u8 {
    match qos {
        QoS::AtMostOnce => 0,
        QoS::AtLeastOnce => 1,
        QoS::ExactlyOnce => 2,
    }
}
fn display_time(value: std::time::SystemTime, format: app_core::config::TimeFormat) -> String {
    let date: chrono::DateTime<chrono::Utc> = value.into();
    match format {
        app_core::config::TimeFormat::English => date.format("%Y/%m/%d %H:%M:%S UTC").to_string(),
        app_core::config::TimeFormat::ISO8601 => {
            date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        }
        app_core::config::TimeFormat::UtcEpoch => {
            format!("{}.{:03}", date.timestamp(), date.timestamp_subsec_millis())
        }
    }
}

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
    time_format: app_core::config::TimeFormat,
}
impl MessageTable {
    fn text(&self, row: usize, col: usize) -> String {
        let Some(m) = self.rows.get(row) else {
            return String::new();
        };
        match col {
            0 => display_time(m.received_at, self.time_format),
            1 => self
                .topics
                .get(&m.topic_id)
                .cloned()
                .unwrap_or_else(|| "Unknown topic".into()),
            2 => qos_number(m.qos).to_string(),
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
    fn column(&self, col: usize, cx: &App) -> Column {
        let scale = f32::from(cx.theme().font_size) / 16.;
        match col {
            0 => Column::new("time", "Received").width(190. * scale),
            1 => Column::new("topic", "Topic").width(260. * scale),
            2 => Column::new("qos", "QoS").width(120. * scale),
            3 => Column::new("retain", "Retain").width(80. * scale),
            4 => Column::new("length", "Bytes").width(90. * scale),
            _ => Column::new("storage", "Payload").width(130. * scale),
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
    payload: Entity<EditorState>,
    publish_properties: Entity<TextareaState>,
    preview: Entity<EditorState>,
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
    chart_path: Entity<InputState>,
    chart_y_min: Entity<InputState>,
    chart_y_max: Entity<InputState>,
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
            payload: cx.new(|cx| EditorState::new(window, cx).language("json").auto_close(false).folding(false).placeholder("Payload text")),
            publish_properties: cx.new(|cx| TextareaState::new(window, cx).placeholder(
                r#"Optional MQTT 5 JSON, e.g. {"content_type":"application/json","message_expiry_interval":60,"user_properties":[["source","explorer"]]}"#,
            )),
            // Empty payloads are valid MQTT messages, including retained clears.
            preview: cx.new(|cx| EditorState::new(window, cx).language("text").auto_close(false).folding(false).line_number(false)),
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
            chart_path: cx.new(|cx| InputState::new(window, cx).placeholder("JSON path (optional)")),
            chart_y_min: cx.new(|cx| InputState::new(window,cx).placeholder("auto")),
            chart_y_max: cx.new(|cx| InputState::new(window,cx).placeholder("auto")),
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
    editor_page: u8,
    connect_after_save: bool,
    editor_saving: bool,
    connecting_profile: Option<ConnectionId>,
    editor_subscriptions: Vec<domain::Subscription>,
    editor_subscriptions_loaded: bool,
    modal_focus: FocusHandle,
    workspace_focus: FocusHandle,
    tree_focus: FocusHandle,
    tree_collapsed: bool,
    tree_generation: u64,
    tree_request: u64,
    tree_revision: u64,
    tree_expanding: bool,
    tree_window_pending: bool,
    tree_jump: Option<usize>,
    selected_topic_row: Option<app_core::TopicRow>,
    status_focus: FocusHandle,
    settings_focus: FocusHandle,
    settings_previous_focus: Option<FocusHandle>,
    previous_focus: Option<FocusHandle>,
    last_edit_focus: Option<FocusHandle>,
    split_fraction: f32,
    split_dragging: bool,
    import_pending: bool,
    zoom_steps: u8,
    app_menu: Entity<menu_ui::ExplorerMenuBar>,
    chart: Option<chart_data::ChartData>,
    chart_open: bool,
    chart_loading: bool,
    chart_paused: bool,
    chart_revision: u64,
    chart_hover: Option<f32>,
    chart_bounds: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    chart_range: Option<Duration>,
    chart_cleared_at: Option<std::time::SystemTime>,
    chart_last_loaded: std::time::Instant,
    chart_newest: Option<MessageId>,
    chart_path: Option<String>,
    chart_cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    chart_options: chart_ui::ChartOptions,
    chart_settings_open: bool,
    chart_workspace: Entity<chart_workspace::ChartWorkspace>,
    charts_open: bool,
    chart_fields: Vec<(String, f64)>,
    chart_fraction: f32,
    chart_dragging: bool,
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
    storage_settings_open: bool,
    preferences_revision: u64,
    preferences_pending: bool,
    persisted_settings: Option<app_core::config::AppSettings>,
    deleted_connections: HashSet<ConnectionId>,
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
    syntax_preview_revision: u64,
    syntax_preview_format: Format,
    list_scroll: UniformListScrollHandle,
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
                    time_format: app_core::config::TimeFormat::default(),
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
        accessibility_ui::init(cx);
        let workspace_focus = cx.focus_handle();
        workspace_focus.focus(window, cx);
        let chart_workspace = cx.new(|cx| chart_workspace::ChartWorkspace::new(core.clone(), cx));
        let workspace_subscription = cx.subscribe(&chart_workspace, |this, _, event, cx| {
            let chart_workspace::ChartWorkspaceEvent::Changed(charts) = event;
            if let Some(settings) = &mut this.settings {
                settings.saved_charts = charts.clone();
                this.persist_preferences(cx);
            }
        });
        fields.payload.update(cx, syntax_ui::install_highlighter);
        fields.preview.update(cx, syntax_ui::install_highlighter);
        let app_menu = menu_ui::init(cx);
        let subscription_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter saved subscriptions"));
        let search_subscription = cx.subscribe(&subscription_search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let topic_search_subscription =
            cx.subscribe_in(&fields.search, window, |this, state, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. })
                    || (matches!(event, InputEvent::Change)
                        && state.read(cx).value().is_empty()
                        && !this.search.is_empty())
                {
                    this.apply_topic_search(state.read(cx).value().to_string(), window, cx);
                }
            });
        // Menus must target the editor that was focused before the popup.
        let mut subscriptions = vec![
            selection,
            search_subscription,
            topic_search_subscription,
            workspace_subscription,
        ];
        for state in [
            &fields.name,
            &fields.host,
            &fields.port,
            &fields.client,
            &fields.username,
            &fields.password,
            &fields.search,
            &fields.filter,
            &fields.topic,
            &fields.will_topic,
            &fields.will_payload,
            &fields.ca,
            &fields.cert,
            &fields.key,
            &fields.proxy_host,
            &fields.proxy_port,
            &fields.expiry,
            &fields.hot_limit,
            &fields.archive_limit,
            &subscription_search,
        ] {
            subscriptions.push(cx.subscribe(state, |this, state, event, cx| {
                if matches!(event, InputEvent::Focus) {
                    this.last_edit_focus = Some(state.focus_handle(cx));
                    cx.notify();
                }
            }));
        }
        for state in [&fields.publish_properties, &fields.properties_preview] {
            subscriptions.push(cx.subscribe(state, |this, state, event, cx| {
                if matches!(event, InputEvent::Focus) {
                    this.last_edit_focus = Some(state.focus_handle(cx));
                    cx.notify();
                }
            }));
        }
        for state in [&fields.payload, &fields.preview] {
            subscriptions.push(cx.subscribe(state, |this, state, event, cx| {
                if matches!(event, InputEvent::Focus) {
                    this.last_edit_focus = Some(state.focus_handle(cx));
                }
                if matches!(event, InputEvent::Change) {
                    this.sync_syntax(cx);
                }
                cx.notify();
            }));
        }
        // One coalesced poll is in flight at a time. The revision rejects
        // results from an older connection, topic, or search selection.
        if let Some(settings_core) = core.clone() {
            cx.spawn(async move |view, cx| {
                let result = settings_core.settings().await;
                let _ = view.update(cx, |this, cx| {
                    match result {
                        Ok(settings) => {
                            let theme = settings.theme;
                            this.persisted_settings = Some(settings.clone());
                            this.settings = Some(settings);
                            let charts = this
                                .settings
                                .as_ref()
                                .map(|s| s.saved_charts.clone())
                                .unwrap_or_default();
                            this.chart_workspace
                                .update(cx, |workspace, cx| workspace.set_charts(charts, cx));
                            this.charts_open = this
                                .settings
                                .as_ref()
                                .is_some_and(|s| !s.saved_charts.is_empty());
                            this.chart_workspace.update(cx, |workspace, cx| {
                                workspace.set_visible(this.charts_open, cx)
                            });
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
                                    gpui_kit::component::theme::Theme::sync_system_appearance(
                                        None, cx,
                                    )
                                }
                            }
                        }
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
                            view.tree_revision,
                            view.snapshot.as_ref().map_or(0, |s| s.topic_start),
                        )
                    })
                });
                let Ok(Some((core, connection, topic, search, revision, tree_revision, start))) =
                    query
                else {
                    break;
                };
                let result = core.snapshot_at(connection, topic, search, start).await;
                if weak
                    .update_in(cx, |view, window, cx| {
                        if revision != view.revision {
                            return;
                        }
                        match result {
                            Ok(mut snapshot) => {
                                // A poll queued before a click must not restore its older rows.
                                if tree_revision != view.tree_revision
                                    && let Some(current) = &view.snapshot
                                {
                                    snapshot.topics = current.topics.clone();
                                    snapshot.topic_start = current.topic_start;
                                    snapshot.topic_total = current.topic_total;
                                    snapshot.topics_truncated = current.topics_truncated;
                                }
                                view.apply_snapshot(snapshot, window, cx);
                            }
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
            editor_page: 0,
            connect_after_save: false,
            editor_saving: false,
            connecting_profile: None,
            editor_subscriptions: Vec::new(),
            editor_subscriptions_loaded: false,
            modal_focus: cx.focus_handle(),
            workspace_focus,
            tree_focus: cx.focus_handle(),
            tree_collapsed: false,
            tree_generation: 0,
            tree_request: 0,
            tree_revision: 0,
            tree_expanding: false,
            tree_window_pending: false,
            tree_jump: None,
            selected_topic_row: None,
            status_focus: cx.focus_handle(),
            settings_focus: cx.focus_handle(),
            settings_previous_focus: None,
            previous_focus: None,
            last_edit_focus: None,
            split_fraction: 0.6,
            split_dragging: false,
            import_pending: false,
            zoom_steps: 10,
            app_menu,
            chart: None,
            chart_open: false,
            chart_loading: false,
            chart_paused: false,
            chart_revision: 0,
            chart_hover: None,
            chart_bounds: Rc::new(std::cell::Cell::new(None)),
            chart_range: None,
            chart_cleared_at: None,
            chart_last_loaded: std::time::Instant::now(),
            chart_newest: None,
            chart_path: None,
            chart_cancel: Default::default(),
            chart_options: Default::default(),
            chart_settings_open: false,
            chart_workspace,
            charts_open: false,
            chart_fields: Vec::new(),
            chart_fraction: 0.42,
            chart_dragging: false,
            protocol: ProtocolVersion::V5,
            transport: 0,
            proxy_kind: 0,
            clean_start: true,
            settings_open: false,
            drawer_open: false,
            storage_settings_open: false,
            preferences_revision: 0,
            preferences_pending: false,
            persisted_settings: None,
            deleted_connections: HashSet::new(),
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
            payload_mode: PayloadInputMode::Json,
            will_qos: QoS::AtMostOnce,
            will_retain: false,
            format: Format::Utf8,
            search: String::new(),
            revision: 0,
            decode_revision: 0,
            syntax_preview_revision: u64::MAX,
            syntax_preview_format: Format::Raw,
            list_scroll: UniformListScrollHandle::new(),
            table,
            fields,
            _subscriptions: subscriptions,
            _poll: poll,
        }
    }
    fn apply_snapshot(&mut self, snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.connecting_profile
            && let Some(connection) = snapshot.connections.iter().find(|c| c.id == id)
        {
            match connection.state {
                session_manager::State::Connected => {
                    self.connecting_profile = None;
                    self.close_editor(window, cx);
                    self.notice = "Connected".into();
                }
                session_manager::State::Backoff => {
                    self.error = Some("Connection failed; retrying. Choose Cancel to stop.".into());
                }
                _ => {}
            }
        }
        if let Some(row) = snapshot
            .topics
            .iter()
            .find(|row| Some(row.id) == self.selected_topic)
        {
            self.selected_topic_row = Some(row.clone());
        }
        let time_format = self
            .settings
            .as_ref()
            .map(|s| s.time_format)
            .unwrap_or_default();
        if !self.paused {
            self.table.update(cx, |table, cx| {
                table.delegate_mut().time_format = time_format;
                table.delegate_mut().rows = snapshot.messages.clone();
                table.delegate_mut().topics = snapshot.message_topics.clone();
                table.refresh(cx);
                cx.notify();
            });
        }
        let newest = if self.tree_jump.is_none() && self.selected_topic.is_some() && !self.paused {
            snapshot
                .messages
                .first()
                .map(|message| message.id)
                .filter(|id| Some(*id) != self.selected_message)
        } else {
            None
        };
        let chart_newest = snapshot.messages.first().map(|message| message.id);
        self.snapshot = Some(snapshot);
        self.finish_tree_jump(window, cx);
        if let Some(id) = newest {
            self.select_message(id, window, cx);
            self.paused = false;
        }
        if self.chart_open
            && !self.chart_paused
            && !self.chart_loading
            && chart_newest != self.chart_newest
            && self.chart_last_loaded.elapsed() >= Duration::from_secs(2)
        {
            self.refresh_chart(cx);
        }
        cx.notify();
    }
    fn refresh_chart(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selected_topic,
        ) else {
            return;
        };
        if self.chart_loading {
            return;
        }
        self.chart_loading = true;
        self.chart_revision = self.chart_revision.wrapping_add(1);
        let revision = self.chart_revision;
        let path = self.chart_path.clone();
        let newest = self
            .snapshot
            .as_ref()
            .and_then(|s| s.messages.first().map(|message| message.id));
        let previous = self.chart.clone();
        self.chart_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.chart_cancel = Default::default();
        let cancellation = self.chart_cancel.clone();
        self.chart_last_loaded = std::time::Instant::now();
        cx.spawn(async move |view, cx| {
            let result = chart_data::load_chart_cached(
                core,
                connection,
                topic,
                path,
                previous,
                cancellation,
            )
            .await;
            let _ = view.update(cx, |this, cx| {
                if this.chart_revision != revision
                    || this.selected_connection != Some(connection)
                    || this.selected_topic != Some(topic)
                {
                    return;
                }
                this.chart_loading = false;
                match result {
                    Ok(mut chart) => {
                        if let Some(after) = this.chart_cleared_at {
                            chart.points.retain(|point| point.received_at > after);
                        }
                        this.chart = Some(chart);
                        this.chart_newest = newest;
                    }
                    Err(error) => {
                        this.chart_newest = None;
                        this.error = Some(format!("Chart history failed: {error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn sync_syntax(&mut self, cx: &mut Context<Self>) {
        let language = syntax_ui::language_for_publish(
            self.payload_mode,
            self.fields.payload.read(cx).text().len(),
        );
        self.fields.payload.update(cx, |state, cx| {
            if state.language_name() != language {
                state.set_highlighter(language, cx);
            }
        });
        if self.syntax_preview_revision != self.decode_revision
            || self.syntax_preview_format != self.format
        {
            let language =
                syntax_ui::language_for_preview(self.format, &self.fields.preview.read(cx).value());
            self.fields.preview.update(cx, |state, cx| {
                if state.language_name() != language {
                    state.set_highlighter(language, cx);
                }
            });
            self.syntax_preview_revision = self.decode_revision;
            self.syntax_preview_format = self.format;
        }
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
        self.chart_fields.clear();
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
                        let can_chart = !preview.truncated
                            && preview.total_input_bytes <= 4096
                            && matches!(format, Format::Utf8 | Format::Json);
                        let content = match preview.content {
                            Content::Text(text) => text,
                            Content::Bytes(bytes) => bytes
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<Vec<_>>()
                                .join(" "),
                        };
                        if can_chart {
                            this.chart_fields = chart_fields::numeric_fields(&content);
                        }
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
                this.syntax_preview_revision = u64::MAX;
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
    fn publish_composer(&mut self, cx: &mut Context<Self>) {
        if self.import_pending {
            self.notice = "Wait for the payload file to finish loading".into();
            cx.notify();
            return;
        }
        let topic = self.fields.topic.read(cx).value().to_string();
        let input = self.fields.payload.read(cx).value().to_string();
        let payload = match parse_payload(self.payload_mode, &input, 16 * 1024 * 1024) {
            Ok(payload) => payload,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let properties_text = self.fields.publish_properties.read(cx).value().to_string();
        let properties = match parse_properties(&properties_text) {
            Ok(properties) => properties,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let protocol = self
            .snapshot
            .as_ref()
            .and_then(|s| {
                self.selected_connection
                    .and_then(|id| s.profiles.iter().find(|p| p.id == id))
            })
            .map(|p| p.protocol);
        if properties.is_some() && protocol == Some(ProtocolVersion::V311) {
            self.error = Some(
                "MQTT 3.1.1 does not support publish properties; clear the properties field".into(),
            );
            cx.notify();
            return;
        }
        match TopicName::new(topic) {
            Ok(topic) => {
                if let (Some(core), Some(id)) = (self.core.clone(), self.selected_connection) {
                    let qos = self.qos;
                    let retain = self.retain;
                    let entry = PublishedEntry {
                        connection: id,
                        topic: topic.as_str().to_owned(),
                        bytes: payload.len(),
                        qos,
                        retain,
                        input: (input.len() <= MAX_HISTORY_INPUT_BYTES).then_some(input),
                        properties: properties_text,
                        mode: self.payload_mode,
                    };
                    self.publish_action(
                        async move {
                            core.publish_with_properties(
                                id, topic, payload, qos, retain, properties,
                            )
                            .await
                        },
                        entry,
                        cx,
                    );
                }
            }
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
            }
        }
    }
    fn import_publish_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if self.import_pending {
            return;
        }
        let response = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open payload file".into()),
        });
        self.import_pending = true;
        let connection = self.selected_connection;
        let prior = self.fields.payload.read(cx).value();
        let prior_mode = self.payload_mode;
        cx.spawn_in(window, async move |view, cx| {
            let path = match response.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    let _ = view.update(cx, |this, cx| {
                        this.import_pending = false;
                        this.error = Some(format!("Open dialog failed: {error}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let result = if let Some(path) = path {
                Some(core.read_publish_file(path).await)
            } else {
                None
            };
            // Hex doubles binary size; keep byte-to-text conversion
            // off the UI executor as well as the bounded file read itself.
            let result = if let Some(result) = result {
                Some(
                    cx.background_executor()
                        .spawn(async move {
                            result.map(|bytes| match std::str::from_utf8(&bytes) {
                                Ok(text) => (text.to_owned(), PayloadInputMode::Utf8),
                                Err(_) => {
                                    const HEX: &[u8; 16] = b"0123456789abcdef";
                                    let mut text = String::with_capacity(bytes.len() * 2);
                                    for byte in bytes {
                                        text.push(HEX[usize::from(byte >> 4)] as char);
                                        text.push(HEX[usize::from(byte & 15)] as char);
                                    }
                                    (text, PayloadInputMode::Hex)
                                }
                            })
                        })
                        .await,
                )
            } else {
                None
            };
            let _ = view.update_in(cx, |this, window, cx| {
                this.import_pending = false;
                if this.selected_connection != connection
                    || this.fields.payload.read(cx).value() != prior
                    || this.payload_mode != prior_mode
                {
                    this.notice = "File import discarded because the composer changed".into();
                } else if let Some(result) = result {
                    match result {
                        Ok((text, mode)) => {
                            this.fields
                                .payload
                                .update(cx, |state, cx| state.set_value(text, window, cx));
                            this.payload_mode = mode;
                            this.error = None;
                            this.notice = "Payload file loaded".into();
                        }
                        Err(error) => this.error = Some(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn select_connection(&mut self, id: ConnectionId, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_collapsed = false;
        self.reset_topic_viewport();
        self.chart_workspace
            .update(cx, |workspace, cx| workspace.set_connection(Some(id), cx));
        self.selected_connection = Some(id);
        self.selected_topic = None;
        self.selected_topic_name.clear();
        // The snapshot still contains the previous connection until the next poll.
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        self.selected_topic_row = None;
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
    fn pin_chart(&mut self, cx: &mut Context<Self>) {
        use app_core::config::{ChartInterpolation, ChartWidth, SavedChart};
        let (Some(connection), Some(_)) = (self.selected_connection, self.selected_topic) else {
            return;
        };
        let interpolation = match self.chart_options.interpolation {
            chart_ui::Interpolation::Curve => ChartInterpolation::Curve,
            chart_ui::Interpolation::Linear => ChartInterpolation::Linear,
            chart_ui::Interpolation::Basis => ChartInterpolation::Basis,
            chart_ui::Interpolation::StepBefore => ChartInterpolation::StepBefore,
            chart_ui::Interpolation::StepAfter => ChartInterpolation::StepAfter,
        };
        let chart = SavedChart {
            connection_id: connection,
            topic: self.selected_topic_name.clone(),
            path: self.chart_path.clone(),
            interpolation,
            color: self.chart_options.color.map(|c| {
                let c: Rgba = c.into();
                ((c.r * 255.).round() as u32) << 16
                    | ((c.g * 255.).round() as u32) << 8
                    | (c.b * 255.).round() as u32
            }),
            y_min: self.chart_options.y_min,
            y_max: self.chart_options.y_max,
            width: ChartWidth::Auto,
        };
        let added = self
            .chart_workspace
            .update(cx, |workspace, cx| workspace.add_chart(chart, cx));
        if !added {
            self.error = Some("The saved chart limit of 64 has been reached".into());
            cx.notify();
            return;
        }
        self.charts_open = true;
        self.chart_workspace
            .update(cx, |workspace, cx| workspace.set_visible(true, cx));
        cx.notify();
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
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                // Desired filters may already have persisted when the broker
                // request fails. Always read the authoritative saved list.
                this.refresh_subscriptions(cx);
                cx.notify();
            });
        })
        .detach();
    }
    fn select_topic(&mut self, id: TopicId, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_topic == Some(id) {
            return;
        }
        self.chart_path = None;
        self.fields
            .chart_path
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.selected_topic = Some(id);
        self.selected_topic_row = self
            .snapshot
            .as_ref()
            .and_then(|s| s.topics.iter().find(|t| t.id == id))
            .cloned();
        if let Some(row) = &self.selected_topic_row {
            let name = row.name.clone();
            // A tree search can hide this row while its detail remains selected.
            self.selected_topic_name = name.clone();
            self.fields
                .topic
                .update(cx, |state, cx| state.set_value(name, window, cx));
        }
        self.reset_selection(window, cx);
    }
    /// Select a breadcrumb even when its row is outside the currently loaded
    /// tree window. The right pane must remain navigable while the left tree is
    /// virtualized for large brokers.
    fn select_topic_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.topics.iter().find(|row| row.name == path))
            .map(|row| row.id)
        {
            self.select_topic(id, window, cx);
            return;
        }
        let (Some(core), Some(connection)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        let generation = self.tree_generation;
        let selected_path = path.clone();
        cx.spawn_in(window, async move |view, cx| {
            let result = match TopicName::new(path) {
                Ok(topic) => core.topic_id(connection, topic).await,
                Err(_) => Err(app_core::CoreError::NotFound),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                if this.tree_generation != generation {
                    return;
                }
                if let Ok(id) = result {
                    this.select_topic(id, window, cx);
                    // The resolved topic may live outside the current 500-row
                    // window, so select_topic cannot obtain its display name
                    // from the loaded rows. Keep both panes synchronized with
                    // the path the user actually clicked.
                    this.selected_topic_name = selected_path.clone();
                    this.fields.topic.update(cx, |state, cx| {
                        state.set_value(selected_path.clone(), window, cx)
                    });
                }
            });
        })
        .detach();
    }
    fn reset_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chart_fields.clear();
        self.chart_cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.chart_revision = self.chart_revision.wrapping_add(1);
        self.chart_loading = false;
        self.chart = None;
        self.chart_newest = None;
        self.chart_cleared_at = None;
        self.chart_hover = None;
        self.chart_paused = false;
        if self.chart_open {
            self.refresh_chart(cx);
        }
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
                                        this.deleted_connections.insert(id);
                                        if let Some(settings) = &mut this.settings {
                                            settings
                                                .saved_charts
                                                .retain(|chart| chart.connection_id != id);
                                        }
                                        if let Some(settings) = &mut this.persisted_settings {
                                            settings
                                                .saved_charts
                                                .retain(|chart| chart.connection_id != id);
                                        }
                                        let charts = this
                                            .settings
                                            .as_ref()
                                            .map(|s| s.saved_charts.clone())
                                            .unwrap_or_default();
                                        this.chart_workspace.update(cx, |workspace, cx| {
                                            workspace.set_charts(charts, cx)
                                        });
                                        // Queue cleanup after any preference write already in flight.
                                        this.persist_preferences(cx);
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
                                            this.close_editor(window, cx);
                                            this.edit_id = None;
                                        }
                                    }
                                    if this.selected_connection == Some(id) {
                                        if delete_profile {
                                            this.selected_connection = None;
                                            this.chart_workspace.update(cx, |workspace, cx| {
                                                workspace.set_connection(None, cx)
                                            });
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
                                        }
                                        if let Some(snapshot) = &mut this.snapshot {
                                            snapshot.messages.clear();
                                            snapshot.messages_truncated = false;
                                            snapshot.message_topics.clear();
                                        }
                                        this.reset_topic_viewport();
                                        this.selected_topic = None;
                                        this.selected_topic_row = None;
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
    fn confirm_clear_retained(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(core), Some(id), Ok(topic)) = (
            self.core.clone(),
            self.selected_connection,
            TopicName::new(self.selected_topic_name.clone()),
        ) else {
            return;
        };
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let core = core.clone();
            let topic = topic.clone();
            let weak = weak.clone();
            alert.title("Clear retained topic?")
                .description(format!("Send an empty retained message to {} on the selected broker. This clears that topic's retained payload and keeps local history.", topic.as_str()))
                .confirm().ok_text("Clear retained")
                .on_ok(move |_, _, cx| {
                    let core = core.clone();
                    let topic = topic.clone();
                    let _ = weak.update(cx, |this, cx| {
                        this.action(async move { core.publish(id, topic, bytes::Bytes::new(), QoS::AtMostOnce, true).await }, "Retained clear queued", cx);
                    });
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
        // Settings are loaded at startup and updated after each write. Toggling
        // cached state avoids a late read reopening a drawer the user closed.
        self.settings_open = !self.settings_open;
        if self.settings_open {
            self.settings_previous_focus = window.focused(cx);
            cx.on_next_frame(window, |this, window, cx| {
                if this.settings_open {
                    this.settings_focus.focus(window, cx);
                }
            });
        } else if let Some(focus) = self.settings_previous_focus.take() {
            focus.focus(window, cx);
        }
        if self.settings_open
            && let Some(settings) = &self.settings
        {
            self.fields.hot_limit.update(cx, |s, cx| {
                s.set_value(settings.hot_bytes.to_string(), window, cx)
            });
            self.fields.archive_limit.update(cx, |s, cx| {
                s.set_value(settings.archive_bytes.to_string(), window, cx)
            });
        }
        cx.notify();
    }
    fn apply_preference_theme(&self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else {
            return;
        };
        match settings.theme {
            app_core::ThemeMode::Light => gpui_kit::component::theme::Theme::change(
                gpui_kit::component::theme::ThemeMode::Light,
                None,
                cx,
            ),
            app_core::ThemeMode::Dark => gpui_kit::component::theme::Theme::change(
                gpui_kit::component::theme::ThemeMode::Dark,
                None,
                cx,
            ),
            app_core::ThemeMode::System => {
                gpui_kit::component::theme::Theme::sync_system_appearance(None, cx)
            }
        }
    }
    fn persist_preferences(&mut self, cx: &mut Context<Self>) {
        self.preferences_revision = self.preferences_revision.wrapping_add(1);
        self.apply_preference_theme(cx);
        self.flush_preferences(cx);
    }
    fn flush_preferences(&mut self, cx: &mut Context<Self>) {
        // Only one write may be outstanding. Later changes coalesce into the
        // latest desired settings, so an older async task cannot overwrite them.
        if self.preferences_pending {
            return;
        }
        let (Some(core), Some(committed)) = (self.core.clone(), self.settings.clone()) else {
            return;
        };
        self.preferences_pending = true;
        let revision = self.preferences_revision;
        cx.spawn(async move |view, cx| {
            let result = core.set_settings(committed.clone()).await;
            let _ = view.update(cx, |this, cx| {
                this.preferences_pending = false;
                let superseded = this.preferences_revision != revision;
                match result {
                    Ok(()) => {
                        let mut committed = committed;
                        // Profile deletion also removes its saved charts. A write
                        // that completed just before deletion must not restore them
                        // into the UI's rollback baseline.
                        committed.saved_charts.retain(|chart| {
                            !this.deleted_connections.contains(&chart.connection_id)
                        });
                        this.persisted_settings = Some(committed);
                        if !superseded {
                            this.error = None;
                            this.notice = "Preferences saved".into();
                            this.storage_settings_open = false;
                        }
                    }
                    Err(error) => {
                        if !superseded {
                            this.settings = this.persisted_settings.clone();
                            let charts = this
                                .settings
                                .as_ref()
                                .map(|s| s.saved_charts.clone())
                                .unwrap_or_default();
                            this.chart_workspace
                                .update(cx, |workspace, cx| workspace.set_charts(charts, cx));
                            this.apply_preference_theme(cx);
                        }
                        this.error = Some(error.to_string());
                    }
                }
                if superseded {
                    this.flush_preferences(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_settings(&mut self, cx: &mut Context<Self>) {
        if self.preferences_pending {
            return;
        }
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
        if let Err(error) = settings.validate() {
            self.error = Some(error.to_string());
            cx.notify();
            return;
        }
        self.settings = Some(settings);
        self.persist_preferences(cx);
        cx.notify();
    }
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_saving || self.connecting_profile.is_some() {
            return;
        }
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
        if name.is_empty() || host.is_empty() || client.is_empty() {
            self.error = Some("Name, host and client ID are required".into());
            cx.notify();
            return;
        }
        let port = match self.fields.port.read(cx).value().parse::<u16>() {
            _ if self.transport >= 2 => 0,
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
        let editor_generation = self.editor_generation;
        let connect_after_save = std::mem::take(&mut self.connect_after_save);
        // Allocate a draft ID once, including when a later credential or
        // connection step fails, so retries never create duplicate profiles.
        self.edit_id = Some(id);
        self.editor_saving = true;
        self.modal_focus.focus(window, cx);
        let subscriptions = self.editor_subscriptions.clone();
        cx.spawn_in(window, async move |view, cx| {
            let mut result = core
                .upsert_profile_with_password(profile, (!password.is_empty()).then_some(password))
                .await;
            if result.is_ok() {
                result = core.replace_subscriptions(id, subscriptions).await;
            }
            if result.is_ok() && connect_after_save {
                // Reconnect with the saved transport and desired filters even
                // if an older session for this profile is still running.
                result = match core.disconnect(id).await {
                    Err(app_core::CoreError::NotFound) => Ok(()),
                    other => other,
                };
                if result.is_ok() {
                    result = core.connect(id).await;
                }
            }
            let _ = view.update_in(cx, |this, window, cx| {
                if this.editor_generation != editor_generation || this.edit_id != Some(id) {
                    return;
                }
                this.editor_saving = false;
                match result {
                    Ok(()) => {
                        if this.selected_connection != Some(id) {
                            this.select_connection(id, window, cx);
                        }
                        this.refresh_subscriptions(cx);
                        if connect_after_save {
                            // Polls started before the replacement actor was
                            // created may still describe the previous session.
                            this.revision = this.revision.wrapping_add(1);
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
    fn edit(&mut self, existing: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_saving || self.connecting_profile.is_some() {
            return;
        }
        if !self.editing {
            self.previous_focus = window.focused(cx);
            self.modal_focus.focus(window, cx);
        }
        self.editor_page = 0;
        self.drawer_open = false;
        self.connect_after_save = false;
        self.settings_open = false;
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
        self.editor_subscriptions.clear();
        self.editor_subscriptions_loaded = self.edit_id.is_none();
        if let (Some(core), Some(id)) = (self.core.clone(), self.edit_id) {
            let generation = self.editor_generation;
            cx.spawn(async move |view, cx| {
                let result = core.subscriptions(id).await;
                let _ = view.update(cx, |this, cx| {
                    if this.editor_generation != generation || this.edit_id != Some(id) {
                        return;
                    }
                    match result {
                        Ok(filters) => {
                            this.editor_subscriptions = filters;
                            this.editor_subscriptions_loaded = true;
                        }
                        Err(error) => {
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
        self.error = None;
        // Populate the draft first, then move focus after the dialog has joined
        // the rendered focus tree. Focusing before mounting can be discarded.
        cx.on_next_frame(window, |this, window, cx| {
            if this.editing {
                this.fields
                    .name
                    .update(cx, |state, cx| state.focus(window, cx));
            }
        });
        cx.notify();
    }
    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_saving {
            return;
        }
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
        }
        self.editing = false;
        self.editor_page = 0;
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

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_syntax(cx);
        // Theme changes reload typography; retain this window's chosen zoom.
        let expected = 16. * f32::from(self.zoom_steps) / 10.;
        if (f32::from(cx.theme().font_size) - expected).abs() > 0.01 {
            self.change_zoom(self.zoom_steps, window, cx);
        }
        let theme = cx.theme();
        let bg = theme.background;
        let fg = theme.foreground;
        let muted = theme.muted_foreground;
        let border = theme.border;
        let surface = theme.muted;
        let accent = hsla(0.53, 0.18, 0.67, 0.45);
        let quick_preview = self.settings.as_ref().is_some_and(|s| s.quick_preview);
        let show_activity = self.settings.as_ref().is_none_or(|s| s.show_activity);
        let selected = self.selected_connection;
        let qos_view = cx.weak_entity();
        let curve_view = cx.weak_entity();
        let color_view = cx.weak_entity();
        let height_view = cx.weak_entity();
        let encoding_view = cx.weak_entity();
        let selected_topic = self.selected_topic;
        let topics = self
            .snapshot
            .as_ref()
            .map(|s| s.topics.clone())
            .unwrap_or_default();
        let (topic_start, topic_total) = self
            .snapshot
            .as_ref()
            .map_or((0, 0), |s| (s.topic_start, s.topic_total));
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
        let browsing_topics = self.search.is_empty();
        let topics_truncated =
            !browsing_topics && self.snapshot.as_ref().is_some_and(|s| s.topics_truncated);
        let messages_truncated = self.snapshot.as_ref().is_some_and(|s| s.messages_truncated);
        let tree = div()
            .id("topic-tree")
            .role(Role::Tree)
            .aria_label("Topics")
            .aria_description("Use Up and Down to select topics, Right to expand or enter a branch, Left to collapse or select its parent, and Home or End to jump. Tab leaves the tree.")
            .aria_keyshortcuts("Control+L")
            .track_focus(&self.tree_focus)
            .tab_stop(true)
            .on_key_down(cx.listener(|this,event:&KeyDownEvent,window,cx|{
                if !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt && !event.keystroke.modifiers.platform
                    && matches!(event.keystroke.key.as_str(),"up"|"down"|"left"|"right"|"home"|"end"|"enter"|"space") {
                    this.tree_key(event.keystroke.key.as_str(),window,cx);
                    window.prevent_default();cx.stop_propagation();
                }
            }))
            .focus(|style|style.border_1().border_color(accent))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(bg)
            .border_r_1()
            .border_color(border)
            .when_some(
                self.snapshot
                    .as_ref()
                    .and_then(|s| selected.and_then(|id| s.profiles.iter().find(|p| p.id == id)))
                    .map(|p| p.name.clone()),
                |d, name| {
                    d.child(
                        div()
                            .id("broker-tree-root")
                            .role(Role::TreeItem)
                            .aria_label(format!("Connection: {name}"))
                            .aria_expanded(!self.tree_collapsed)
                            .aria_level(1)
                            .cursor_default()
                            .hover(|style|style.bg(surface))
                            .on_click(cx.listener(|this,_,window,cx|{this.tree_focus.focus(window,cx);this.tree_collapsed = !this.tree_collapsed;cx.notify();}))
                            .h(ui_px(20., cx))
                            .flex_shrink_0()
                            .text_size(ui_px(14., cx))
                            .font_weight(if cfg!(target_os = "windows") {
                                FontWeight::BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .child(div().id("broker-expander").cursor_pointer().w(ui_px(12.,cx)).child(if self.tree_collapsed{"▸"}else{"▾"}))
                            .child(name).flex().items_center(),
                    )
                },
            )
            .when(!self.tree_collapsed && topic_total > 0, |tree| tree.child(
                div().relative().flex_1().min_h_0().overflow_hidden().child(
                    uniform_list(
                        "topics",
                        topic_total,
                        {
                        let view = cx.entity().clone();
                        move |range, _, cx| {
                            view.update(cx, |_, cx| {
                            range
                                .map(|i| {
                                    let Some(topic) = i.checked_sub(topic_start).and_then(|i| topics.get(i)) else {
                                        // Preserve geometry during a fast thumb jump. The viewport
                                        // schedules a bounded worker read after this frame.
                                        return div().h(ui_px(20., cx)).into_any_element();
                                    };
                                    let id = topic.id;
                                    let label = if topic.name.is_empty() {
                                        "(empty level)"
                                    } else if browsing_topics {
                                        topic.name.rsplit('/').next().unwrap_or_default()
                                    } else {
                                        &topic.name
                                    };
                                    let has_children=topic.has_children;
                                    let expanded=topic.expanded;
                                    let focus_view=cx.weak_entity();
                                    let expand_view=cx.weak_entity();
                                    let collapse_view=cx.weak_entity();
                                    let active = Some(id) == selected_topic;
                                    let recently_updated = show_activity
                                        && topic.last_received_at.is_some_and(|at| {
                                            at.elapsed().is_ok_and(|elapsed| {
                                                elapsed < Duration::from_millis(600)
                                            })
                                        });
                                    div()
                                        .id(("topic", id.0))
                                        .font_family(if cfg!(target_os = "windows") {
                                            "Segoe UI"
                                        } else {
                                            "DejaVu Sans"
                                        })
                                        .role(Role::TreeItem)
                                        .aria_selected(active)
                                        .aria_level(topic.depth+2)
                                        .when(active,|d|d.aria_active_descendant())
                                        .when(topic.has_children,|d|d.aria_expanded(topic.expanded))
                                        .aria_label(format!(
                                            "{}: {} messages, {} messages in subtree",
                                            if topic.name.is_empty() {
                                                "(empty level)"
                                            } else {
                                                &topic.name
                                            },
                                            topic.count, topic.subtree_messages
                                        ))
                                        .h(ui_px(20., cx))
                                        .w_full()
                                        .pl(ui_px(4. + (topic.depth.min(32) as f32 * 14.), cx))
                                        .pr_2()
                                        .flex()
                                        .items_center()
                                        .when(active, |d| d.bg(accent))
                                        .when(!active && recently_updated, |d| {
                                            d.bg(rgba(0x335c6720))
                                        })
                                        .cursor_default()
                                        .when(!active,|d|d.hover(|style|style.bg(surface)))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.tree_focus.focus(window,cx);
                                            this.select_topic(id, window, cx);
                                            // Desktop MQTT Explorer selects and toggles a branch
                                            // from its entire row, including its inline metadata.
                                            if has_children {this.change_topic_expansion(id,None,cx);}
                                        }))
                                        .on_a11y_action(AccessibleAction::Focus,move|_,window,cx|{
                                            let _=focus_view.update(cx,|this,cx|{this.tree_focus.focus(window,cx);this.select_topic(id,window,cx);});
                                        })
                                        .when(topic.has_children,|d|d
                                            .on_a11y_action(AccessibleAction::Expand,move|_,_,cx|{let _=expand_view.update(cx,|this,cx|this.set_topic_expanded(id,true,cx));})
                                            .on_a11y_action(AccessibleAction::Collapse,move|_,_,cx|{let _=collapse_view.update(cx,|this,cx|this.set_topic_expanded(id,false,cx));}))
                                        .on_hover(cx.listener(move |this, hovered, window, cx| {
                                            if *hovered
                                                && quick_preview
                                                && this.selected_topic != Some(id)
                                            {
                                                this.select_topic(id, window, cx);
                                            }
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .min_w_0()
                                                .gap_1()
                                                .when(topic.has_children, |row| {
                                                    row.child(
                                                        div()
                                                            .id(("expand-topic", id.0))
                                                            .w(ui_px(12., cx))
                                                            .cursor_pointer()
                                                            .child(if expanded {
                                                                "▾"
                                                            } else {
                                                                "▸"
                                                            })
                                                            // Bubble to the same row handler so the
                                                            // triangle and title toggle exactly once.
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(
                                                            if cfg!(target_os = "windows") {
                                                                FontWeight::BOLD
                                                            } else {
                                                                FontWeight::NORMAL
                                                            },
                                                        )
                                                        .truncate()
                                                        .child(label.to_owned()),
                                                ),
                                        )
                                        .when(topic.has_children && !expanded, |d| {
                                            d.child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .child(format!(
                                                        "  ({} {}, {} {})",
                                                        topic.subtopics,
                                                        if topic.subtopics == 1 { "topic" } else { "topics" },
                                                        topic.subtree_messages,
                                                        if topic.subtree_messages == 1 { "message" } else { "messages" },
                                                    )),
                                            )
                                        })
                                        .when_some(topic.preview.clone(), |d, preview| {
                                            d.child(div().min_w_0().truncate().text_size(ui_px(14.,cx)).child(format!(" = {preview}")))
                                        })
                                        .into_any_element()
                                })
                                .collect()
                            })
                        }},
                    )
                    .size_full()
                    .pr(Scrollbar::width())
                    .with_decoration(topic_viewport::TopicViewport(cx.weak_entity()))
                    .track_scroll(&self.list_scroll),
                ).child(Scrollbar::vertical(&self.list_scroll).mode(ScrollbarMode::Always)),
            ))
            .when(!self.tree_collapsed && topics_truncated, |d| {
                d.child(div().flex_shrink_0().px_4().text_xs().text_color(muted)
                    .child(format!("Showing first {topic_total} search matches. Narrow the search to see other matches.")))
            })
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
            .id("publish-composer")
            .role(Role::Group)
            .aria_label("Publish message")
            .aria_description("Control+Enter publishes the current draft. Control+Shift+P focuses the payload editor.")
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform) {
                    window.prevent_default();
                    cx.stop_propagation();
                    this.publish_composer(cx);
                }
            }))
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
                            .child(div().flex().flex_col().child(div().text_xs().text_color(muted).child("Topic")).child(div().border_b_1().border_color(border).child(Input::new(&self.fields.topic).appearance(false).cleanable(true).aria_label("Publish topic")))),
                    ),
            )
            .child(div().flex().items_center().gap_2()
                .children([
                    ("payload-utf8", "raw", PayloadInputMode::Utf8),
                    ("payload-xml", "xml", PayloadInputMode::Xml),
                    ("payload-json", "json", PayloadInputMode::Json),
                ].into_iter().map(|(id,label,mode)| Button::new(id).ghost().accessibility_label(format!("Publish format: {label}")).toggled(self.payload_mode==mode)
                    .tooltip(format!("Publish as {} text",label.to_uppercase()))
                    .w(ui_px(52., cx)).h(ui_px(52., cx))
                    .child(div().flex().flex_col().items_center().gap_2().child(label)
                        .child(div().size(ui_px(18., cx)).rounded_full().border_2().border_color(if self.payload_mode == mode {rgb(0x335c67)} else {rgb(0x888888)})
                            .flex().items_center().justify_center()
                            .when(self.payload_mode == mode, |d| d.child(div().size(ui_px(8., cx)).rounded_full().bg(rgb(0x335c67))))))
                    .on_click(cx.listener(move|this,_,_,cx| { this.payload_mode=mode;cx.notify(); }))))
                .child(div().flex_1())
                .when(self.payload_mode == PayloadInputMode::Json, |d| d.child(
                    Button::new("format-publish-json").ghost().icon(IconName::TextAlignStart)
                        .accessibility_label("Format JSON").tooltip("Format JSON").on_click(cx.listener(|this, _, window, cx| {
                            let value = this.fields.payload.read(cx).value();
                            if value.len() > 1024 * 1024 {
                                this.error = Some("JSON formatting is limited to 1 MiB; publishing keeps the 16 MiB limit".into());
                            } else {
                                match serde_json::from_str::<serde_json::Value>(&value).and_then(|v| serde_json::to_string_pretty(&v)) {
                                    Ok(value) => this.fields.payload.update(cx, |state,cx|state.set_value(value,window,cx)),
                                    Err(error) => this.error = Some(format!("Format error: {error}")),
                                }
                            }
                            cx.notify();
                        }))
                ))
                .child(Button::new("import-payload-file").ghost().icon(IconName::Paperclip)
                    .accessibility_label("Open payload file").tooltip("Open a payload file (up to 16 MiB)")
                    .disabled(self.import_pending)
                    .on_click(cx.listener(|this,_,window,cx|this.import_publish_file(window,cx))))
                .child(div().flex_1())
                .child(Button::new("publish")
                            .bg(rgb(0x335c67)).text_color(rgb(0xffffff)).icon(IconName::Send).label("PUBLISH")
                            .disabled(selected.is_none() || self.import_pending)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.publish_composer(cx);
                            }))))
            .child(div().flex().bg(surface).border_t_1().border_color(border)
                .child(Editor::new(&self.fields.payload).appearance(false).h(ui_px(200., cx)).aria_label("Publish payload")))
            .child(div().flex().items_center().justify_end().gap_3()
                .child(Button::new("binary-encoding").ghost().label(match self.payload_mode { PayloadInputMode::Hex => "Hex ▾", PayloadInputMode::Base64 => "Base64 ▾", _ => "UTF-8 ▾" })
                    .accessibility_label("Publish byte encoding")
                    .dropdown_menu(move |menu, _, _| {
                        [("UTF-8", PayloadInputMode::Utf8), ("Hex", PayloadInputMode::Hex), ("Base64", PayloadInputMode::Base64)]
                            .into_iter().fold(menu, |menu, (label, mode)| { let view=encoding_view.clone(); menu.item(PopupMenuItem::new(label).on_click(move|_,_,cx|{let _=view.update(cx,|this,cx|{this.payload_mode=mode;cx.notify();});})) })
                    }))
                .child(Button::new("qos").ghost().label(format!("QoS  {}  ▾",qos_number(self.qos)))
                    .dropdown_menu(move |menu, _, _| {
                        [("0", QoS::AtMostOnce), ("1", QoS::AtLeastOnce), ("2", QoS::ExactlyOnce)]
                            .into_iter().fold(menu, |menu,(label,qos)| {let view=qos_view.clone();menu.item(PopupMenuItem::new(label).on_click(move|_,_,cx|{let _=view.update(cx,|this,cx|{this.qos=qos;cx.notify();});}))})
                    }))
                .child(Checkbox::new("retain").label("retain").checked(self.retain).on_change(cx.listener(|this,value,_,cx|{this.retain = *value;cx.notify();}))))
            .child(
                Button::new("publish-properties-toggle").toggled(self.publish_properties_open)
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
                    .child(Textarea::new(&self.fields.publish_properties).h(ui_px(60., cx)).aria_label("MQTT 5 publish properties JSON"))
            })
            .child(
                Button::new("subscriptions-toggle").toggled(self.subscriptions_open)
                    .label(format!("{} Saved subscriptions ({})", if self.subscriptions_open { "▾" } else { "▸" }, self.saved_subscriptions.len()))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.subscriptions_open = !this.subscriptions_open;
                        cx.notify();
                    })),
            )
            .when(self.subscriptions_open, |d| d.child(subscription_controls))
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
        let topic_panel = div()
            .id("topic-details")
            .role(Role::Group)
            .aria_label("Selected topic")
            .w_full()
            .flex()
            .flex_col()
            .bg(bg)
            .mb_3()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .h(ui_px(56., cx))
                    .px_6()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(ui_px(15., cx)).child("Topic"))
                    .child(
                        Button::new("copy-topic")
                            .ghost()
                            .icon(IconName::Copy)
                            .accessibility_label("Copy topic")
                            .disabled(topic_name.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.selected_topic_name.clone(),
                                ));
                            })),
                    )
                    .child(
                        Button::new("clear-retained-topic")
                            .ghost()
                            .icon(IconName::Trash)
                            .accessibility_label("Clear retained topic")
                            .tooltip("Clear this topic's retained payload on the broker")
                            .disabled(topic_name.is_empty() || connection_state != "Connected")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_clear_retained(window, cx)
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("topic-panel")
                            .toggled(self.topic_open)
                            .ghost()
                            .icon(if self.topic_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .accessibility_label("Toggle Topic panel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.topic_open = !this.topic_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.topic_open, |d| {
                d.child(
                    div()
                        .min_h(ui_px(52., cx))
                        .px_6()
                        .pb_3()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .when(!topic_name.is_empty(), |d| {
                            d.children(topic_name.split('/').enumerate().map(|(i, part)| {
                                let path = topic_name
                                    .split('/')
                                    .take(i + 1)
                                    .collect::<Vec<_>>()
                                    .join("/");
                                let ancestor = self
                                    .snapshot
                                    .as_ref()
                                    .and_then(|s| s.topics.iter().find(|topic| topic.name == path))
                                    .map(|topic| topic.id);
                                let path_for_click = path.clone();
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .when(i > 0, |d| d.child("/"))
                                    .child(
                                        Button::new(("topic-crumb", i))
                                            .ghost()
                                            .accessibility_label(format!("Select topic: {path}"))
                                            .tooltip(path.clone())
                                            .disabled(false)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(id) = ancestor {
                                                    this.select_topic(id, window, cx);
                                                } else {
                                                    this.select_topic_path(
                                                        path_for_click.clone(),
                                                        window,
                                                        cx,
                                                    );
                                                }
                                            }))
                                            .px_1()
                                            .py_1()
                                            .bg(rgb(0x335c67))
                                            .text_color(rgb(0xffffff))
                                            .rounded_sm()
                                            .text_size(ui_px(14., cx))
                                            .label(if part.is_empty() {
                                                "(empty level)".to_string()
                                            } else {
                                                part.to_string()
                                            }),
                                    )
                            }))
                        }),
                )
            })
            .into_any_element();
        let value_panel = div()
            .id("value-details")
            .role(Role::Group)
            .aria_label("Message value and history")
            .flex()
            .flex_col()
            .w_full()
            .mb_3()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .h(ui_px(56., cx))
                    .px_6()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_size(ui_px(15., cx)).child("Value"))
                    .child(Button::new("toggle-chart").ghost().toggled(self.chart_open).icon(IconName::ChartLine).tooltip("Show or hide numeric chart")
                        .accessibility_label(if self.chart_open {"Hide chart"} else {"Show chart"})
                        .disabled(selected_topic.is_none()).on_click(cx.listener(|this,_,_,cx|{
                            this.chart_cancel.store(true,std::sync::atomic::Ordering::Relaxed);
                            this.chart_revision=this.chart_revision.wrapping_add(1);this.chart_loading=false;
                            this.chart_open = !this.chart_open;if this.chart_open {this.refresh_chart(cx);}cx.notify();
                        })))
                    .when(!self.chart_fields.is_empty(),|d| {
                        let fields=self.chart_fields.clone();
                        let view=cx.weak_entity();
                        d.child(Button::new("chart-numeric-field").ghost().label("Plot ▾")
                            .accessibility_label("Add numeric value to charts")
                            .dropdown_menu(move |menu,_,_|fields.iter().fold(menu,|menu,(path,value)| {
                                let path=path.clone();let view=view.clone();
                                let label=if path.is_empty(){format!("Value: {value}")}else{format!("{path}: {value}")};
                                menu.item(PopupMenuItem::new(label).on_click(move |_,window,cx|{
                                    let _=view.update(cx,|this,cx|{
                                        this.chart_path=(!path.is_empty()).then_some(path.clone());
                                        this.fields.chart_path.update(cx,|state,cx|state.set_value(path.clone(),window,cx));
                                        this.chart_cancel.store(true,std::sync::atomic::Ordering::Relaxed);
                                        this.chart_revision=this.chart_revision.wrapping_add(1);
                                        this.chart_loading=false;
                                        this.chart=None;
                                        this.chart_newest=None;
                                        if this.chart_open && !this.chart_paused {this.refresh_chart(cx);}
                                        this.pin_chart(cx);
                                    });
                                }))
                            })))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("copy-preview")
                            .ghost()
                            .icon(IconName::Copy)
                            .accessibility_label("Copy value")
                            .disabled(self.selected_message.is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.fields.preview.read(cx).value().to_string(),
                                ));
                            })),
                    )
                    .child(
                        Button::new("value-panel").toggled(self.value_open)
                            .ghost()
                            .icon(if self.value_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .accessibility_label("Toggle Value panel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.value_open = !this.value_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.value_open, |d| {
                d.when(self.chart_open, |d| {
                    let display = self
                        .chart
                        .clone()
                        .unwrap_or_default()
                        .filtered(self.chart_range, std::time::SystemTime::now());
                    d.child(
                        div()
                            .px_6()
                            .pb_2()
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
                            }),
                    )
                })
                .when(selected_meta.is_some() || self.history_open, |d| {
                    d.child(
                        div()
                            .px_6()
                            .flex()
                            .items_center()
                            .gap_1()
                            .children(formats.into_iter().map(|(label, format)| {
                                Button::new(label)
                                    .ghost()
                                    .selected(self.format==format)
                                    .toggled(self.format==format)
                                    .accessibility_label(format!("Value format: {label}"))
                                    .label(label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.format = format;
                                        if let Some(id) = this.selected_message {
                                            let paused = this.paused;
                                            this.select_message(id, window, cx);
                                            this.paused = paused;
                                        } else {
                                            cx.notify();
                                        }
                                    }))
                            }))
                            .child(div().flex_1())
                            .when(selected_meta.as_ref().is_some_and(|m| m.retain), |d| {
                                d.child(
                                    div()
                                        .px_1()
                                        .bg(rgb(0xffc107))
                                        .text_color(rgb(0x222222))
                                        .rounded_sm()
                                        .text_xs()
                                        .child("RETAINED"),
                                )
                            }),
                    )
                    .when_some(selected_meta.as_ref(), |d, m| {
                        // Keep the message metadata on the same right-aligned
                        // baseline as MQTT Explorer. This leaves the payload
                        // editor visually quiet and keeps the timestamp readable
                        // in the narrow sidebar.
                        d.child(
                            div()
                                .px_6()
                                .flex()
                                .justify_end()
                                .items_center()
                                .gap_4()
                                .text_xs()
                                .text_color(muted)
                                .child(format!("QoS: {}", qos_number(m.qos)))
                                .child(display_time(
                                    m.received_at,
                                    self.settings
                                        .as_ref()
                                        .map(|s| s.time_format)
                                        .unwrap_or_default(),
                                )),
                        )
                        .when(m.payload_len == 0, |d| {
                            d.child(
                                div()
                                    .px_6()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("Empty payload (0 bytes)"),
                            )
                        })
                    })
                    .child(
                        div().px_4().child(
                            Editor::new(&self.fields.preview)
                                .appearance(false)
                                .readonly(true)
                                // Grow short structured values so line two is
                                // not clipped by the History bar; long values
                                // keep an independently scrollable viewport.
                                .h(ui_px(
                                    (self
                                        .fields
                                        .preview
                                        .read(cx)
                                        .value()
                                        .lines()
                                        .count()
                                        .clamp(1, 8) as f32
                                        * 20.)
                                        + 12.,
                                    cx,
                                ))
                                .aria_label("Message payload preview"),
                        ),
                    )
                    .child(
                        Button::new("value-history").toggled(self.history_open)
                            .ghost()
                            .w_full()
                            .bg(surface)
                            .child(div().w_full().flex().items_center().child(
                                if self.history_open {
                                    "▾ History"
                                } else {
                                    "▸ History"
                                },
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.history_open = !this.history_open;
                                cx.notify();
                            })),
                    )
                })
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
                        div()
                            .h(ui_px(180., cx))
                            .border_1()
                            .border_color(border)
                            .child(
                                DataTable::new(&self.table)
                                    .accessibility_label("Messages")
                                    .bordered(false),
                            ),
                    )
                    .child(div().text_xs().text_color(muted).child("MQTT 5 properties"))
                    .child(
                        Textarea::new(&self.fields.properties_preview)
                            .readonly(true)
                            .h(ui_px(70., cx))
                            .aria_label("Message MQTT 5 properties"),
                    )
                })
            })
            .into_any_element();
        let publish_panel = div()
            .flex()
            .flex_col()
            .w_full()
            .mb_3()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .h(ui_px(56., cx))
                    .px_6()
                    .flex()
                    .items_center()
                    .child(div().text_size(ui_px(15., cx)).child("Publish"))
                    .child(div().flex_1())
                    .child(
                        Button::new("publish-panel")
                            .toggled(self.publish_open)
                            .ghost()
                            .icon(if self.publish_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .accessibility_label("Toggle Publish panel")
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
                                .toggled(self.publish_history_open)
                                .ghost()
                                .w_full()
                                .bg(surface)
                                .child(div().w_full().flex().items_center().child(
                                    if self.publish_history_open {
                                        "▾ History"
                                    } else {
                                        "▸ History"
                                    },
                                ))
                                .accessibility_label("Publish history")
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
            .id("statistics-panel")
            .role(Role::Group)
            .aria_label(format!("Statistics. {stats}"))
            .flex()
            .flex_col()
            .w_full()
            .bg(bg)
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .h(ui_px(56., cx))
                    .px_6()
                    .flex()
                    .items_center()
                    .child(div().text_size(ui_px(15., cx)).child("Stats"))
                    .child(div().flex_1())
                    .child(
                        Button::new("stats-panel")
                            .toggled(self.stats_open)
                            .ghost()
                            .icon(if self.stats_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .accessibility_label("Toggle Stats panel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.stats_open = !this.stats_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.stats_open, |d| {
                d.child(
                    div()
                        .px_6()
                        .pb_5()
                        .text_sm()
                        .when_some(self.selected_topic_row.as_ref(), |d, topic| {
                            d.child(div().child(format!("Messages: #{}", topic.count)))
                                .child(div().child(format!("Subtopics: {}", topic.subtopics)))
                                .child(div().child(format!(
                                    "Messages Subtopics: #{}",
                                    topic.subtree_messages
                                )))
                        })
                        .child(
                            div().mt_3().text_xs().text_color(muted).children(
                                stats
                                    .split("  ·  ")
                                    .map(|line| div().child(line.to_owned())),
                            ),
                        ),
                )
                .when(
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
            .id("explorer-workspace")
            .role(Role::Group)
            .aria_label("MQTT Explorer workspace")
            .track_focus(&self.workspace_focus)
            .on_action(
                cx.listener(|this, _: &accessibility_ui::FocusSearch, window, cx| {
                    if !this.editing && !window.has_active_dialog(cx) {
                        this.fields
                            .search
                            .update(cx, |state, cx| state.focus(window, cx));
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &accessibility_ui::FocusTopics, window, cx| {
                    this.focus_topics(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &accessibility_ui::FocusPublish, window, cx| {
                        if !this.editing && !window.has_active_dialog(cx) {
                            this.publish_open = true;
                            cx.on_next_frame(window,|this,window,cx|{this.fields.payload.update(cx,|state,cx|state.focus(window,cx));});
                        cx.notify();
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &accessibility_ui::FocusNextRegion, window, cx| {
                    this.cycle_region(false, window, cx)
                }),
            )
            .on_action(cx.listener(
                |this, _: &accessibility_ui::FocusPreviousRegion, window, cx| {
                    this.cycle_region(true, window, cx)
                },
            ))
            .on_action(
                cx.listener(|this, _: &accessibility_ui::OpenPreferences, window, cx| {
                    if !this.editing && !window.has_active_dialog(cx) {
                        this.open_settings(window, cx);
                    }
                }),
            )
            .on_action(
                cx.listener(|this, _: &accessibility_ui::OpenConnections, window, cx| {
                        if !this.editing && !window.has_active_dialog(cx) {
                        this.edit(this.selected_connection.is_some(), window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &menu_ui::DefaultSize, window, cx| {
                this.change_zoom(10, window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu_ui::IncreaseSize, window, cx| {
                this.change_zoom(this.zoom_steps.saturating_add(1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &menu_ui::ReduceSize, window, cx| {
                this.change_zoom(this.zoom_steps.saturating_sub(1), window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &menu_ui::AboutApplication, window, cx| {
                    this.show_about(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &menu_ui::DeveloperTools, window, cx| {
                    this.show_dev_tools(window, cx)
                }),
            )
            .on_action(|_: &menu_ui::QuitApplication, _, cx| cx.quit())
            .on_action(cx.listener(|this, _: &menu_ui::OpenMenuBar, window, cx| {
                this.app_menu
                    .update(cx, |menu, cx| menu.toggle_first(window, cx))
            }))
            .on_action(
                cx.listener(|this, _: &menu_ui::OpenApplicationMenu, window, cx| {
                    this.app_menu
                        .update(cx, |menu, cx| menu.open(0, window, cx))
                }),
            )
            .on_action(cx.listener(|this, _: &menu_ui::OpenEditMenu, window, cx| {
                this.app_menu
                    .update(cx, |menu, cx| menu.open(1, window, cx))
            }))
            .on_action(cx.listener(|this, _: &menu_ui::OpenViewMenu, window, cx| {
                this.app_menu
                    .update(cx, |menu, cx| menu.open(2, window, cx))
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.chart_dragging {
                    if !event.dragging() {
                        this.chart_dragging = false;
                        return;
                    }
                    let height = f32::from(window.viewport_size().height);
                    let workspace = (height - f32::from(ui_px(110., cx))).max(1.);
                    this.chart_fraction =
                        ((height - f32::from(ui_px(24., cx)) - f32::from(event.position.y))
                            / workspace)
                            .clamp(0.18, 0.75);
                    cx.notify();
                }
                if this.split_dragging {
                    if !event.dragging() {
                        this.split_dragging = false;
                        return;
                    }
                    let width = f32::from(window.viewport_size().width);
                    let drawer = if this.settings_open {
                        f32::from(ui_px(300., cx))
                    } else {
                        0.
                    };
                    let high = (width - f32::from(ui_px(250., cx))).max(0.);
                    let low = (drawer + f32::from(ui_px(180., cx))).min(high);
                    let x = f32::from(event.position.x).clamp(low, high);
                    this.split_fraction = (x / width).clamp(0.25, 0.8);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.split_dragging = false;
                    this.chart_dragging = false;
                    cx.notify();
                }),
            )
            .font_family(if cfg!(target_os = "windows") {
                "Segoe UI"
            } else {
                "DejaVu Sans"
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.editing
                    && (this.editor_saving || this.connecting_profile.is_some())
                    && event.keystroke.key != "escape"
                {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if event.keystroke.key == "escape"
                    && (this.editing || this.drawer_open || this.settings_open)
                    && !window.has_active_dialog(cx)
                {
                    if this.settings_open {
                        this.open_settings(window, cx);
                    }
                    this.close_editor(window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .relative()
            .bg(bg)
            .text_color(fg)
            .child(self.menu_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(self.settings_open, |root| {
                        root.child(self.settings_drawer(cx))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(
                                div()
                                    .id("toolbar-scroll")
                                    .overflow_x_scroll()
                                    .flex_shrink_0()
                                    .h(ui_px(64., cx))
                                    .px_4()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .bg(rgb(0x335c67))
                                    .text_color(rgb(0xffffff))
                                    .child(
                                        Button::new("menu")
                                            .ghost()
                                            .icon(IconName::Menu)
                                            .accessibility_label("Settings")
                                            .toggled(self.settings_open)
                                            .text_color(rgb(0xffffff))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.open_settings(window, cx)
                                            })),
                                    )
                                    .child(div().text_lg().child("MQTT Explorer"))
                                    .child(
                                        div()
                                            .w(relative(0.30))
                                            .ml_5()
                                            .rounded_sm()
                                            .bg(rgba(0xffffff26))
                                            .child(
                                                Input::new(&self.fields.search)
                                                    .appearance(false)
                                                    .cleanable(true)
                                                    .prefix(IconName::Search)
                                                    .aria_label("Topic search"),
                                            ),
                                    )
                                    .child(
                                        Button::new("search")
                                            .accessibility_label("Apply topic search")
                                            .ghost()
                                            .text_color(rgb(0xffffff))
                                            .label("↵")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.apply_topic_search(this.fields.search.read(cx).value().to_string(), window, cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("live-toggle")
                                            .toggled(self.paused)
                                            .ghost()
                                            .text_color(rgb(0xffffff))
                                            .icon(if self.paused {
                                                IconName::CirclePlay
                                            } else {
                                                IconName::CirclePause
                                            })
                                            .accessibility_label(if self.paused {
                                                "Resume live updates"
                                            } else {
                                                "Pause live updates"
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.paused = !this.paused;
                                                this.history_loading = false;
                                                this.revision = this.revision.wrapping_add(1);
                                                this.history_cursor = None;
                                                this.history_exhausted = false;
                                                if !this.paused {
                                                    this.selected_message = None;
                                                    this.decode_revision =
                                                        this.decode_revision.wrapping_add(1);
                                                    this.fields.preview.update(cx, |state, cx| {
                                                        state.set_value("", window, cx)
                                                    });
                                                    this.fields
                                                        .properties_preview
                                                        .update(cx, |state, cx| {
                                                            state.set_value("", window, cx)
                                                        });
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        Button::new("charts-panel-toggle")
                                            .toggled(self.charts_open)
                                            .ghost()
                                            .icon(IconName::ChartLine)
                                            .text_color(rgb(0xffffff))
                                            .accessibility_label("Toggle charts panel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.charts_open = !this.charts_open;
                                                this.chart_workspace.update(cx, |workspace, cx| {
                                                    workspace.set_visible(this.charts_open, cx)
                                                });
                                                cx.notify();
                                            })),
                                    )
                                    .child(div().text_sm().child(connection_state.clone()))
                                    .child(
                                        Button::new("toolbar-disconnect")
                                            .ghost()
                                            .text_color(rgb(0xffffff))
                                            .label("DISCONNECT")
                                            .disabled(!matches!(connection_state.as_str(),"Connected"|"Connecting"|"Backoff"))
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
                                    .child(
                                        Button::new("connections")
                                            .ghost()
                                            .text_color(rgb(0xffffff))
                                            .label("Connections")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                let existing = this.selected_connection.is_some();
                                                this.edit(existing, window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .h_full()
                                            .flex()
                                            .flex_col()
                                            .id("workspace-scroll")
                                            .child(tree)
                                            .when(self.charts_open, |d| {
                                                d.child(
                                                    div()
                                                        .id("charts-height-divider")
                                                        .focus(|style|style.bg(rgb(0x1976d2)))
                                                        .role(Role::Splitter)
                                                        .aria_label("Chart panel height")
                                                        .aria_description("Up increases chart height. Down decreases it. Home resets the panel height.")
                                                        .aria_numeric_value(f64::from(self.chart_fraction*100.))
                                                        .aria_min_numeric_value(18.)
                                                        .aria_max_numeric_value(75.)
                                                        .focusable().tab_stop(true)
                                                        .on_key_down(cx.listener(|this,event:&KeyDownEvent,window,cx|{
                                                            match event.keystroke.key.as_str(){"up"=>this.chart_fraction=(this.chart_fraction+0.05).min(0.75),"down"=>this.chart_fraction=(this.chart_fraction-0.05).max(0.18),"home"=>this.chart_fraction=0.42,_=>return};window.prevent_default();cx.stop_propagation();cx.notify();
                                                        }))
                                                        .h(ui_px(5., cx))
                                                        .flex_shrink_0()
                                                        .bg(border)
                                                        .cursor_row_resize()
                                                        .on_mouse_down(
                                                            MouseButton::Left,
                                                            cx.listener(|this, _, _, cx| {
                                                                this.chart_dragging = true;
                                                                cx.stop_propagation();
                                                                cx.notify();
                                                            }),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("charts-panel-scroll")
                                                        .overflow_y_scroll()
                                                        .h(relative(self.chart_fraction))
                                                        .min_h(ui_px(160., cx))
                                                        .border_t_1()
                                                        .border_color(border)
                                                        .child(self.chart_workspace.clone()),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .id("workspace-divider")
                                            .focus(|style|style.bg(rgb(0x1976d2)))
                                            .role(Role::Splitter)
                                            .aria_label("Topic and detail pane widths")
                                            .aria_description("Left and Right resize the panes. Home restores the default split.")
                                            .aria_numeric_value(f64::from(self.split_fraction*100.))
                                            .aria_min_numeric_value(25.)
                                            .aria_max_numeric_value(80.)
                                            .focusable().tab_stop(true)
                                            .on_key_down(cx.listener(|this,event:&KeyDownEvent,window,cx|{
                                                match event.keystroke.key.as_str(){"left"=>this.split_fraction=(this.split_fraction-0.05).max(0.25),"right"=>this.split_fraction=(this.split_fraction+0.05).min(0.8),"home"=>this.split_fraction=0.6,_=>return};window.prevent_default();cx.stop_propagation();cx.notify();
                                            }))
                                            .w(ui_px(5., cx))
                                            .h_full()
                                            .flex_shrink_0()
                                            .bg(border)
                                            .cursor_col_resize()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.split_dragging = true;
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w((window.viewport_size().width
                                                * (1. - self.split_fraction))
                                                .max(ui_px(250., cx)))
                                            .bg(surface)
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
                                    ),
                            )
                            .child(
                                div()
                                    .id("application-status")
                                    .track_focus(&self.status_focus)
                                    .tab_stop(true)
                                    .role(if self.error.is_some() {
                                        Role::Alert
                                    } else {
                                        Role::Status
                                    })
                                    .a11y_synthetic_children(|builder| {
                                        builder
                                            .parent_node()
                                            .set_live(gpui_kit::accesskit::Live::Polite);
                                        builder.parent_node().set_live_atomic();
                                    })
                                    .aria_label(self.error.clone().unwrap_or_else(|| {
                                        if self.notice.is_empty() {
                                            "Ready".into()
                                        } else {
                                            self.notice.clone()
                                        }
                                    }))
                                    .h(ui_px(24., cx))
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
                            ),
                    ),
            )
            .when(self.editing || self.drawer_open, |root| {
                root.child(self.connection_modal(window, cx))
            })
    }
}

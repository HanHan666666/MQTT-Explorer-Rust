//! Native GPUI presentation over the application facade.
mod accessibility_ui;
mod button_ui;
mod chart_data;
mod chart_fields;
mod chart_ui;
mod chart_workspace;
mod connection_ui;
mod history_ui;
mod json_entries;
mod list_preview;
mod menu_ui;
pub use menu_ui::{NewWindow, QuitApplication};
mod publish_payload;
mod settings_ui;
mod sidebar_ui;
mod syntax_ui;
mod time_ui;
mod toolbar_ui;
mod topic_viewport;
mod value_chart;
mod value_diff;

use app_core::{CoreHandle, Format, Snapshot};
use domain::{
    ConnectionId, ConnectionProfile, MessageId, MessageMeta, ProtocolVersion, ProxyKind,
    ProxyOptions, PublishProperties, QoS, TlsOptions, TopicFilter, TopicId, TopicName, Transport,
    WillConfig,
};
use gpui_kit::assets::IconName;
use gpui_kit::{
    base::{Disableable as _, Scrollbar, ScrollbarMode},
    component::{
        ActiveTheme, WindowExt as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        input::{Editor, EditorState, Input, InputEvent, InputState, Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    prelude::FluentBuilder as _,
    *,
};
use publish_payload::{PayloadInputMode, parse_payload};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant, SystemTime},
};
use time_ui::display_time;

const MAX_PROPERTIES_INPUT: usize = 16 * 1024;
const MAX_PROPERTIES_PREVIEW: usize = 64 * 1024;
const MAX_PUBLISH_HISTORY: usize = 20;
const MAX_HISTORY_INPUT_BYTES: usize = 64 * 1024;
const OFFLINE_HISTORY: &str = "Offline · Local history";
const HISTORY_CLEAR_IN_PROGRESS: &str = "Clearing local history. Large archives may take a while, and topic browsing may pause until the clear finishes.";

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
#[derive(Clone)]
struct PublishedEntry {
    id: MessageId,
    connection: ConnectionId,
    topic: String,
    bytes: usize,
    qos: QoS,
    retain: bool,
    input: Option<String>,
    properties: String,
    mode: PayloadInputMode,
    outcome: Option<app_core::PublishOutcome>,
}

impl PublishedEntry {
    fn status(&self) -> String {
        use app_core::PublishOutcome;
        match self.outcome {
            None if self.qos == QoS::AtMostOnce => "Queued for sending".into(),
            None => "Waiting for broker acknowledgement".into(),
            Some(PublishOutcome::Sent) => "Sent (QoS 0 has no acknowledgement)".into(),
            Some(PublishOutcome::Acknowledged) => "Broker acknowledged".into(),
            Some(PublishOutcome::NoMatchingSubscribers) => {
                "Broker accepted (no matching subscribers)".into()
            }
            Some(PublishOutcome::BrokerRejected(reason)) => {
                format!("Broker rejected (MQTT 5 code 0x{reason:02X})")
            }
            Some(PublishOutcome::Unconfirmed) => "Publish outcome unknown".into(),
            Some(PublishOutcome::TimedOut) => "Confirmation timed out (outcome unknown)".into(),
        }
    }
}

struct RetainedClear {
    connection: ConnectionId,
    topic: TopicName,
    // Pending has no result. Keep the last result beside the selected topic
    // even when History is paused or another action uses the status bar.
    result: Option<Result<app_core::PublishOutcome, app_core::CoreError>>,
}

impl RetainedClear {
    fn status(&self) -> String {
        use app_core::PublishOutcome;
        match &self.result {
            None => "Clearing retained value… Waiting for broker acknowledgement.".into(),
            Some(Ok(PublishOutcome::Acknowledged | PublishOutcome::NoMatchingSubscribers)) => {
                "Broker acknowledged the retained clear request. Local history was kept.".into()
            }
            Some(Ok(PublishOutcome::BrokerRejected(reason))) => {
                format!("Broker rejected the retained clear request (MQTT 5 code 0x{reason:02X}).")
            }
            Some(Ok(
                PublishOutcome::TimedOut | PublishOutcome::Unconfirmed | PublishOutcome::Sent,
            )) => {
                "Broker acknowledgement was not received. The retained value may still be present."
                    .into()
            }
            Some(Err(error)) => format!("Could not send the retained clear request: {error}."),
        }
    }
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

struct Fields {
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    basepath: Entity<InputState>,
    client: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    search: Entity<InputState>,
    filter: Entity<InputState>,
    editor_filter: Entity<InputState>,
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
}
impl Fields {
    fn new(window: &mut Window, cx: &mut Context<Explorer>) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Connection name")),
            host: cx.new(|cx| InputState::new(window, cx).placeholder("broker.example.com")),
            port: cx.new(|cx| InputState::new(window, cx).default_value("1883")),
            basepath: cx.new(|cx| InputState::new(window, cx).placeholder("ws")),
            client: cx.new(|cx| InputState::new(window, cx).placeholder("Client ID")),
            username: cx.new(|cx| InputState::new(window, cx).placeholder("Username (optional)")),
            password: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Password (optional)")
                    .masked(true)
            }),
            search: cx.new(|cx| InputState::new(window, cx)),
            filter: cx.new(|cx| InputState::new(window, cx).default_value("#")),
            editor_filter: cx.new(|cx| InputState::new(window, cx).placeholder("example/topic")),
            topic: cx.new(|cx| InputState::new(window, cx).placeholder("Publish topic")),
            payload: cx.new(|cx| EditorState::new(window, cx).language("json").auto_close(false).folding(false).placeholder("Payload text")),
            publish_properties: cx.new(|cx| TextareaState::new(window, cx).placeholder(
                r#"Optional MQTT 5 JSON, e.g. {"content_type":"application/json","message_expiry_interval":60,"user_properties":[["source","explorer"]]}"#,
            )),
            // Let long single-line values scroll horizontally rather than
            // wrapping them into the next control's space in the compact pane.
            preview: cx.new(|cx| EditorState::new(window, cx).language("text").auto_close(false).folding(false).line_number(false).soft_wrap(false)),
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
    history_generation: u64,
    clearing_all_history: bool,
    retained_clear: Option<RetainedClear>,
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
    open_connections_on_start: bool,
    edit_id: Option<ConnectionId>,
    original_profile: Option<ConnectionProfile>,
    clear_saved_password: bool,
    original_filters: Vec<domain::Subscription>,
    editor_generation: u64,
    editor_page: u8,
    connect_after_save: bool,
    editor_saving: bool,
    connecting_profile: Option<ConnectionId>,
    disconnecting_profile: Option<ConnectionId>,
    editor_subscriptions: Vec<domain::Subscription>,
    editor_subscriptions_loaded: bool,
    modal_focus: FocusHandle,
    workspace_focus: FocusHandle,
    tree_focus: FocusHandle,
    tree_collapsed: bool,
    topic_press: Option<topic_viewport::TopicPress>,
    tree_generation: u64,
    tree_request: u64,
    tree_revision: u64,
    tree_previews: list_preview::ListPreviews,
    tree_expanding: bool,
    tree_window_pending: bool,
    tree_jump: Option<usize>,
    selected_topic_stats: Option<app_core::TopicStats>,
    topic_selection_revision: u64,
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
    scalar_chart: value_chart::ScalarChart,
    chart_preview: Option<value_chart::FieldPreview>,
    chart_workspace: Entity<chart_workspace::ChartWorkspace>,
    charts_open: bool,
    charts_scroll: ScrollHandle,
    chart_fraction: f32,
    chart_dragging: bool,
    protocol: ProtocolVersion,
    transport: usize,
    validate_certificate: bool,
    editor_subscription_qos: QoS,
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
    diagnostics_open: bool,
    publish_options_open: bool,
    history_open: bool,
    publish_history_open: bool,
    settings: Option<app_core::config::AppSettings>,
    paused: bool,
    topic_head_task: Option<Task<()>>,
    history_loading: bool,
    history_cursor: Option<app_core::HistoryCursor>,
    search: String,
    search_debounce: Option<Task<()>>,
    revision: u64,
    decode_revision: u64,
    preview_lines: usize,
    detail_scroll: ScrollHandle,
    value_comparison: value_diff::ValueComparison,
    list_scroll: UniformListScrollHandle,
    topic_widths: topic_viewport::TopicWidths,
    expansion_timing: Option<Instant>,
    topic_activity: topic_viewport::TopicActivity,
    wheel_motion: Option<topic_viewport::WheelMotion>,
    wheel_frame_pending: bool,
    history: history_ui::HistoryView,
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
        let history = history_ui::HistoryView::new(cx);
        let fields = Fields::new(window, cx);
        struct ShortcutsInstalled;
        impl Global for ShortcutsInstalled {}
        if !cx.has_global::<ShortcutsInstalled>() {
            accessibility_ui::init(cx);
            menu_ui::init(cx);
            cx.set_global(ShortcutsInstalled);
        }
        let workspace_focus = cx.focus_handle();
        workspace_focus.focus(window, cx);
        let chart_workspace = cx.new(|cx| chart_workspace::ChartWorkspace::new(core.clone(), cx));
        let workspace_subscription = cx.subscribe(&chart_workspace, |this, _, event, cx| {
            let chart_workspace::ChartWorkspaceEvent::Changed(charts) = event;
            if this.charts_open
                && !charts
                    .iter()
                    .any(|chart| Some(chart.connection_id) == this.selected_connection)
            {
                this.toggle_charts(cx);
            }
            if let Some(settings) = &mut this.settings {
                settings.saved_charts = charts.clone();
                this.persist_preferences(cx);
            }
        });
        fields.payload.update(cx, syntax_ui::install_highlighter);
        fields.preview.update(cx, syntax_ui::install_highlighter);
        let app_menu = cx.new(|_| menu_ui::ExplorerMenuBar::default());
        let subscription_search =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter saved subscriptions"));
        let search_subscription = cx.subscribe(&subscription_search, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let topic_search_subscription = cx.subscribe_in(
            &fields.search,
            window,
            |this, state, event, window, cx| match event {
                InputEvent::Change => {
                    this.schedule_topic_search(state.read(cx).value().to_string(), window, cx);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.apply_topic_search(state.read(cx).value().to_string(), window, cx);
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
            },
        );
        // Menus must target the editor that was focused before the popup.
        let mut subscriptions = vec![
            search_subscription,
            topic_search_subscription,
            workspace_subscription,
            cx.observe_window_activation(window, |this, window, _| {
                if !window.is_window_active() {
                    this.topic_press = None;
                }
            }),
        ];
        // Use input submit events so Enter on a menu or focused button keeps
        // its own action and cannot also start a broker connection.
        for state in [
            &fields.name,
            &fields.host,
            &fields.port,
            &fields.basepath,
            &fields.username,
            &fields.password,
        ] {
            subscriptions.push(
                cx.subscribe_in(state, window, |this, _, event, window, cx| {
                    if this.editing
                        && this.editor_page == 0
                        && matches!(
                            event,
                            InputEvent::PressEnter {
                                secondary: false,
                                shift: false
                            }
                        )
                    {
                        this.toggle_editor_connection(window, cx);
                    }
                }),
            );
        }
        for state in [&fields.host, &fields.port, &fields.basepath] {
            subscriptions.push(cx.subscribe(state, |this, _, event, cx| {
                if this.editing && matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        for state in [
            &fields.name,
            &fields.host,
            &fields.port,
            &fields.basepath,
            &fields.client,
            &fields.username,
            &fields.password,
            &fields.search,
            &fields.filter,
            &fields.editor_filter,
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
            let is_composer = state == &fields.payload;
            subscriptions.push(cx.subscribe(state, move |this, state, event, cx| {
                if matches!(event, InputEvent::Focus) {
                    this.last_edit_focus = Some(state.focus_handle(cx));
                }
                if is_composer && matches!(event, InputEvent::Change) {
                    this.sync_syntax(cx);
                }
                cx.notify();
            }));
        }
        // One coalesced poll is in flight at a time. The revision rejects
        // results from an older connection, topic, or search selection.
        let poll = cx.spawn_in(window, async move |weak, cx| {
            loop {
                let query = weak.update(cx, |view, _| {
                    view.core.clone().map(|core| {
                        (
                            core,
                            view.selected_connection,
                            view.selected_topic,
                            view.search.clone(),
                            view.revision,
                            view.tree_revision,
                            view.preferences_revision,
                            view.snapshot.as_ref().map_or(0, |s| s.topic_start),
                        )
                    })
                });
                let Ok(Some((
                    core,
                    connection,
                    topic,
                    search,
                    revision,
                    tree_revision,
                    preferences_revision,
                    start,
                ))) = query
                else {
                    break;
                };
                let result = core
                    .workspace_snapshot_at(connection, topic, search, start)
                    .await;
                if weak
                    .update_in(cx, |view, window, cx| {
                        if revision != view.revision {
                            return;
                        }
                        match result {
                            Ok(mut snapshot) => {
                                // A poll queued before a click must not restore its older rows.
                                if snapshot.history_generation == view.history_generation
                                    && tree_revision != view.tree_revision
                                    && let Some(current) = &view.snapshot
                                {
                                    snapshot.topics = current.topics.clone();
                                    snapshot.topic_start = current.topic_start;
                                    snapshot.topic_total = current.topic_total;
                                    snapshot.topics_truncated = current.topics_truncated;
                                    snapshot.searching_values = current.searching_values;
                                }
                                view.apply_snapshot(snapshot, preferences_revision, window, cx);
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
                // Load the first set of profiles immediately so the startup
                // dialog does not wait for the regular refresh cadence.
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
            }
        });
        Self {
            open_connections_on_start: core.is_some(),
            core,
            error,
            notice: String::new(),
            snapshot: None,
            history_generation: 0,
            clearing_all_history: false,
            retained_clear: None,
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
            original_profile: None,
            clear_saved_password: false,
            original_filters: Vec::new(),
            editor_generation: 0,
            editor_page: 0,
            connect_after_save: false,
            editor_saving: false,
            connecting_profile: None,
            disconnecting_profile: None,
            editor_subscriptions: Vec::new(),
            editor_subscriptions_loaded: false,
            modal_focus: cx.focus_handle(),
            workspace_focus,
            tree_focus: cx.focus_handle(),
            tree_collapsed: false,
            topic_press: None,
            tree_generation: 0,
            tree_request: 0,
            tree_revision: 0,
            tree_previews: Default::default(),
            tree_expanding: false,
            tree_window_pending: false,
            tree_jump: None,
            selected_topic_stats: None,
            topic_selection_revision: 0,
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
            scalar_chart: Default::default(),
            chart_preview: None,
            chart_workspace,
            charts_open: false,
            charts_scroll: ScrollHandle::new(),
            chart_fraction: 0.42,
            chart_dragging: false,
            protocol: ProtocolVersion::V5,
            transport: 0,
            validate_certificate: true,
            editor_subscription_qos: QoS::AtMostOnce,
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
            diagnostics_open: false,
            publish_options_open: false,
            history_open: false,
            publish_history_open: false,
            settings: None,
            paused: false,
            topic_head_task: None,
            history_loading: false,
            history_cursor: None,
            qos: QoS::AtMostOnce,
            subscription_qos: QoS::AtMostOnce,
            retain: false,
            payload_mode: PayloadInputMode::Json,
            will_qos: QoS::AtMostOnce,
            will_retain: false,
            format: Format::Utf8,
            search: String::new(),
            search_debounce: None,
            revision: 0,
            decode_revision: 0,
            preview_lines: 1,
            detail_scroll: ScrollHandle::new(),
            value_comparison: value_diff::ValueComparison::new(cx),
            list_scroll: UniformListScrollHandle::new(),
            topic_widths: Default::default(),
            expansion_timing: None,
            topic_activity: Default::default(),
            wheel_motion: None,
            wheel_frame_pending: false,
            history,
            fields,
            _subscriptions: subscriptions,
            _poll: poll,
        }
    }
    fn apply_snapshot(
        &mut self,
        mut snapshot: Snapshot,
        preferences_revision: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if snapshot.history_generation != self.history_generation {
            self.accept_history_clear(snapshot.history_generation, window, cx);
            // The request may have used a TopicId from before the clear.
            snapshot.selected_topic_stats = None;
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        if !self.preferences_pending
            && preferences_revision == self.preferences_revision
            && self.persisted_settings.as_ref() != Some(&snapshot.preferences)
        {
            let first = self.settings.is_none();
            if self.settings_open
                && let Some(old) = &self.settings
            {
                for (field, before, after) in [
                    (
                        &self.fields.hot_limit,
                        old.hot_bytes,
                        snapshot.preferences.hot_bytes,
                    ),
                    (
                        &self.fields.archive_limit,
                        old.archive_bytes,
                        snapshot.preferences.archive_bytes,
                    ),
                ] {
                    if before != after {
                        field.update(cx, |s, cx| s.set_value(after.to_string(), window, cx));
                        self.notice = "Storage limits were updated in another window".into();
                    }
                }
            }
            self.accept_preferences((*snapshot.preferences).clone(), cx);
            if first {
                self.restore_chart_panel(cx);
            }
        }
        let stopped_reason = |id| {
            let connection = snapshot.connections.iter().find(|connection| {
                connection.id == id && connection.state == session_manager::State::Stopped
            })?;
            if connection.authentication_rejected {
                Some(
                    "Broker rejected authentication or authorization. Check the credentials and permissions, then choose Connect to retry.",
                )
            } else if connection.persistent_session_unavailable {
                Some(
                    "The MQTT 5 session cannot resume without local state. Choose a different Client ID or enable Clean start to reset the broker session.",
                )
            } else {
                None
            }
        };
        if self.error.is_none() && self.connecting_profile.is_none() {
            self.error = self
                .selected_connection
                .and_then(stopped_reason)
                .map(str::to_owned);
        }
        if let Some(id) = self.connecting_profile {
            if let Some(reason) = stopped_reason(id) {
                self.connecting_profile = None;
                self.error = Some(reason.into());
            } else {
                match snapshot
                    .connections
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.state)
                {
                    Some(session_manager::State::Connected) => {
                        self.connecting_profile = None;
                        self.close_editor(window, cx);
                        self.error = None;
                        self.notice.clear();
                        if self.selected_connection != Some(id) {
                            // This snapshot confirmed the session but still contains the
                            // previous profile's tree and history. Clear them on the switch.
                            self.snapshot = Some(snapshot);
                            self.select_connection(id, window, cx);
                            return;
                        }
                    }
                    Some(session_manager::State::Backoff) => {
                        self.error =
                            Some("Connection failed; retrying. Choose Cancel to stop.".into());
                    }
                    Some(
                        session_manager::State::Connecting | session_manager::State::Backpressure,
                    ) => {}
                    Some(session_manager::State::Stopped) | None => {
                        self.connecting_profile = None;
                        self.error =
                            Some("The connection stopped. Choose Connect to try again.".into());
                    }
                }
            }
        }
        self.selected_topic_stats = snapshot.selected_topic_stats;
        if !self.paused && self.selected_topic.is_some() {
            // A live snapshot that wins the race already has the full page.
            self.topic_head_task = None;
            self.history
                .replace(&snapshot.messages, snapshot.messages_truncated);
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
        self.topic_activity
            .sync(&snapshot.topics, SystemTime::now(), Instant::now());
        self.snapshot = Some(snapshot);
        self.finish_tree_jump(window, cx);
        if let Some(id) = newest {
            self.select_message(id, window, cx);
            self.paused = false;
        }
        self.sync_scalar_chart(cx);
        // Opening on every disconnected snapshot would prevent offline
        // browsing after Escape. The toolbar handles explicit disconnects.
        if self.open_connections_on_start {
            let live = self
                .snapshot
                .as_ref()
                .and_then(|s| {
                    s.connections
                        .iter()
                        .find(|session| session.state != session_manager::State::Stopped)
                })
                .map(|session| session.id);
            if let Some(id) = live {
                self.open_connections_on_start = false;
                self.select_connection(id, window, cx);
            } else {
                self.open_connection_editor(window, cx);
            }
        }
        cx.notify();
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
    }
    fn select_message(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        // Freeze the displayed page while inspecting a message so arrivals do
        // not displace the selected row or move the user's scroll position.
        self.paused = true;
        self.selected_message = Some(id);
        self.decode_revision = self.decode_revision.wrapping_add(1);
        self.chart_preview = None;
        self.load_message_value(id, window, cx);
        cx.notify();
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
        future: impl std::future::Future<Output = Result<app_core::PublishReceipt, app_core::CoreError>>
        + 'static,
        entry: PublishedEntry,
        cx: &mut Context<Self>,
    ) {
        let connection = entry.connection;
        let id = entry.id;
        let generation = *self.publish_generation.get(&connection).unwrap_or(&0);
        cx.spawn(async move |view, cx| {
            let result = future.await;
            let Ok(Some(receipt)) = view.update(cx, |this, cx| {
                // A delete invalidates pending publishes for that profile.
                if *this.publish_generation.get(&connection).unwrap_or(&0) != generation {
                    return None;
                }
                let receipt = match result {
                    Ok(receipt) => {
                        if this.selected_connection == Some(connection) {
                            this.notice = entry.status();
                            this.error = None;
                        }
                        this.published.insert(0, entry);
                        this.published.truncate(MAX_PUBLISH_HISTORY);
                        Some(receipt)
                    }
                    Err(error) => {
                        if this.selected_connection == Some(connection) {
                            this.error = Some(error.to_string());
                        }
                        None
                    }
                };
                cx.notify();
                receipt
            }) else {
                return;
            };

            let outcome = receipt.wait().await;
            let _ = view.update(cx, |this, cx| {
                let Some(index) = this.published.iter().position(|entry| entry.id == id) else {
                    return;
                };
                let entry = &mut this.published[index];
                let update_notice = index == 0
                    && this.selected_connection == Some(connection)
                    && this.notice == entry.status();
                entry.outcome = Some(outcome);
                if update_notice {
                    this.notice = entry.status();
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
                        id: MessageId::new(),
                        connection: id,
                        topic: topic.as_str().to_owned(),
                        bytes: payload.len(),
                        qos,
                        retain,
                        input: (input.len() <= MAX_HISTORY_INPUT_BYTES).then_some(input),
                        properties: properties_text,
                        mode: self.payload_mode,
                        outcome: None,
                    };
                    self.publish_action(
                        async move {
                            core.publish_tracked(id, topic, payload, qos, retain, properties)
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
        let switched_profile = self.selected_connection != Some(id);
        self.selected_connection = Some(id);
        if switched_profile {
            // Action notices from the previous broker do not describe this workspace.
            self.notice.clear();
            self.restore_chart_panel(cx);
        }
        self.selected_topic = None;
        self.selected_topic_name.clear();
        // The snapshot still contains the previous connection until the next poll.
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        self.selected_topic_stats = None;
        self.detail_scroll.set_offset(point(px(0.), px(0.)));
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
        self.topic_selection_revision = self.topic_selection_revision.wrapping_add(1);
        let row = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.topics.iter().find(|row| row.id == id));
        if let Some(row) = row {
            self.select_topic_details(id, row.name.clone(), Some(row.into()), window, cx);
        }
    }

    fn select_topic_details(
        &mut self,
        id: TopicId,
        path: String,
        stats: Option<app_core::TopicStats>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_topic == Some(id) {
            return;
        }
        self.selected_topic = Some(id);
        self.selected_topic_name = path.clone();
        self.selected_topic_stats = stats;
        self.fields
            .topic
            .update(cx, |state, cx| state.set_value(path, window, cx));
        self.reset_selection(window, cx);
        self.load_topic_head(cx, window);
    }
    /// Select a breadcrumb even when its row is outside the currently loaded
    /// tree window. The right pane must remain navigable while the left tree is
    /// virtualized for large brokers.
    fn select_topic_path(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let loaded = self.snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .topics
                .iter()
                .enumerate()
                .find(|(_, row)| row.name == path)
                .map(|(index, row)| (snapshot.topic_start + index, row.id))
        });
        if let Some((index, id)) = loaded {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
            self.select_topic(id, window, cx);
            cx.notify();
            return;
        }
        let (Some(core), Some(connection)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        let generation = self.tree_generation;
        self.topic_selection_revision = self.topic_selection_revision.wrapping_add(1);
        let revision = self.topic_selection_revision;
        cx.spawn_in(window, async move |view, cx| {
            let result = core.topic_node(connection, path.clone()).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.tree_generation != generation || this.topic_selection_revision != revision {
                    return;
                }
                match result {
                    Ok(id) => this.select_topic_details(id, path, None, window, cx),
                    Err(error) => {
                        this.error = Some(format!("Unable to select topic: {error}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    fn reset_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scalar_chart = Default::default();
        self.chart_preview = None;
        self.selected_message = None;
        self.paused = false;
        self.topic_head_task = None;
        self.history_loading = false;
        self.history_cursor = None;
        self.revision = self.revision.wrapping_add(1);
        self.decode_revision = self.decode_revision.wrapping_add(1);
        self.value_comparison.reset();
        self.fields
            .preview
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.fields
            .properties_preview
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.history.clear();
        cx.notify();
    }
    fn accept_history_clear(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation <= self.history_generation {
            return;
        }
        self.history_generation = generation;
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        self.reset_topic_viewport();
        self.selected_topic = None;
        self.selected_topic_stats = None;
        self.selected_topic_name.clear();
        self.reset_selection(window, cx);
        self.chart_workspace
            .update(cx, |charts, cx| charts.invalidate_history(cx));
    }
    fn export(
        &mut self,
        format: app_core::ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selected_topic,
        ) else {
            return;
        };
        // Save the topic and its decode choice together before opening the dialog.
        let compression = self.value_compression();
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
                .export_history(connection, topic, destination, format, compression)
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(stats) => {
                        this.notice = format!(
                            "Exported {} messages ({} bytes)",
                            stats.export.messages, stats.export.bytes
                        );
                        if stats.decode_fallbacks > 0 {
                            this.notice.push_str(&format!(
                                " · {} kept in original form after decode failure",
                                stats.decode_fallbacks
                            ));
                        }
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
        // Saving a draft no longer selects it in the workspace. Delete still
        // targets the saved profile shown in the editor.
        let edited = self
            .original_profile
            .as_ref()
            .filter(|p| Some(p.id) == self.edit_id);
        let target = if delete_profile {
            edited.map(|p| p.id)
        } else {
            self.selected_connection
        };
        let (Some(core), Some(id)) = (self.core.clone(), target) else {
            return;
        };
        let name = edited
            .filter(|p| p.id == id)
            .or_else(|| self.snapshot.as_ref()?.profiles.iter().find(|p| p.id == id))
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
                    "This permanently removes the connection profile, its local message history, saved subscriptions and saved charts."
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
                                            this.restore_chart_panel(cx);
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
                                        this.selected_topic_stats = None;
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
        if self.retained_clear_pending() || self.clearing_all_history {
            return;
        }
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
                .description(format!("Send an empty retained message to {} on the selected broker and wait for acknowledgement. Local history is kept.", topic.as_str()))
                .confirm().ok_text("Clear retained")
                .on_ok(move |_, _, cx| {
                    let core = core.clone();
                    let topic = topic.clone();
                    let _ = weak.update(cx, |this, cx| {
                        if this.retained_clear_pending() || this.clearing_all_history {
                            return;
                        }
                        this.retained_clear = Some(RetainedClear {
                            connection: id,
                            topic: topic.clone(),
                            result: None,
                        });
                        cx.spawn(async move |view, cx| {
                            let result = match core.clear_retained(id, topic).await {
                                Ok(receipt) => Ok(receipt.wait().await),
                                Err(error) => Err(error),
                            };
                            let _ = view.update(cx, |this, cx| {
                                if let Some(clear) = &mut this.retained_clear {
                                    clear.result = Some(result);
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                    });
                    true
                })
        });
    }
    fn retained_clear_pending(&self) -> bool {
        self.retained_clear
            .as_ref()
            .is_some_and(|clear| clear.result.is_none())
    }
    fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selected_topic,
        ) else {
            return;
        };
        if self.history_loading
            || !self.history.more
            || self.history.rows.len() >= history_ui::MAX_HISTORY_ROWS
        {
            return;
        }
        let cursor = self.history_cursor.clone().or_else(|| {
            self.history.rows.last().map(|m| app_core::HistoryCursor {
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
        let remaining = history_ui::MAX_HISTORY_ROWS - self.history.rows.len();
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
                        let more = page.next.is_some();
                        this.history_cursor = page.next;
                        this.history.append(page.messages, more);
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
    fn accept_preferences(&mut self, settings: app_core::AppSettings, cx: &mut Context<Self>) {
        let theme_changed = self.settings.as_ref().map(|s| s.theme) != Some(settings.theme);
        self.chart_workspace.update(cx, |workspace, cx| {
            workspace.set_charts(settings.saved_charts.clone(), cx);
            workspace.set_time_format(settings.time_format, cx);
        });
        self.persisted_settings = Some(settings.clone());
        self.settings = Some(settings);
        if theme_changed {
            self.apply_preference_theme(cx);
        }
    }
    fn flush_preferences(&mut self, cx: &mut Context<Self>) {
        // Only one write may be outstanding. Later changes coalesce into the
        // latest desired settings, so an older async task cannot overwrite them.
        if self.preferences_pending {
            return;
        }
        let (Some(core), Some(edited), Some(base)) = (
            self.core.clone(),
            self.settings.clone(),
            self.persisted_settings.clone(),
        ) else {
            return;
        };
        self.preferences_pending = true;
        let revision = self.preferences_revision;
        cx.spawn(async move |view, cx| {
            let result = core.save_preferences(base, edited.clone()).await;
            let _ = view.update(cx, |this, cx| {
                this.preferences_pending = false;
                let superseded = this.preferences_revision != revision;
                this.preferences_revision = this.preferences_revision.wrapping_add(1);
                match result {
                    Ok(mut committed) => {
                        // Profile deletion also removes its saved charts. A write
                        // that completed just before deletion must not restore them
                        // into the UI's rollback baseline.
                        committed.saved_charts.retain(|chart| {
                            !this.deleted_connections.contains(&chart.connection_id)
                        });
                        if superseded {
                            // Replay only edits made locally during this write on the new baseline.
                            if let Some(next) = this
                                .settings
                                .as_ref()
                                .and_then(|next| committed.merge_preferences(&edited, next))
                            {
                                this.settings = Some(next);
                                this.persisted_settings = Some(committed);
                            } else {
                                this.accept_preferences(committed, cx);
                                this.error =
                                    Some(app_core::CoreError::PreferenceConflict.to_string());
                                cx.notify();
                                return;
                            }
                        } else {
                            this.accept_preferences(committed, cx);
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
                            let time_format = this
                                .settings
                                .as_ref()
                                .map(|s| s.time_format)
                                .unwrap_or_default();
                            this.chart_workspace.update(cx, |workspace, cx| {
                                workspace.set_charts(charts, cx);
                                workspace.set_time_format(time_format, cx);
                            });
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
        let address = if self.transport >= 2 {
            let basepath = self.fields.basepath.read(cx).value();
            connection_ui::websocket_url(&host, port, &basepath, self.transport % 2 == 1)
        } else {
            connection_ui::tcp_host(&host).map(str::to_owned)
        };
        let address = match address {
            Ok(address) => address,
            Err(error) => {
                self.error = Some(error.into());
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
        let inactive_tls = (self.transport.is_multiple_of(2)
            && (tls.ca_certificate.is_some()
                || tls.client_certificate.is_some()
                || tls.client_key.is_some()
                || tls.key_passphrase.is_some()))
        .then(|| tls.clone());
        let transport = match self.transport {
            0 => Transport::Tcp {
                host: address,
                port,
            },
            1 => Transport::Tls {
                host: address,
                port,
                tls,
            },
            2 => Transport::WebSocket { url: address },
            _ => Transport::SecureWebSocket { url: address, tls },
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
                core.connect(id).await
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
    fn open_connection_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn edit(&mut self, id: Option<ConnectionId>, window: &mut Window, cx: &mut Context<Self>) {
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
            let (host, port, transport) = match p.transport {
                Transport::Tcp { host, port } => (host, port.to_string(), 0),
                Transport::Tls { host, port, .. } => (host, port.to_string(), 1),
                Transport::WebSocket { url } => {
                    let (host, port, path) = connection_ui::websocket_fields(url);
                    basepath = path;
                    (host, port, 2)
                }
                Transport::SecureWebSocket { url, .. } => {
                    let (host, port, path) = connection_ui::websocket_fields(url);
                    basepath = path;
                    (host, port, 3)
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
    fn cancel_connection_attempt(&mut self, cx: &mut Context<Self>) {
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
    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor_saving {
            return;
        }
        self.cancel_connection_attempt(cx);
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
        let expansion_timing = self
            .expansion_timing
            .take()
            .map(|reply| (reply.elapsed(), Instant::now()));
        self.sync_syntax(cx);
        sidebar_ui::sync_editor_palette(cx);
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
        let dark = theme.is_dark();
        let accent = hsla(0.53, 0.18, 0.67, 0.45);
        let quick_preview = self.settings.as_ref().is_some_and(|s| s.quick_preview);
        let show_activity =
            !cx.reduce_motion() && self.settings.as_ref().is_none_or(|s| s.show_activity);
        let selected = self.selected_connection;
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
        let widest_topic = (!self.tree_collapsed && !topics.is_empty())
            .then(|| topic_start + self.topic_widths.widest(&topics, window, cx));
        if let Some((schedule, render)) = expansion_timing {
            window.defer(cx, move |_, _| {
                eprintln!(
                    "topic-perf frame schedule_us={} draw_us={}",
                    schedule.as_micros(),
                    render.elapsed().as_micros()
                );
            });
        }
        let connection_state = self.selected_session_state();
        let offline_history = matches!(
            connection_state,
            None | Some(session_manager::State::Stopped)
        );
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
        let tree = div()
            .id("topic-tree")
            .role(Role::Tree)
            .aria_label("Topics")
            .aria_description("Use Up and Down to select topics, Right to expand or enter a branch, Left to collapse or select its parent, and Home or End to jump. Tab leaves the tree.")
            .aria_keyshortcuts("Control+L")
            .track_focus(&self.tree_focus)
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.wheel_motion = None))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_topic_press))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.topic_press = None))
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
                            .aria_label(if offline_history {
                                format!("Connection: {name}. Offline, local history")
                            } else {
                                format!("Connection: {name}")
                            })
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
                            .child(div().min_w_0().truncate().child(name))
                            .when(offline_history, |row| row.child(
                                div()
                                    .ml_2()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .font_weight(FontWeight::NORMAL)
                                    .child(OFFLINE_HISTORY),
                            ))
                            .flex().items_center(),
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
                        move |range, window, cx| {
                            view.update(cx, |this, cx| {
                            let accessible = window.is_a11y_active();
                            let tree_focused = this.tree_focus.is_focused(window);
                            let row_height = ui_px(20., cx);
                            let now = Instant::now();
                            range
                                .map(|i| {
                                    let row = div().h(row_height).on_scroll(cx.listener(Self::topic_wheel));
                                    let Some(topic) = i.checked_sub(topic_start).and_then(|i| topics.get(i)) else {
                                        // Preserve geometry during a fast thumb jump. The viewport
                                        // schedules a bounded worker read after this frame.
                                        return row.into_any_element();
                                    };
                                    let id = topic.id;
                                    let label = topic_viewport::topic_label(&topic.name);
                                    let has_children=topic.has_children;
                                    let expanded=topic.expanded;
                                    let active = Some(id) == selected_topic;
                                    let activity = show_activity.then(|| {
                                        this.topic_activity.color(id, selected_topic, now, dark)
                                    }).flatten();
                                    let preview = this.topic_summary(topic);
                                    let has_metadata = preview.is_some() || (has_children && !expanded);
                                    row
                                        .id(("topic", id.0))
                                        .font_family(topic_viewport::TOPIC_FONT_FAMILY)
                                        .role(Role::TreeItem)
                                        .aria_selected(active)
                                        .aria_level(topic.depth+2)
                                        // Only the focused tree owns the active descendant.
                                        // History has its own list focus, so announcing both
                                        // selected rows in one frame makes GPUI report a
                                        // competing active-descendant warning.
                                        .when(active && tree_focused, |d| {
                                            d.aria_active_descendant()
                                        })
                                        .when(topic.has_children,|d|d.aria_expanded(topic.expanded))
                                        .when(accessible, |row| row.aria_label(format!(
                                            "{}: {} messages, {} messages in subtree",
                                            if topic.name.is_empty() {
                                                "(empty level)"
                                            } else {
                                                &topic.name
                                            },
                                            topic.count, topic.subtree_messages
                                        )))
                                        .w_full()
                                        .pl(topic_viewport::topic_indent(topic.depth, cx))
                                        .pr_2()
                                        .flex()
                                        .items_center()
                                        .when(active, |d| d.bg(accent))
                                        .cursor_default()
                                        .when(!active,|d|d.hover(|style|style.bg(surface)))
                                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                            this.topic_press = Some(topic_viewport::TopicPress::new(id, event.position));
                                        }))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            // A normal row click is handled here. Only a release
                                            // without that click needs the list-level fallback.
                                            this.topic_press = None;
                                            this.activate_topic_row(id, window, cx);
                                        }))
                                        .when(accessible, |row| {
                                            let focus_view=cx.weak_entity();
                                            let expand_view=cx.weak_entity();
                                            let collapse_view=cx.weak_entity();
                                            row.on_a11y_action(AccessibleAction::Focus,move|_,window,cx|{
                                            let _=focus_view.update(cx,|this,cx|{this.tree_focus.focus(window,cx);this.select_topic(id,window,cx);});
                                        })
                                        .when(topic.has_children,|d|d
                                            .on_a11y_action(AccessibleAction::Expand,move|_,_,cx|{let _=expand_view.update(cx,|this,cx|this.set_topic_expanded(id,true,cx));})
                                            .on_a11y_action(AccessibleAction::Collapse,move|_,_,cx|{let _=collapse_view.update(cx,|this,cx|this.set_topic_expanded(id,false,cx));}))
                                        })
                                        .when(quick_preview, |row| row.on_hover(cx.listener(move |this, hovered, window, cx| {
                                            if *hovered
                                                && this.selected_topic != Some(id)
                                            {
                                                this.select_topic(id, window, cx);
                                            }
                                        })))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_shrink_0()
                                                .gap_1()
                                                .h(ui_px(18., cx))
                                                // The title and the metadata segments share a tint
                                                // without filling the row's trailing blank space.
                                                .when_some(activity, |title, tint| {
                                                    title.bg(tint).rounded_tl(px(4.)).rounded_bl(px(4.))
                                                        .when(!has_metadata, |title| title.rounded_tr(px(4.)).rounded_br(px(4.)))
                                                })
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
                                                        .font_weight(topic_viewport::TOPIC_FONT_WEIGHT)
                                                        .whitespace_nowrap()
                                                        .child(label.into_owned()),
                                                ),
                                        )
                                        .child(topic_viewport::topic_row_metadata(
                                            topic, preview, muted, activity, cx,
                                        ))
                                        .into_any_element()
                                })
                                .collect()
                            })
                        }},
                    )
                    .size_full()
                    .pr(Scrollbar::width())
                    .pb(Scrollbar::width())
                    .with_width_from_item(widest_topic)
                    .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                    .with_decoration(topic_viewport::TopicViewport(cx.weak_entity()))
                    .track_scroll(&self.list_scroll),
                ).child(Scrollbar::new(&self.list_scroll).mode(ScrollbarMode::Always)),
            ))
            .when(!self.tree_collapsed && topics_truncated, |d| {
                d.child(div().flex_shrink_0().px_4().text_xs().text_color(muted)
                    .child(format!("Showing the first {} matching topics. Narrow the search to see other matches.", app_core::TOPIC_WINDOW_SIZE)))
            })
            .when(!self.tree_collapsed && !browsing_topics && self.snapshot.as_ref().is_some_and(|snapshot| snapshot.searching_values), |d| {
                d.child(div().flex_shrink_0().px_4().text_xs().text_color(muted).child("Searching latest values…"))
            })
            .into_any_element();
        let detail = self.detail_sidebar(
            (window.viewport_size().width * (1. - self.split_fraction)).max(ui_px(250., cx)),
            connection_state == Some(session_manager::State::Connected),
            stats,
            cx,
        );
        // This is view state, not a one-off notice. Leaving History or resuming
        // live must also clear the pause announcement for assistive technology.
        let status = self
            .error
            .as_deref()
            .unwrap_or_else(|| {
                if self.clearing_all_history {
                    "Clearing local history…"
                } else if self.paused {
                    "Live view paused; use Resume live updates to follow new messages"
                } else if !self.notice.is_empty() {
                    &self.notice
                } else if self.disconnecting_profile == selected && selected.is_some() {
                    "Disconnecting…"
                } else {
                    match connection_state {
                        Some(session_manager::State::Connected) => "Connected",
                        Some(session_manager::State::Connecting) => "Connecting…",
                        Some(session_manager::State::Backoff) => "Reconnecting…",
                        Some(session_manager::State::Backpressure) => "Backpressure",
                        Some(session_manager::State::Stopped) | None if selected.is_some() => {
                            OFFLINE_HISTORY
                        }
                        Some(session_manager::State::Stopped) | None => "Ready",
                    }
                }
            })
            .to_owned();
        let toolbar = self.toolbar(connection_state, window, cx);
        div()
            .id("explorer-workspace")
            .role(Role::Group)
            .aria_label("MQTT Explorer workspace")
            .track_focus(&self.workspace_focus)
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.topic_press = None))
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
                            this.detail_scroll.scroll_to_top_of_item(sidebar_ui::PUBLISH_CARD_INDEX);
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
                    this.open_connection_editor(window, cx);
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
                if this.topic_press.is_some_and(|press| {
                    !event.dragging() || !press.is_near(event.position)
                }) {
                    this.topic_press = None;
                }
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
                            .child(toolbar)
                            .when(self.clearing_all_history, |workspace| {
                                workspace.child(
                                    div()
                                        .id("clear-history-progress")
                                        .role(Role::Status)
                                        .a11y_synthetic_children(|builder| {
                                            builder.parent_node().set_live(gpui_kit::accesskit::Live::Polite);
                                        })
                                        .flex_shrink_0()
                                        .px_4()
                                        .py_2()
                                        .bg(cx.theme().muted)
                                        .border_b_1()
                                        .border_color(border)
                                        .text_sm()
                                        .child(HISTORY_CLEAR_IN_PROGRESS),
                                )
                            })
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
                                                        .h(relative(self.chart_fraction))
                                                        .min_h(ui_px(128., cx))
                                                        .relative()
                                                        .child(div()
                                                            .id("charts-panel-scroll")
                                                            .size_full()
                                                            .overflow_y_scroll()
                                                            .track_scroll(&self.charts_scroll)
                                                            .bg(cx.theme().muted)
                                                            .child(self.chart_workspace.clone()))
                                                        .child(Scrollbar::vertical(&self.charts_scroll)
                                                            .mode(ScrollbarMode::Always)),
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
                                    .child(detail),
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
                                    .aria_label(status.clone())
                                    .h(ui_px(24., cx))
                                    .px_4()
                                    .flex()
                                    .items_center()
                                    .border_t_1()
                                    .border_color(border)
                                    .text_xs()
                                    .text_color(muted)
                                    .child(status),
                            ),
                    ),
            )
            .when(self.editing || self.drawer_open, |root| {
                root.child(self.connection_modal(window, cx))
            })
    }
}

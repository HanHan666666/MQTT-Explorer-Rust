//! Native GPUI presentation over the application facade.
mod accessibility_ui;
mod agent_ui;
pub use agent_ui::{AgentEvent, AgentUi};
mod budget_unit;
mod button_ui;
mod chart_data;
mod chart_fields;
mod chart_ui;
mod chart_workspace;
mod composer;
mod connection_actions;
mod connection_ui;
mod history_actions;
mod history_ui;
mod json_entries;
mod list_preview;
mod menu_ui;
mod preference_actions;
mod profile_editor;
pub use menu_ui::{NewWindow, QuitApplication};
mod publish_payload;
mod republish;
mod selection;
mod settings_ui;
mod sidebar_ui;
mod stats_ui;
mod syntax_ui;
mod text_menu;
mod time_ui;
mod toolbar_ui;
mod topic_viewport;
mod update_ui;
pub use update_ui::{
    CheckForUpdates, DismissUpdate, DownloadUpdate, InstallUpdate, OpenUpdateRelease, UpdateBanner,
    UpdateButton, UpdateNotice,
};
mod value_chart;
mod value_diff;
mod value_open;
pub use value_open::{ExternalDiff, ExternalDiffAction, ExternalDiffTool, ExternalValueOpener};

use app_core::{CoreHandle, Format, Snapshot};
use budget_unit::BudgetUnit;
use connection_ui::{EditorPage, TransportChoice};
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
        input::{EditorState, InputEvent, InputState, TextareaState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem},
    },
    prelude::FluentBuilder as _,
    *,
};
use publish_payload::{PayloadInputMode, parse_payload};
use republish::PublishEncoding;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant, SystemTime},
};
use time_ui::display_time;

const MAX_PROPERTIES_PREVIEW: usize = 64 * 1024;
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
    encoding: PublishEncoding,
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
        }
    }
}

pub struct Explorer {
    agent: agent_ui::WindowState,
    copy_feedback: Option<(sidebar_ui::CopyTarget, Task<()>)>,
    core: Option<CoreHandle>,
    error: Option<String>,
    notice: String,
    snapshot: Option<Snapshot>,
    history_generation: u64,
    clearing_all_history: bool,
    retained_clear: Option<RetainedClear>,
    selected_connection: Option<ConnectionId>,
    selection: selection::Selection,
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
    editor_page: EditorPage,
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
    topic_selection_revision: u64,
    status_focus: FocusHandle,
    settings_focus: FocusHandle,
    settings_scroll: ScrollHandle,
    settings_previous_focus: Option<FocusHandle>,
    previous_focus: Option<FocusHandle>,
    last_edit_focus: Option<FocusHandle>,
    split_fraction: f32,
    split_dragging: bool,
    draft_load_pending: bool,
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
    transport: TransportChoice,
    validate_certificate: bool,
    editor_subscription_qos: QoS,
    proxy_kind: usize,
    clean_start: bool,
    qos: QoS,
    subscription_qos: QoS,
    retain: bool,
    payload_mode: PayloadInputMode,
    publish_encoding: PublishEncoding,
    preparing_publish: bool,
    will_qos: QoS,
    will_retain: bool,
    format: Format,
    settings_open: bool,
    drawer_open: bool,
    storage_settings_open: bool,
    hot_budget_unit: BudgetUnit,
    hot_budget_error: Option<String>,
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
    topic_head_task: Option<Task<()>>,
    history_loading: bool,
    history_cursor: Option<app_core::HistoryCursor>,
    search: String,
    search_debounce: Option<Task<()>>,
    revision: u64,
    preview_lines: usize,
    detail_scroll: ScrollHandle,
    value_comparison: value_diff::ValueComparison,
    opening_value: bool,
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
        cx.observe_global::<ExternalDiff>(|_, cx| cx.notify())
            .detach();
        cx.observe_global::<UpdateBanner>(|_, cx| cx.notify())
            .detach();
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
            cx.observe_window_activation(window, |this, window, cx| {
                this.agent.observe_activation(window.is_window_active());
                cx.notify();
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
                        && this.editor_page == EditorPage::General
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
        subscriptions.push(cx.subscribe(&fields.hot_limit, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) && this.hot_budget_error.take().is_some() {
                cx.notify();
            }
        }));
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
                            view.selection.topic(),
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
            agent: Default::default(),
            copy_feedback: None,
            clearing_all_history: false,
            retained_clear: None,
            selected_connection: None,
            selection: Default::default(),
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
            editor_page: EditorPage::General,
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
            topic_selection_revision: 0,
            status_focus: cx.focus_handle(),
            settings_focus: cx.focus_handle(),
            settings_scroll: ScrollHandle::new(),
            settings_previous_focus: None,
            previous_focus: None,
            last_edit_focus: None,
            split_fraction: 0.6,
            split_dragging: false,
            draft_load_pending: false,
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
            transport: TransportChoice::default(),
            validate_certificate: true,
            editor_subscription_qos: QoS::AtMostOnce,
            proxy_kind: 0,
            clean_start: true,
            settings_open: false,
            drawer_open: false,
            storage_settings_open: false,
            hot_budget_unit: BudgetUnit::default(),
            hot_budget_error: None,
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
            topic_head_task: None,
            history_loading: false,
            history_cursor: None,
            qos: QoS::AtMostOnce,
            subscription_qos: QoS::AtMostOnce,
            retain: false,
            payload_mode: PayloadInputMode::Json,
            publish_encoding: PublishEncoding::default(),
            preparing_publish: false,
            will_qos: QoS::AtMostOnce,
            will_retain: false,
            format: Format::Utf8,
            search: String::new(),
            search_debounce: None,
            revision: 0,
            preview_lines: 1,
            detail_scroll: ScrollHandle::new(),
            value_comparison: value_diff::ValueComparison::new(cx),
            opening_value: false,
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
                && self.settings.as_ref().map(|old| old.hot_bytes)
                    != Some(snapshot.preferences.hot_bytes)
            {
                self.sync_hot_budget_field(snapshot.preferences.hot_bytes, window, cx);
                if !first {
                    self.notice = "The hot payload budget was updated in another window".into();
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
                self.notice.clear();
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
                    Some(
                        session_manager::State::Connecting
                        | session_manager::State::Backoff
                        | session_manager::State::Backpressure,
                    ) => {}
                    Some(session_manager::State::Stopped) | None => {
                        self.connecting_profile = None;
                        self.notice.clear();
                        self.error = Some(
                            "Could not connect. Check the broker address, port, and network, then choose Connect to try again.".into(),
                        );
                    }
                }
            }
        }
        self.selection
            .set_topic_stats(snapshot.selected_topic_stats);
        if !self.selection.paused() && self.selection.topic().is_some() {
            // A live snapshot that wins the race already has the full page.
            self.topic_head_task = None;
            self.history
                .replace(&snapshot.messages, snapshot.messages_truncated);
        }
        let newest = if self.tree_jump.is_none()
            && self.selection.topic().is_some()
            && !self.selection.paused()
        {
            snapshot
                .messages
                .first()
                .map(|message| message.id)
                .filter(|id| Some(*id) != self.selection.message())
        } else {
            None
        };
        self.topic_activity
            .sync(&snapshot.topics, SystemTime::now(), Instant::now());
        self.snapshot = Some(snapshot);
        self.finish_tree_jump(window, cx);
        let value_mode_changed = self.sync_value_view_mode();
        if let Some(id) = newest {
            self.show_message(id, window, cx);
        } else if value_mode_changed {
            self.reload_message_value(window, cx);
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
    fn show_message(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        self.selection.show_message(id);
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
        if !self.selection.select_topic(id, path.clone(), stats) {
            return;
        }
        self.fields
            .topic
            .update(cx, |state, cx| state.set_value(path, window, cx));
        self.reset_topic_details(window, cx);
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
    fn clear_topic_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selection.clear_topic();
        self.reset_topic_details(window, cx);
    }

    fn reset_topic_details(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scalar_chart = Default::default();
        self.topic_head_task = None;
        self.history_loading = false;
        self.history_cursor = None;
        self.revision = self.revision.wrapping_add(1);
        self.clear_message_view(window, cx);
        self.history.clear();
        cx.notify();
    }

    fn clear_message_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chart_preview = None;
        self.value_comparison.reset();
        self.fields
            .preview
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.fields
            .properties_preview
            .update(cx, |s, cx| s.set_value("", window, cx));
    }
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.agent.observe_activation(window.is_window_active());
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
        let selected_topic = self.selection.topic();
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
                                    let row = row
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
                                        .when(this.agent.highlighted(id), |d| d.bg(rgb(0x594089)).text_color(rgb(0xffffff)))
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
                                                && this.selection.topic() != Some(id)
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
                                        ));
                                    if this.agent_interface_enabled() {
                                        row.context_menu({
                                            let view = cx.weak_entity();
                                            let path = topic.name.clone();
                                            move |menu, _, _| {
                                                let view = view.clone();
                                                let path = path.clone();
                                                menu.item(PopupMenuItem::new("Copy for AI").on_click(move |_, _, cx| {
                                                    let _ = view.update(cx, |view, cx| view.copy_for_ai(Some(&path), cx));
                                                }))
                                            }
                                        })
                                        .into_any_element()
                                    } else {
                                        row.into_any_element()
                                    }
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
                } else if self.selection.paused() {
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
            .aria_label("MQTT Explorer Rust workspace")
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
                            .when(!self.editing && !self.drawer_open, |workspace| {
                                workspace.children(update_ui::banner(cx))
                            })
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

use super::*;
use agent_api::{Code, Error, Request, UiFocusState, timestamp};
use app_core::agent::Target;
use gpui_kit::component::Icon;
use serde_json::{Value, json};
use std::{collections::VecDeque, path::PathBuf};
use tokio::sync::oneshot;
use uuid::Uuid;

type Reply<T> = oneshot::Sender<Result<T, Error>>;
const SKILL: &str = include_str!("../../../skills/mqtt-explorer/SKILL.md");

pub enum AgentEvent {
    Context(Reply<Value>),
    Approve {
        target: Target,
        request: Request,
        reply: Reply<()>,
    },
    Focus {
        connection: ConnectionId,
        topic: TopicName,
        window: Option<Uuid>,
        reply: Option<Reply<Value>>,
    },
    Start {
        id: Uuid,
        command: &'static str,
        topic: Option<String>,
    },
    Finish {
        id: Uuid,
        code: Option<Code>,
    },
    Revoke,
}

#[derive(Default)]
pub(super) struct WindowState {
    id: Option<Uuid>,
    active: bool,
    last_focused: Option<i64>,
    pub(super) follow: bool,
    highlight: Option<(TopicId, Instant)>,
    approval: Option<Uuid>,
}
impl WindowState {
    pub(super) fn observe_activation(&mut self, active: bool) {
        if active && !self.active {
            self.last_focused = Some(timestamp(SystemTime::now()));
        }
        self.active = active;
    }
    pub(super) fn highlighted(&self, id: TopicId) -> bool {
        self.highlight
            .is_some_and(|(topic, deadline)| id == topic && Instant::now() < deadline)
    }
}

#[derive(Clone)]
struct WindowEntry {
    window: AnyWindowHandle,
    view: WeakEntity<Explorer>,
}
struct LogEntry {
    id: Uuid,
    command: &'static str,
    topic: Option<String>,
    started: SystemTime,
    outcome: Option<Option<Code>>,
}
enum Grant {
    Prefix { target: Target, prefix: String },
    Test { target: Target },
}

pub struct AgentUi {
    directory: PathBuf,
    windows: Vec<WindowEntry>,
    log: VecDeque<LogEntry>,
    grants: Vec<Grant>,
    permission_epoch: Uuid,
}
impl Global for AgentUi {}

fn denied(reason: &str) -> Error {
    Error::new(Code::PermissionDenied, reason)
}
fn safe_label(value: &str) -> String {
    let mut escaped = String::new();
    for ch in value.chars() {
        if ch.is_control()
            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{061c}')
        {
            escaped.extend(ch.escape_default());
        } else {
            escaped.push(ch);
        }
    }
    escaped
}

impl AgentUi {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            windows: Vec::new(),
            log: VecDeque::new(),
            grants: Vec::new(),
            permission_epoch: Uuid::new_v4(),
        }
    }

    pub fn register(window: AnyWindowHandle, view: &Entity<Explorer>, cx: &mut App) {
        if cx.try_global::<Self>().is_none() {
            return;
        }
        view.update(cx, |view, _| view.agent.id = Some(Uuid::new_v4()));
        let state = cx.global_mut::<Self>();
        state.windows.retain(|entry| entry.view.upgrade().is_some());
        state.windows.push(WindowEntry {
            window,
            view: view.downgrade(),
        });
    }

    fn target_window(cx: &App, target: Option<Uuid>, foreground_only: bool) -> Option<WindowEntry> {
        cx.global::<Self>()
            .windows
            .iter()
            .filter_map(|entry| {
                let view = entry.view.upgrade()?.read(cx);
                if target.is_some_and(|id| view.agent.id != Some(id))
                    || (foreground_only && !view.agent.active)
                {
                    return None;
                }
                Some(((view.agent.active, view.agent.last_focused), entry))
            })
            .max_by_key(|(key, _)| *key)
            .map(|(_, entry)| entry.clone())
    }

    pub fn revoke(cx: &mut App) {
        if cx.try_global::<Self>().is_none() {
            return;
        }
        let state = cx.global_mut::<Self>();
        state.grants.clear();
        state.permission_epoch = Uuid::new_v4();
        cx.defer(Self::redraw);
    }

    fn redraw(cx: &mut App) {
        let windows = cx.global::<Self>().windows.clone();
        for entry in windows {
            let _ = entry.view.update(cx, |_, cx| cx.notify());
        }
    }

    pub fn dispatch(event: AgentEvent, cx: &mut App) {
        match event {
            AgentEvent::Context(reply) => {
                let state = cx.global::<Self>();
                let mut windows = state
                    .windows
                    .iter()
                    .filter_map(|entry| {
                        entry
                            .view
                            .upgrade()
                            .map(|view| view.read(cx).agent_context())
                    })
                    .collect::<Vec<_>>();
                windows.sort_unstable_by_key(|window| std::cmp::Reverse(window.last_focused_at_ns));
                let active = Self::target_window(cx, None, true)
                    .and_then(|entry| entry.view.upgrade()?.read(cx).agent.id);
                let last_focused = windows
                    .first()
                    .filter(|window| window.last_focused_at_ns.is_some())
                    .map(|window| window.window_id);
                let sole_window = match windows.as_slice() {
                    [window] => Some(window.window_id),
                    _ => None,
                };
                let context = active.or(last_focused).or(sole_window);
                let result = json!({"active_window_id": active, "last_focused_window_id": last_focused, "context_window_id": context, "windows": windows});
                let _ = reply.send(Ok(result));
            }
            AgentEvent::Start { id, command, topic } => {
                let state = cx.global_mut::<Self>();
                if state.log.len() >= 64 {
                    state.log.pop_back();
                }
                state.log.push_front(LogEntry {
                    id,
                    command,
                    topic,
                    started: SystemTime::now(),
                    outcome: None,
                });
                Self::redraw(cx);
            }
            AgentEvent::Finish { id, code } => {
                if let Some(entry) = cx
                    .global_mut::<Self>()
                    .log
                    .iter_mut()
                    .find(|entry| entry.id == id)
                {
                    entry.outcome = Some(code);
                }
                Self::redraw(cx);
            }
            AgentEvent::Revoke => Self::revoke(cx),
            AgentEvent::Approve {
                target,
                request,
                reply,
            } => Self::approve(target, request, reply, cx),
            AgentEvent::Focus {
                connection,
                topic,
                window,
                reply,
            } => {
                let Some(entry) = Self::target_window(cx, window, false) else {
                    if let Some(reply) = reply {
                        let _ = reply.send(Err(Error::new(
                            Code::NotFound,
                            "No matching desktop window.",
                        )));
                    }
                    return;
                };
                let _ = entry.window.update(cx, |_, window, cx| {
                    let _ = entry.view.update(cx, |view, cx| {
                        view.agent_focus(connection, topic, reply, window, cx)
                    });
                });
            }
        }
    }

    fn approve(target: Target, request: Request, reply: Reply<()>, cx: &mut App) {
        if reply.is_closed() {
            return;
        }
        let allowed = cx.global::<Self>().grants.iter().any(|grant| match grant {
            Grant::Test { target: granted } => granted.same_profile(&target)
                && !matches!(&request, Request::PublishBytes { .. }),
            Grant::Prefix { target: granted, prefix } => granted == &target && matches!(&request, Request::Publish { topic, retain: false, .. } if topic.as_str().starts_with(prefix)),
        });
        if allowed {
            let _ = reply.send(Ok(()));
            return;
        }
        let Some(entry) = Self::target_window(cx, None, false) else {
            let _ = reply.send(Err(denied(
                "Open an MQTT Explorer window to authorize this request.",
            )));
            return;
        };
        let _ = entry.window.update(cx, |_, window, cx| {
            let _ = entry.view.update(cx, |view, cx| {
                if view.editing || window.has_active_dialog(cx) {
                    let _ = reply.send(Err(Error::new(
                        Code::Busy,
                        "Close the current dialog before approving agent control.",
                    )));
                } else {
                    view.approval_dialog(target, request, reply, window, cx);
                }
            });
        });
    }
}

impl Explorer {
    pub(super) fn agent_interface_enabled(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|settings| settings.agent_enabled)
    }

    fn agent_context(&self) -> UiFocusState {
        UiFocusState {
            window_id: self.agent.id.unwrap_or_default(),
            last_focused_at_ns: self.agent.last_focused,
            connection_id: self.selected_connection,
            topic: self
                .selection
                .topic()
                .map(|_| self.selection.topic_path().to_owned()),
            selected_message: self.selection.message().or(self.value_comparison.displayed),
            diff: self
                .value_comparison
                .displayed_pair
                .filter(|_| self.value_comparison.enabled),
            search: self.search.clone(),
            paused: self.selection.paused(),
        }
    }

    pub(super) fn copy_for_ai(&self, topic: Option<&str>, cx: &mut App) -> bool {
        if !self.agent_interface_enabled() || (topic.is_none() && self.selection.topic().is_none())
        {
            return false;
        }
        let mut context = self.agent_context();
        if let Some(topic) = topic
            && context.topic.as_deref() != Some(topic)
        {
            context.topic = Some(topic.into());
            context.selected_message = None;
            context.diff = None;
        }
        let range = if context.topic.as_deref() == Some(self.selection.topic_path()) {
            self.history.rows.first().zip(self.history.rows.last()).map(|(newest, oldest)| json!({"since_ns":timestamp(oldest.received_at), "until_ns": timestamp(newest.received_at), "loaded_messages": self.history.rows.len()}))
        } else {
            None
        };
        let directory = cx
            .try_global::<AgentUi>()
            .map(|state| &state.directory)
            .filter(|dir| CoreHandle::default_directory().ok().as_ref() != Some(*dir));
        let value = json!({"context": context, "data_dir":directory, "loaded_range":range});
        cx.write_to_clipboard(ClipboardItem::new_string(format!(
            "[MQTT Explorer Context]\n{value:#}"
        )));
        true
    }

    pub(super) fn copy_for_ai_button(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        use crate::sidebar_ui::CopyTarget;
        if !self.agent_interface_enabled() {
            return None;
        }
        let target = CopyTarget::Agent(id, self.selection.topic_revision());
        Some(
            Button::new(id)
                .compact()
                .ghost()
                .label(if self.recently_copied(target) {
                    "✓ Copied"
                } else {
                    "Copy for AI"
                })
                .disabled(self.selection.topic().is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.copy_for_ai(None, cx) {
                        this.show_copy_feedback(
                            CopyTarget::Agent(id, this.selection.topic_revision()),
                            cx,
                        );
                    }
                })),
        )
    }

    fn agent_skill(&self) -> String {
        let cli = std::env::current_exe().ok().map(|path| {
            path.with_file_name(if cfg!(windows) {
                "mqtt-explorer-cli.exe"
            } else {
                "mqtt-explorer-cli"
            })
        });
        format!(
            "{SKILL}\n## This installation\n\nCLI executable: `{}`\n",
            cli.as_deref().map_or_else(
                || "mqtt-explorer-cli".into(),
                |path| path.display().to_string()
            )
        )
    }

    pub(super) fn copy_agent_skill(&self, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.agent_skill()));
    }

    pub(super) fn export_agent_skill(&self, window: &mut Window, cx: &mut Context<Self>) {
        let skill = self.agent_skill();
        let destination = cx.prompt_for_new_path(std::path::Path::new("."), Some("SKILL.md"));
        cx.spawn_in(window, async move |view, cx| {
            let Ok(Ok(Some(path))) = destination.await else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    use std::io::Write;
                    std::fs::File::options()
                        .write(true)
                        .create_new(true)
                        .open(path)?
                        .write_all(skill.as_bytes())
                })
                .await;
            let _ = view.update_in(cx, |view, _, cx| {
                match result {
                    Ok(()) => view.notice = "Agent Skill exported".into(),
                    Err(error) => view.error = Some(format!("Could not export Skill: {error}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn agent_pill(&self, cx: &mut Context<Self>) -> Option<Button> {
        if !self.agent_interface_enabled() {
            return None;
        }
        let running = cx
            .try_global::<AgentUi>()?
            .log
            .iter()
            .find(|entry| entry.outcome.is_none());
        let label = running.map_or_else(
            || "AI activity and audit log".into(),
            |entry| format!("AI activity: {} running", entry.command),
        );
        let tooltip = running
            .and_then(|entry| entry.topic.as_deref())
            .map_or_else(
                || label.clone(),
                |topic| format!("{label} · {}", safe_label(topic)),
            );
        let fill = if running.is_some() {
            0xffffff29
        } else {
            0xffffff16
        };
        Some(
            button_ui::ButtonPalette::surface(rgba(fill), rgb(0xffffff))
                .button("agent-activity", cx)
                .compact()
                .relative()
                .flex_shrink_0()
                .size(ui_px(36., cx))
                .mr(ui_px(6., cx))
                .rounded(ui_px(8., cx))
                .accessibility_label(label)
                .tooltip(tooltip)
                .child(Icon::new(IconName::Sparkles).size(ui_px(18., cx)))
                .when(running.is_some(), |button| {
                    button.child(
                        div()
                            .absolute()
                            .top(ui_px(4., cx))
                            .right(ui_px(4., cx))
                            .size(ui_px(6., cx))
                            .rounded_full()
                            .bg(rgb(0x9de7d2)),
                    )
                })
                .on_click(cx.listener(|this, _, window, cx| this.agent_audit(window, cx))),
        )
    }

    fn agent_audit(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.open_sheet(cx, |sheet, _, cx| {
            let list = cx
                .global::<AgentUi>()
                .log
                .iter()
                .map(|entry| {
                    let result = match entry.outcome {
                        None => "Running".into(),
                        Some(None) => "Completed".into(),
                        Some(Some(code)) => format!("{code:?}"),
                    };
                    let topic = entry.topic.as_deref().map(safe_label).unwrap_or_default();
                    let at = crate::time_ui::display_time(
                        entry.started,
                        app_core::config::TimeFormat::System,
                    );
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
                        .gap_1()
                        .py_2()
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap_2()
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(entry.command))
                                .child(div().text_xs().child(result)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(at),
                        )
                        .when(!topic.is_empty(), |row| {
                            row.child(div().text_xs().child(topic))
                        })
                })
                .collect::<Vec<_>>();
            sheet.title("AI operation audit").size(px(420.)).child(
                div()
                    .id("agent-audit")
                    .flex_shrink_0()
                    .w_full()
                    .pb_2()
                    .children(list)
                    .when(cx.global::<AgentUi>().log.is_empty(), |list| {
                        list.child("No agent activity yet.")
                    }),
            )
        });
    }

    fn approval_dialog(
        &mut self,
        target: Target,
        request: Request,
        reply: Reply<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use std::{cell::RefCell, rc::Rc};
        let approval_id = Uuid::new_v4();
        self.agent.approval = Some(approval_id);
        let epoch = cx.global::<AgentUi>().permission_epoch;
        let pending = Rc::new(RefCell::new(Some(reply)));
        let view = cx.weak_entity();
        let title = format!("Allow AI to {}?", request.command());
        let mut description = format!(
            "Profile: {} ({})\nBroker: {}",
            safe_label(target.name()),
            target.id().0,
            safe_label(&target.broker())
        );
        let mut prefix = None;
        if let Some((_, Some(topic))) = request.target() {
            description.push_str(&format!("\nTopic: {}", safe_label(topic)));
        }
        let payload = match &request {
            Request::Publish {
                topic,
                qos,
                retain,
                payload,
                ..
            } => {
                description.push_str(&format!(
                    "\nQoS: {qos} · Retain: {retain} · {} bytes",
                    payload.len()
                ));
                if !*retain {
                    prefix = topic
                        .as_str()
                        .rsplit_once('/')
                        .filter(|(parent, _)| !parent.is_empty())
                        .map(|(parent, _)| format!("{parent}/"));
                }
                Some(safe_label(payload))
            }
            Request::PublishBytes {
                qos,
                retain,
                payload,
                ..
            } => {
                description.push_str(&format!(
                    "\nQoS: {qos} · Retain: {retain} · {} bytes (binary)",
                    payload.len()
                ));
                let preview = payload
                    .iter()
                    .take(64)
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(if payload.len() > 64 {
                    format!("Hex (first 64 bytes): {preview} …")
                } else if payload.is_empty() {
                    "Empty payload".into()
                } else {
                    format!("Hex: {preview}")
                })
            }
            Request::ClearRetained { .. } => {
                description.push_str(
                    "\nQoS: 1 · Retain: true · Empty payload deletes the retained value.",
                );
                None
            }
            _ => None,
        };
        let timer = pending.clone();
        cx.spawn_in(window, async move |view, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let cancelled = match timer.borrow().as_ref() {
                    Some(reply) => reply.is_closed(),
                    None => break,
                };
                let result = view.update_in(cx, |view, window, cx| {
                    if view.agent.approval != Some(approval_id) {
                        return false;
                    }
                    if cancelled || cx.global::<AgentUi>().permission_epoch != epoch {
                        if let Some(reply) = timer.borrow_mut().take() {
                            let _ = reply.send(Err(denied("Authorization revoked.")));
                        }
                        view.agent.approval = None;
                        window.close_dialog(cx);
                        return false;
                    }
                    true
                });
                if !matches!(result, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        window.open_dialog(cx, move |dialog, _, cx| {
            let deny = pending.clone();
            let closed = view.clone();
            let button = |id, label: &'static str, grant: Option<Grant>| {
                let reply = pending.clone();
                let grant = Rc::new(RefCell::new(grant));
                let view = view.clone();
                Button::new(id).label(label).on_click(move |_, window, cx| {
                    if let Some(reply) = reply.borrow_mut().take() {
                        let state = cx.global_mut::<AgentUi>();
                        if state.permission_epoch == epoch && !reply.is_closed() {
                            if let Some(grant) = grant.borrow_mut().take()
                                && state.grants.len() < 16
                            {
                                state.grants.push(grant);
                            }
                            let _ = reply.send(Ok(()));
                        } else {
                            let _ = reply.send(Err(denied("Authorization revoked.")));
                        }
                    }
                    let _ = view.update(cx, |view, _| view.agent.approval = None);
                    window.close_dialog(cx);
                })
            };
            let cancel = pending.clone();
            let denied_view = view.clone();
            let footer =
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(Button::new("deny-agent").label("Deny").on_click(
                        move |_, window, cx| {
                            if let Some(reply) = cancel.borrow_mut().take() {
                                let _ = reply.send(Err(denied("The user denied this request.")));
                            }
                            let _ = denied_view.update(cx, |view, _| view.agent.approval = None);
                            window.close_dialog(cx);
                        },
                    ))
                    .child(button("allow-agent-once", "Allow once", None));
            let footer = match &prefix {
                Some(prefix) => footer.child(
                    button(
                        "allow-agent-prefix",
                        "Allow prefix for this session",
                        Some(Grant::Prefix {
                            target: target.clone(),
                            prefix: prefix.clone(),
                        }),
                    )
                    .tooltip(format!(
                        "Allow non-retained publishes below {}",
                        safe_label(prefix)
                    )),
                ),
                None => footer,
            };
            dialog
                .title(title.clone())
                .width(px(620.))
                .overlay_closable(false)
                .child(
                    div()
                        .id("agent-review")
                        .max_h(px(260.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().whitespace_normal().child(description.clone()))
                        .when_some(prefix.as_ref(), |body, prefix| {
                            body.child(format!(
                                "Session prefix (non-retained publishes only): {}",
                                safe_label(prefix)
                            ))
                        })
                        .when_some(payload.as_ref(), |body, payload| {
                            body.child(
                                div()
                                    .bg(cx.theme().muted)
                                    .p_2()
                                    .child(format!("Payload (escaped controls):\n{payload}")),
                            )
                        }),
                )
                .footer(footer)
                .on_close(move |_, _, cx| {
                    if let Some(reply) = deny.borrow_mut().take() {
                        let _ = reply.send(Err(denied("The approval dialog closed.")));
                    }
                    let _ = closed.update(cx, |view, _| {
                        if view.agent.approval == Some(approval_id) {
                            view.agent.approval = None;
                        }
                    });
                })
        });
    }

    pub(super) fn agent_test_profile_row(
        &self,
        settings: &app_core::AppSettings,
        cx: &mut Context<Self>,
    ) -> Button {
        let enabled = cx.try_global::<AgentUi>().is_some_and(|agent| agent.grants.iter().any(|grant| matches!(grant, Grant::Test { target } if Some(target.id()) == self.selected_connection)));
        Button::new("agent-test-profile")
            .ghost()
            .label(if enabled {
                "Disable unattended test control"
            } else {
                "Allow unattended AI control…"
            })
            .disabled(
                self.selected_connection.is_none()
                    || !settings.agent_enabled
                    || settings.agent_permission != agent_api::Permission::Confirm,
            )
            .on_click(cx.listener(move |view, _, window, cx| {
                if enabled {
                    AgentUi::revoke(cx);
                } else {
                    view.confirm_test_profile(window, cx);
                }
            }))
    }

    fn confirm_test_profile(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(core), Some(connection)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        cx.spawn_in(window, async move |view, cx| {
            let result = app_core::agent::target(&core, connection).await;
            let _ = view.update_in(cx, |view, window, cx| {
                if view.selected_connection != Some(connection) || window.has_active_dialog(cx) { return; }
                let target = match result { Ok(target) => target, Err(error) => { view.error = Some(error.to_string()); cx.notify(); return; } };
                window.open_alert_dialog(cx, move |alert, _, _| {
                    let grant = target.clone();
                    alert.title("Authorize a non-production profile?").description(format!("{} ({}) can be connected, disconnected, published to, and have individual retained topics cleared without further confirmation. Only enable this on a non-production broker. This grant is for the current application session only.", safe_label(target.name()), safe_label(&target.broker()))).confirm().ok_text("This is a test profile — allow").on_ok(move |_, _, cx| {
                        let state = cx.global_mut::<AgentUi>();
                        state.grants.retain(|grant| !matches!(grant, Grant::Test { .. }));
                        state.grants.push(Grant::Test { target: grant.clone() });
                        AgentUi::redraw(cx);
                        true
                    })
                });
            });
        }).detach();
    }

    fn agent_focus(
        &mut self,
        connection: ConnectionId,
        topic: TopicName,
        reply: Option<Reply<Value>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.agent.follow
            || self.snapshot.is_none()
            || self.editing
            || window.has_active_dialog(cx)
        {
            if let Some(reply) = reply {
                let _ = reply.send(Err(denied(
                    "Enable Follow AI and close the active dialog in the target window.",
                )));
            }
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let previous = (
            self.selected_connection,
            self.tree_generation,
            self.topic_selection_revision,
        );
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let topic_id = core.topic_node(connection, topic.as_str().into()).await?;
                let (index, rows) = core.reveal_topic(connection, topic_id).await?;
                Ok::<_, app_core::CoreError>((topic_id, index, rows))
            }
            .await;
            let _ = view.update_in(cx, |view, window, cx| {
                let outcome = match result {
                    Ok((id, index, rows))
                        if view.agent.follow
                            && !view.editing
                            && !window.has_active_dialog(cx)
                            && (
                                view.selected_connection,
                                view.tree_generation,
                                view.topic_selection_revision,
                            ) == previous
                            && !reply.as_ref().is_some_and(Reply::is_closed) =>
                    {
                        if view.selected_connection != Some(connection) {
                            view.select_connection(connection, window, cx);
                        }
                        view.search_debounce = None;
                        view.search.clear();
                        view.fields
                            .search
                            .update(cx, |state, cx| state.set_value("", window, cx));
                        view.tree_collapsed = false;
                        view.apply_topic_window(rows);
                        view.select_topic(id, window, cx);
                        view.list_scroll
                            .scroll_to_item(index, ScrollStrategy::Nearest);
                        view.agent.highlight = Some((id, Instant::now() + Duration::from_secs(3)));
                        cx.notify();
                        Ok(json!({"window_id":view.agent.id, "topic":topic, "focused":true}))
                    }
                    Ok(_) => Err(denied(
                        "The desktop selection changed before the agent could focus it.",
                    )),
                    Err(error) => Err(app_core::agent::error(error)),
                };
                if let Some(reply) = reply {
                    let _ = reply.send(outcome);
                }
            });
        })
        .detach();
    }
}

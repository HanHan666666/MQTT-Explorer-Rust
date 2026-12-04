use std::{io, path::PathBuf, sync::Arc};

use app_core::{Compression, CoreHandle, PayloadLookup, config::ExternalDiffPreference};
use bytes::Bytes;
use domain::{ConnectionId, MessageId};
use gpui_kit::{
    Anchor, AnyElement, Context, Global, IntoElement as _, ParentElement as _, PathPromptOptions,
    Styled as _, Window,
    assets::IconName,
    base::Disableable as _,
    component::menu::{DropdownMenu as _, PopupMenuItem},
    div,
};

use super::{Explorer, selection::TopicRevision, sidebar_ui::icon_button, ui_px};

type OpenPayload = dyn Fn(&[u8], Compression) -> io::Result<()> + Send + Sync;

#[derive(Clone)]
pub struct ExternalValueOpener(Arc<OpenPayload>);

impl Global for ExternalValueOpener {}

impl ExternalValueOpener {
    pub fn new(
        open: impl Fn(&[u8], Compression) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(open))
    }
}

#[derive(Clone, Copy)]
pub struct ExternalDiffTool {
    pub id: &'static str,
    pub name: &'static str,
    pub detected: bool,
}

pub enum ExternalDiffAction {
    Open(ExternalDiffPreference),
    Export(PathBuf),
}

type DiffPayload =
    dyn Fn([&[u8]; 2], Compression, &ExternalDiffAction) -> io::Result<PathBuf> + Send + Sync;

#[derive(Clone)]
pub struct ExternalDiff {
    pub(super) tools: Arc<[ExternalDiffTool]>,
    run: Arc<DiffPayload>,
}

impl Global for ExternalDiff {}

impl ExternalDiff {
    pub fn new(
        tools: Vec<ExternalDiffTool>,
        run: impl Fn([&[u8]; 2], Compression, &ExternalDiffAction) -> io::Result<PathBuf>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            tools: tools.into(),
            run: Arc::new(run),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenTarget {
    Value,
    Compare([MessageId; 2]),
}

impl OpenTarget {
    fn for_displayed(compare: bool, pair: Option<[MessageId; 2]>) -> Self {
        match (compare, pair) {
            (true, Some(pair)) => Self::Compare(pair),
            _ => Self::Value,
        }
    }
}

#[derive(Clone, Copy)]
struct DiffSelection {
    messages: [MessageId; 2],
    compression: Compression,
    connection: Option<ConnectionId>,
    topic: TopicRevision,
    history: Option<Option<MessageId>>,
}

impl DiffSelection {
    fn is_current(self, explorer: &Explorer) -> bool {
        explorer.value_comparison.enabled
            && explorer.selected_connection == self.connection
            && explorer.selection.topic_revision() == self.topic
            && explorer
                .selection
                .paused()
                .then(|| explorer.selection.message())
                == self.history
    }
}

enum DiffRequest {
    Open(ExternalDiffPreference),
    PickExecutable(ExternalDiffTool),
    PickExportFolder,
}

impl Explorer {
    pub(super) fn external_value_controls(
        &self,
        message: MessageId,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let button = |id, icon, label| {
            icon_button(id, icon, label, cx)
                .w(ui_px(36., cx))
                .h(ui_px(36., cx))
        };
        let OpenTarget::Compare(messages) = self.external_open_target() else {
            return button(
                "value-open-external",
                IconName::ExternalLink,
                "Open value in default application",
            )
            .disabled(self.opening_value || !cx.has_global::<ExternalValueOpener>())
            .on_click(
                cx.listener(move |this, _, window, cx| {
                    this.open_external_value(message, window, cx)
                }),
            )
            .into_any_element();
        };
        let Some(service) = cx.try_global::<ExternalDiff>() else {
            return button(
                "value-open-external",
                IconName::ExternalLink,
                "Looking for comparison tools…",
            )
            .disabled(true)
            .into_any_element();
        };
        let selection = DiffSelection {
            messages,
            compression: self.value_comparison.displayed_compression,
            connection: self.selected_connection,
            topic: self.selection.topic_revision(),
            history: self
                .selection
                .paused()
                .then_some(self.value_comparison.displayed),
        };
        let tools = service.tools.clone();
        let saved = self
            .settings
            .as_ref()
            .and_then(|settings| settings.external_diff.clone());
        let preferred = saved
            .as_ref()
            .filter(|saved| {
                tools.iter().any(|tool| {
                    tool.id == saved.tool && (tool.detected || saved.executable.is_some())
                })
            })
            .cloned();
        let menu_button = button(
            "value-diff-tools",
            if preferred.is_some() {
                IconName::ChevronDown
            } else {
                IconName::ExternalLink
            },
            "Choose external comparison tool",
        )
        .w(ui_px(if preferred.is_some() { 24. } else { 36. }, cx))
        .disabled(self.opening_value);
        let view = cx.weak_entity();
        let last = saved;
        let menu =
            menu_button.dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, window, cx| {
                for tool in tools.iter().copied().filter(|tool| {
                    tool.detected
                        || last.as_ref().is_some_and(|saved| {
                            saved.tool == tool.id && saved.executable.is_some()
                        })
                }) {
                    let view = view.clone();
                    let saved = last.as_ref().filter(|saved| saved.tool == tool.id);
                    let choice = saved.cloned().unwrap_or_else(|| ExternalDiffPreference {
                        tool: tool.id.into(),
                        executable: None,
                    });
                    menu = menu.item(
                        PopupMenuItem::new(tool.name)
                            .checked(saved.is_some())
                            .on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.external_diff(
                                        selection,
                                        DiffRequest::Open(choice.clone()),
                                        window,
                                        cx,
                                    )
                                });
                            }),
                    );
                }
                let paths = tools.clone();
                let pick_view = view.clone();
                menu.submenu("Choose executable…", window, cx, move |menu, _, _| {
                    paths.iter().copied().fold(menu, |menu, tool| {
                        let view = pick_view.clone();
                        menu.item(
                            PopupMenuItem::new(tool.name).on_click(move |_, window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.external_diff(
                                        selection,
                                        DiffRequest::PickExecutable(tool),
                                        window,
                                        cx,
                                    )
                                });
                            }),
                        )
                    })
                })
                .separator()
                .item(PopupMenuItem::new("Export both files…").on_click({
                    let view = view.clone();
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.external_diff(selection, DiffRequest::PickExportFolder, window, cx)
                        });
                    }
                }))
            });
        if let Some(preferred) = preferred {
            div()
                .flex()
                .items_center()
                .child(
                    button(
                        "value-open-external",
                        IconName::ExternalLink,
                        "Open in preferred comparison tool",
                    )
                    .disabled(self.opening_value)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.external_diff(
                            selection,
                            DiffRequest::Open(preferred.clone()),
                            window,
                            cx,
                        )
                    })),
                )
                .child(menu)
                .into_any_element()
        } else {
            menu.into_any_element()
        }
    }

    fn external_open_target(&self) -> OpenTarget {
        OpenTarget::for_displayed(
            self.value_comparison.enabled,
            self.value_comparison.displayed_pair,
        )
    }

    fn external_diff(
        &mut self,
        selection: DiffSelection,
        request: DiffRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opening_value || !selection.is_current(self) {
            return;
        }
        let (Some(core), Some(service)) =
            (self.core.clone(), cx.try_global::<ExternalDiff>().cloned())
        else {
            return;
        };
        let picker = match &request {
            DiffRequest::Open(_) => None,
            _ => {
                let pick_executable = matches!(request, DiffRequest::PickExecutable(_));
                Some(cx.prompt_for_paths(PathPromptOptions {
                    files: pick_executable,
                    directories: !pick_executable,
                    multiple: false,
                    prompt: Some(match &request {
                        DiffRequest::PickExecutable(tool) => {
                            format!("Select the {} executable", tool.name).into()
                        }
                        _ => "Choose a folder for the two payload files".into(),
                    }),
                }))
            }
        };
        self.opening_value = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let action = match (request, picker) {
                (DiffRequest::Open(preference), _) => {
                    Ok(Some(ExternalDiffAction::Open(preference)))
                }
                (request, Some(picker)) => match picker.await {
                    Ok(Ok(Some(paths))) => Ok(paths.into_iter().next().map(|path| match request {
                        DiffRequest::PickExecutable(tool) => {
                            ExternalDiffAction::Open(ExternalDiffPreference {
                                tool: tool.id.into(),
                                executable: Some(path),
                            })
                        }
                        _ => ExternalDiffAction::Export(path),
                    })),
                    Ok(Ok(None)) | Err(_) => Ok(None),
                    Ok(Err(error)) => Err(error.to_string()),
                },
                (_, None) => Ok(None),
            };
            let is_current = || {
                view.read_with(cx, |this, _| selection.is_current(this))
                    .unwrap_or(false)
            };
            let result = match action {
                Ok(Some(action)) if is_current() => {
                    let [older, newer] = selection.messages;
                    async {
                        let older = diff_payload(&core, older, "older").await?;
                        let newer = diff_payload(&core, newer, "newer").await?;
                        if !is_current() {
                            return Ok(None);
                        }
                        cx.background_executor()
                            .spawn(async move {
                                (service.run)([&older, &newer], selection.compression, &action)
                                    .map(|path| (action, path))
                            })
                            .await
                            .map(Some)
                            .map_err(|error| error.to_string())
                    }
                    .await
                }
                Ok(_) => Ok(None),
                Err(error) => Err(error),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.opening_value = false;
                if let Ok(Some((ExternalDiffAction::Open(preference), _))) = &result
                    && let Some(settings) = this.settings.as_mut()
                    && settings.external_diff.as_ref() != Some(preference)
                {
                    settings.external_diff = Some(preference.clone());
                    this.persist_preferences(cx);
                }
                if selection.is_current(this) {
                    match result {
                        Ok(Some((action, path))) => {
                            this.error = None;
                            this.notice = if matches!(action, ExternalDiffAction::Export(_)) {
                                cx.reveal_path(&path);
                                "Exported both payload files".into()
                            } else {
                                "Sent both payloads to the comparison tool".into()
                            };
                        }
                        Ok(None) => {}
                        Err(error) => {
                            this.error = Some(format!("Could not open comparison: {error}"))
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn open_external_value(
        &mut self,
        message: MessageId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.opening_value
            || self.external_open_target() != OpenTarget::Value
            || self.value_comparison.displayed != Some(message)
        {
            return;
        }
        let (Some(core), Some(opener)) = (
            self.core.clone(),
            cx.try_global::<ExternalValueOpener>().cloned(),
        ) else {
            return;
        };
        let compression = self.value_comparison.displayed_compression;
        let connection = self.selected_connection;
        let topic_revision = self.selection.topic_revision();
        let history_message = self.selection.paused().then(|| self.selection.message());
        self.opening_value = true;
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = match core.payload(message).await {
                Ok(PayloadLookup::Present(payload)) => cx
                    .background_executor()
                    .spawn(async move { (opener.0)(&payload, compression) })
                    .await
                    .map_err(|error| error.to_string()),
                Ok(PayloadLookup::Expired | PayloadLookup::Unknown) => {
                    Err("The selected message is no longer available".into())
                }
                Err(error) => Err(error.to_string()),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                this.opening_value = false;
                if this.selected_connection == connection
                    && this.selection.topic_revision() == topic_revision
                    && this.selection.paused().then(|| this.selection.message()) == history_message
                {
                    match result {
                        Ok(()) => {
                            this.error = None;
                            this.notice = "Sent value to the system’s default application".into();
                        }
                        Err(error) => this.error = Some(format!("Open value failed: {error}")),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

async fn diff_payload(core: &CoreHandle, id: MessageId, side: &str) -> Result<Bytes, String> {
    match core.payload(id).await {
        Ok(PayloadLookup::Present(payload)) => Ok(payload),
        Ok(PayloadLookup::Expired | PayloadLookup::Unknown) => {
            Err(format!("The {side} message is no longer available"))
        }
        Err(error) => Err(format!("Could not read the {side} message: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_one_value_unless_diff_mode_has_a_pair() {
        let pair = [MessageId::new(), MessageId::new()];
        assert_eq!(OpenTarget::for_displayed(true, None), OpenTarget::Value);
        assert_eq!(OpenTarget::for_displayed(false, None), OpenTarget::Value);
        assert_eq!(
            OpenTarget::for_displayed(false, Some(pair)),
            OpenTarget::Value
        );
        assert_eq!(
            OpenTarget::for_displayed(true, Some(pair)),
            OpenTarget::Compare(pair)
        );
    }
}

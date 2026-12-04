//! A compact, virtualized history for the selected topic.

use std::ops::Range;

use app_core::{Compression, ListPreviewKey};
use gpui_kit::base::{SelectableText, TextSelection};

use super::*;
use crate::list_preview::ListPreviews;

pub(super) const MAX_HISTORY_ROWS: usize = 500;

pub(super) struct HistoryView {
    pub(super) rows: Vec<MessageMeta>,
    pub(super) more: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    pub(super) previews: ListPreviews,
}

impl HistoryView {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            rows: Vec::new(),
            more: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            previews: ListPreviews::default(),
        }
    }

    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.more = false;
        self.scroll = UniformListScrollHandle::new();
        self.previews.clear();
    }

    pub(super) fn replace(&mut self, rows: &[MessageMeta], more: bool) {
        self.more = more;
        if self.rows == rows {
            return;
        }
        self.rows.clear();
        self.rows.extend_from_slice(rows);
    }

    pub(super) fn scroll_to_latest(&self) {
        if !self.rows.is_empty() {
            self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        }
    }

    pub(super) fn append(&mut self, rows: Vec<MessageMeta>, more: bool) {
        self.more = more;
        let mut known: HashSet<_> = self.rows.iter().map(|row| row.id).collect();
        let remaining = MAX_HISTORY_ROWS.saturating_sub(self.rows.len());
        self.rows.extend(
            rows.into_iter()
                .filter(|row| known.insert(row.id))
                .take(remaining),
        );
    }

    fn missing_previews(
        &self,
        visible: Range<usize>,
        compression: Compression,
    ) -> Vec<ListPreviewKey> {
        let keys = visible.filter_map(|index| {
            let row = self.rows.get(index)?;
            (row.payload_len > 0
                && !matches!(row.payload_state, domain::PayloadState::Unavailable(_)))
            .then_some(ListPreviewKey {
                message: row.id,
                compression,
            })
        });
        self.previews.missing(keys)
    }
}

/// Only the rows actually in view request payload summaries. GPUI calls this
/// during layout; the worker request is scheduled after that frame.
struct HistoryViewport(WeakEntity<Explorer>);

impl UniformListDecoration for HistoryViewport {
    fn compute(
        &self,
        visible: Range<usize>,
        _: Bounds<Pixels>,
        _: Point<Pixels>,
        _: Pixels,
        _: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        if let Some(view) = self.0.upgrade() {
            let view = view.read(cx);
            if !view
                .history
                .missing_previews(visible.clone(), view.value_compression())
                .is_empty()
            {
                let weak = self.0.clone();
                window.defer(cx, move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.history_open && this.value_open {
                            let keys = this
                                .history
                                .missing_previews(visible, this.value_compression());
                            ListPreviews::load(
                                super::list_preview::PreviewList::History,
                                this,
                                keys,
                                cx,
                            );
                        }
                    });
                });
            }
        }
        Empty.into_any_element()
    }
}

fn history_preview(summary: &str, window: &Window, cx: &App) -> impl IntoElement {
    let text = SharedString::from(summary.to_owned());
    let font_size = ui_px(12., cx);
    let line_height = window.pixel_snap(phi().to_pixels(font_size.into(), window.rem_size()));
    div()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .font_family(cx.theme().mono_font_family.clone())
        .text_size(font_size)
        .line_height(line_height)
        .cursor_text()
        .child(
            canvas(
                move |bounds, window, cx| {
                    // Ellipsize at the actual row width before building SelectableText.
                    // Using `.truncate()` would shorten its glyph layout but leave its
                    // selection run pointing at the original, longer string.
                    let style = window.text_style();
                    let runs = [style.to_run(text.len())];
                    let width = bounds.size.width;
                    let displayed = if window
                        .text_system()
                        .shape_line(text.clone(), font_size, &runs, None)
                        .width()
                        <= width
                    {
                        text
                    } else {
                        cx.text_system()
                            .line_wrapper(style.font(), font_size)
                            .truncate_line(text, width, "…", &runs, TruncateFrom::End)
                            .0
                    };
                    let mut preview = SelectableText::new("preview", displayed).into_any();
                    preview.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                    preview
                },
                |_, mut preview, window, cx| preview.paint(window, cx),
            )
            .w_full()
            .h(line_height),
        )
}

impl Explorer {
    pub(super) fn load_topic_head(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selection.topic(),
        ) else {
            return;
        };
        let generation = self.history_generation;
        let revision = self.selection.topic_revision();
        self.topic_head_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = core.topic_head(connection, topic, generation).await;
            let _ = view.update_in(cx, |this, window, cx| {
                // The task is also dropped on a new selection or when a full
                // snapshot has already supplied the page.
                if this.selection.topic_revision() != revision
                    || this.history_generation != generation
                {
                    return;
                }
                this.topic_head_task = None;
                if let Ok(page) = result {
                    // Two rows suffice for Value and its default comparison.
                    // The normal snapshot fills History without reloading Value
                    // when the selected message ID is unchanged.
                    this.history.replace(&page.messages, page.next.is_some());
                    if let Some(message) = page.messages.first() {
                        this.show_message(message.id, window, cx);
                    }
                }
                // If the worker is busy or the topic has just been cleared, the
                // regular snapshot remains responsible for recovering the view.
                cx.notify();
            });
        }));
    }

    fn choose_history(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.history.rows.iter().position(|row| row.id == id) else {
            return;
        };
        self.history.focus.focus(window, cx);
        self.history
            .scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
        if self.selection.message() == Some(id) && self.selection.paused() {
            cx.notify();
        } else {
            self.selection.pause();
            self.show_message(id, window, cx);
        }
    }

    pub(super) fn history_list(&self, cx: &mut Context<Self>) -> AnyElement {
        const ROW_HEIGHT: f32 = 46.;
        const VISIBLE_ROWS: usize = 4;
        let weak = cx.weak_entity();
        let count = self.history.rows.len();
        let scrolls = count > VISIBLE_ROWS;
        // Account for the border so a short list displays every row in full.
        let viewport = ui_px(ROW_HEIGHT, cx) * count.min(VISIBLE_ROWS) as f32 + px(2.);
        div()
            .id("received-history")
            .role(Role::ListBox)
            .aria_label("Received messages")
            .aria_description("Use Up, Down, Home or End to select a message. Drag over the preview to select text. Tab leaves the list.")
            .track_focus(&self.history.focus)
            .tab_stop(true)
            .focus(|d| d.border_color(cx.theme().ring))
            .h(viewport)
            .min_w_0()
            .relative()
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let modifiers = event.keystroke.modifiers;
                if modifiers.control || modifiers.alt || modifiers.platform {
                    return;
                }
                let rows = &this.history.rows;
                let current = rows
                    .iter()
                    .position(|row| Some(row.id) == this.selection.message());
                let index = match event.keystroke.key.as_str() {
                    "up" => current.unwrap_or(0).saturating_sub(1),
                    "down" => current.map_or(0, |i| i + 1),
                    "home" => 0,
                    "end" => rows.len().saturating_sub(1),
                    _ => return,
                }
                .min(rows.len().saturating_sub(1));
                if let Some(id) = rows.get(index).map(|row| row.id) {
                    this.choose_history(id, window, cx);
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .child(
                uniform_list("history-rows", count, move |range, window, cx| {
                    let Some(entity) = weak.upgrade() else {
                        return Vec::new();
                    };
                    let this = entity.read(cx);
                    let compression = this.value_compression();
                    let time = this
                        .settings
                        .as_ref()
                        .map(|settings| settings.time_format)
                        .unwrap_or_default();
                    range
                        .filter_map(|i| this.history.rows.get(i).map(|row| (i, row)))
                        .map(|(index, row)| {
                            let id = row.id;
                            let picked = Some(id) == this.selection.message();
                            let timestamp = display_time(row.received_at, time);
                            let meta = format!(
                                "QoS {} · {} B{}",
                                qos_number(row.qos),
                                row.payload_len,
                                if row.retain { " · Retained" } else { "" }
                            );
                            let summary = if row.payload_len == 0 {
                                "Empty payload"
                            } else if matches!(
                                row.payload_state,
                                domain::PayloadState::Unavailable(_)
                            ) {
                                "Payload unavailable"
                            } else {
                                match this.history.previews.get(ListPreviewKey {
                                    message: id,
                                    compression,
                                }) {
                                    Some(Some(text)) => text,
                                    Some(None) => "Payload unavailable",
                                    None => "Loading preview…",
                                }
                            };
                            let weak = weak.clone();
                            let focus = this.history.focus.clone();
                            div()
                                .id(SharedString::from(format!("history-{}", id.0)))
                                .role(Role::ListBoxOption)
                                .aria_selected(picked)
                                .aria_position_in_set(index + 1)
                                .aria_label(format!("{timestamp}, {meta}, {summary}"))
                                // The topic tree and history can both retain a selected
                                // row. Only the list that owns native focus may claim the
                                // active descendant for this accessibility frame.
                                .when(picked && this.history.focus.is_focused(window), |d| {
                                    d.aria_active_descendant()
                                })
                                .h(ui_px(ROW_HEIGHT, cx))
                                .w_full()
                                .min_w_0()
                                .cursor_pointer()
                                .px(ui_px(8., cx))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .border_b_1()
                                .border_color(cx.theme().border)
                                .bg(if picked {
                                    rgba(0x335c6733).into()
                                } else {
                                    cx.theme().muted
                                })
                                .when(!picked, |d| d.hover(|d| d.bg(cx.theme().border)))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(ui_px(6., cx))
                                        .text_size(ui_px(11., cx))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(div().min_w_0().truncate().child(timestamp))
                                        .child(div().flex_shrink_0().child(meta)),
                                )
                                .child(history_preview(summary, window, cx))
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    // Route Copy away from the previously focused editor;
                                    // the window's selection layer owns preview text.
                                    focus.focus(window, cx);
                                })
                                .on_click(move |event, window, cx| {
                                    if let ClickEvent::Mouse(mouse) = event {
                                        let delta = mouse.up.position - mouse.down.position;
                                        // A sweep in the row must not load another Value.
                                        // Check the gesture as well as selection: GPUI may
                                        // paint the final text range after the mouse-up.
                                        if delta.x.abs() > px(3.)
                                            || delta.y.abs() > px(3.)
                                            || TextSelection::has_selection(window, cx)
                                        {
                                            return;
                                        }
                                    }
                                    let _ = weak
                                        .update(cx, |this, cx| this.choose_history(id, window, cx));
                                })
                                .into_any_element()
                        })
                        .collect::<Vec<_>>()
                })
                .size_full()
                .when(scrolls, |list| list.pr(px(12.)))
                .track_scroll(&self.history.scroll)
                .with_decoration(HistoryViewport(cx.weak_entity())),
            )
            .when(scrolls, |list| {
                // The child list handles the wheel first. Stop it here so the
                // detail pane stays put, even at either end of History.
                list.on_scroll(|_, _, cx| cx.stop_propagation()).child(
                    Scrollbar::vertical(&self.history.scroll)
                        .mode(ScrollbarMode::Always)
                        .styles(|style| style.track(|track| track.width(px(12.)))),
                )
            })
            .into_any_element()
    }
}

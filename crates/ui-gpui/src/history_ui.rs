//! A compact, virtualized history for the selected topic.

use std::{ops::Range, time::Instant};

use super::*;

pub(super) const MAX_HISTORY_ROWS: usize = 500;
const MAX_PREVIEW_BATCH: usize = 32;

pub(super) struct HistoryView {
    pub(super) rows: Vec<MessageMeta>,
    pub(super) more: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    previews: HashMap<MessageId, Option<String>>,
    pending: bool,
    generation: u64,
    retry_after: Option<Instant>,
}

impl HistoryView {
    pub(super) fn new(cx: &mut App) -> Self {
        Self {
            rows: Vec::new(),
            more: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            previews: HashMap::new(),
            pending: false,
            generation: 0,
            retry_after: None,
        }
    }

    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.more = false;
        self.scroll = UniformListScrollHandle::new();
        self.previews.clear();
        self.pending = false;
        self.generation = self.generation.wrapping_add(1);
        self.retry_after = None;
    }

    pub(super) fn replace(&mut self, rows: &[MessageMeta], more: bool) {
        self.more = more;
        if self.rows == rows {
            return;
        }
        self.rows.clear();
        self.rows.extend_from_slice(rows);
        if !self.previews.is_empty() {
            let live: HashSet<_> = rows.iter().map(|row| row.id).collect();
            self.previews.retain(|id, _| live.contains(id));
        }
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

    fn missing_previews(&self, visible: Range<usize>) -> Vec<MessageId> {
        if self.pending || self.retry_after.is_some_and(|time| time > Instant::now()) {
            return Vec::new();
        }
        self.rows
            .get(visible)
            .unwrap_or_default()
            .iter()
            .filter(|row| row.payload_len > 0 && !self.previews.contains_key(&row.id))
            .take(MAX_PREVIEW_BATCH)
            .map(|row| row.id)
            .collect()
    }
}

/// Only the rows actually in view request payload prefixes. GPUI calls this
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
            let generation = view.read(cx).history.generation;
            let ids = view.read(cx).history.missing_previews(visible);
            if !ids.is_empty() {
                let weak = self.0.clone();
                window.defer(cx, move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.load_history_previews(generation, ids, cx)
                    });
                });
            }
        }
        Empty.into_any_element()
    }
}

impl Explorer {
    fn load_history_previews(
        &mut self,
        generation: u64,
        ids: Vec<MessageId>,
        cx: &mut Context<Self>,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        if generation != self.history.generation
            || self.history.pending
            || !self.history_open
            || !self.value_open
        {
            return;
        }
        self.history.pending = true;
        cx.spawn(async move |view, cx| {
            let result = core.message_previews(ids.clone()).await;
            let _ = view.update(cx, |this, cx| {
                if generation != this.history.generation {
                    return;
                }
                this.history.pending = false;
                if let Ok(result) = result {
                    for (id, preview) in ids.into_iter().zip(result) {
                        if this.history.rows.iter().any(|row| row.id == id) {
                            this.history.previews.insert(id, preview);
                        }
                    }
                    cx.notify();
                } else {
                    // Retry on a later frame; a busy worker must not spin the UI.
                    this.history.retry_after = Some(Instant::now() + Duration::from_millis(500));
                }
            });
        })
        .detach();
    }

    fn choose_history(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.history.rows.iter().position(|row| row.id == id) else {
            return;
        };
        self.history.focus.focus(window, cx);
        self.history
            .scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
        if self.selected_message == Some(id) && self.paused {
            cx.notify();
        } else {
            self.select_message(id, window, cx);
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
            .aria_description("Use Up, Down, Home or End to select a message. Tab leaves the list.")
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
                    .position(|row| Some(row.id) == this.selected_message);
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
                    let time = this
                        .settings
                        .as_ref()
                        .map(|settings| settings.time_format)
                        .unwrap_or_default();
                    range
                        .filter_map(|i| this.history.rows.get(i).map(|row| (i, row)))
                        .map(|(index, row)| {
                            let id = row.id;
                            let picked = Some(id) == this.selected_message;
                            let timestamp = display_time(row.received_at, time);
                            let meta = format!(
                                "QoS {} · {} B{}",
                                qos_number(row.qos),
                                row.payload_len,
                                if row.retain { " · Retained" } else { "" }
                            );
                            let summary = if row.payload_len == 0 {
                                "Empty payload"
                            } else {
                                match this.history.previews.get(&id) {
                                    Some(Some(text)) => text,
                                    Some(None) => "Payload unavailable",
                                    None => "Loading preview…",
                                }
                            };
                            let weak = weak.clone();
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
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(cx.theme().mono_font_family.clone())
                                        .text_size(ui_px(12., cx))
                                        .child(summary.to_owned()),
                                )
                                .on_click(move |_, window, cx| {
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

//! Viewport-sized topic reads keep scrolling independent of the live poll.
use std::ops::Range;

use app_core::{TOPIC_WINDOW_SIZE, TopicRows};
use gpui_kit::{
    AnyElement, App, Bounds, Context, IntoElement as _, Pixels, Point, ScrollStrategy,
    UniformListDecoration, UniformListScrollHandle, WeakEntity, Window, div,
};

use super::Explorer;

pub(super) struct TopicViewport(pub(super) WeakEntity<Explorer>);

impl UniformListDecoration for TopicViewport {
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
        // GPUI reports the actual viewport for wheel, thumb, keyboard, and resize
        // alike. Defer the update until layout is done; never fetch during painting.
        let should_load = self.0.upgrade().is_some_and(|view| {
            let view = view.read(cx);
            view.topic_window_needed(&visible).is_some()
        });
        if should_load {
            let view = self.0.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if let Some(start) = view.topic_window_needed(&visible) {
                        view.load_topic_window(start, window, cx);
                    }
                });
            });
        }
        div().into_any_element()
    }
}

/// Keep some rows on either side so small scroll steps do not cause reads.
fn window_start(visible: &Range<usize>, total: usize) -> usize {
    let buffer = TOPIC_WINDOW_SIZE.saturating_sub(visible.len()) / 2;
    visible
        .start
        .saturating_sub(buffer)
        .min(total.saturating_sub(TOPIC_WINDOW_SIZE))
}

impl Explorer {
    fn topic_window_needed(&self, visible: &Range<usize>) -> Option<usize> {
        const PREFETCH: usize = 32;
        let snapshot = self.snapshot.as_ref()?;
        let end = snapshot.topic_start + snapshot.topics.len();
        if self.tree_window_pending
            || self.tree_expanding
            || self.tree_collapsed
            || !self.search.is_empty()
            || visible.is_empty()
            || ((snapshot.topic_start == 0 || snapshot.topic_start + PREFETCH <= visible.start)
                && (end == snapshot.topic_total || visible.end + PREFETCH <= end))
        {
            return None;
        }
        let start = window_start(visible, snapshot.topic_total);
        (start != snapshot.topic_start).then_some(start)
    }

    pub(super) fn reset_topic_viewport(&mut self) {
        self.tree_generation = self.tree_generation.wrapping_add(1);
        self.tree_expanding = false;
        self.tree_window_pending = false;
        self.tree_jump = None;
        self.list_scroll = UniformListScrollHandle::new();
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.topics = Default::default();
            snapshot.topic_start = 0;
            snapshot.topic_total = 0;
            snapshot.topics_truncated = false;
        }
    }

    pub(super) fn apply_topic_search(
        &mut self,
        search: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search == search {
            return;
        }
        self.search = search;
        self.tree_collapsed = false;
        self.reset_topic_viewport();
        self.revision = self.revision.wrapping_add(1);
        self.history_loading = false;
        self.history_cursor = None;
        self.history_exhausted = false;
        // Search and clear the filter without waiting for the live-data timer.
        self.load_topic_window(0, window, cx);
        cx.notify();
    }

    pub(super) fn apply_topic_window(&mut self, rows: TopicRows) {
        if let Some(snapshot) = &mut self.snapshot {
            if let Some(row) = rows
                .rows
                .iter()
                .find(|row| Some(row.id) == self.selected_topic)
            {
                self.selected_topic_row = Some(row.clone());
            }
            snapshot.topics = rows.rows;
            snapshot.topic_start = rows.start;
            snapshot.topic_total = rows.total;
            snapshot.topics_truncated = rows.truncated;
        }
        self.tree_revision = self.tree_revision.wrapping_add(1);
    }

    pub(super) fn finish_tree_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(index), Some(snapshot)) = (self.tree_jump, &self.snapshot) else {
            return;
        };
        if snapshot.topic_total == 0 {
            self.tree_jump = None;
            return;
        }
        let index = index.min(snapshot.topic_total - 1);
        let Some(id) = index
            .checked_sub(snapshot.topic_start)
            .and_then(|i| snapshot.topics.get(i))
            .map(|row| row.id)
        else {
            self.load_topic_window(
                window_start(&(index..index + 1), snapshot.topic_total),
                window,
                cx,
            );
            return;
        };
        self.tree_jump = None;
        self.list_scroll
            .scroll_to_item(index, ScrollStrategy::Nearest);
        self.select_topic(id, window, cx);
    }

    fn load_topic_window(&mut self, start: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(core), Some(connection)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        if self.tree_window_pending || self.tree_expanding || self.snapshot.is_none() {
            return;
        }
        let generation = self.tree_generation;
        let revision = self.tree_revision;
        let search = self.search.clone();
        self.tree_window_pending = true;
        cx.spawn_in(window, async move |view, cx| {
            let result = core.topic_window(connection, search, start).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.tree_generation != generation {
                    return;
                }
                this.tree_window_pending = false;
                if this.tree_expanding || this.tree_revision != revision {
                    return;
                }
                match result {
                    Ok(rows) => {
                        this.apply_topic_window(rows);
                        this.finish_tree_jump(window, cx);
                    }
                    Err(app_core::CoreError::Busy) => return, // The next live frame retries.
                    Err(error) => {
                        this.tree_jump = None;
                        let message = error.to_string();
                        // Avoid a repaint/read loop when storage keeps returning
                        // the same error. The normal refresh will still retry.
                        if this.error.as_deref() == Some(message.as_str()) {
                            return;
                        }
                        this.error = Some(message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

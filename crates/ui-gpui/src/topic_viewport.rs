//! Viewport-sized topic reads keep scrolling independent of the live poll.
use std::{
    ops::Range,
    time::{Duration, Instant},
};

use app_core::{TOPIC_WINDOW_SIZE, TopicRows};
use gpui_kit::{
    AnyElement, App, Bounds, Context, IntoElement as _, Pixels, Point, ScrollDelta, ScrollEvent,
    ScrollStrategy, UniformListDecoration, UniformListScrollHandle, WeakEntity, Window, div, px,
};

use super::Explorer;

#[derive(Clone, Copy)]
pub(super) struct WheelMotion {
    start: f32,
    target: f32,
    last: f32,
    since: Instant,
}

impl WheelMotion {
    fn retarget(
        previous: Option<Self>,
        current: f32,
        delta: f32,
        limit: f32,
        now: Instant,
    ) -> Self {
        let base = previous
            .filter(|motion| motion.last == current && (motion.target - current) * delta > 0.)
            .map_or(current, |motion| motion.target);
        Self {
            start: current,
            target: (base + delta).clamp(-limit, 0.),
            last: current,
            since: now,
        }
    }

    fn sample(&self, now: Instant) -> f32 {
        let remaining = (1. - now.duration_since(self.since).as_secs_f32() / 0.10).clamp(0., 1.);
        self.target + (self.start - self.target) * remaining.powi(3)
    }
}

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
    pub(super) fn topic_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(event.delta, ScrollDelta::Lines(lines) if lines.y != 0. && lines.x == 0.)
            || cx.reduce_motion()
        {
            self.wheel_motion = None;
            return;
        }
        let handle = &self.list_scroll.0.borrow().base_handle;
        let current = f32::from(handle.offset().y);
        let motion = WheelMotion::retarget(
            self.wheel_motion,
            current,
            f32::from(event.delta.pixel_delta(window.line_height()).y),
            f32::from(handle.max_offset().y),
            Instant::now(),
        );
        self.wheel_motion = (motion.target != current).then_some(motion);
        if self.wheel_motion.is_some() {
            cx.stop_propagation();
            if !self.wheel_frame_pending {
                self.wheel_frame_pending = true;
                cx.on_next_frame(window, Self::advance_topic_wheel);
            }
        }
    }

    fn advance_topic_wheel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wheel_frame_pending = false;
        let Some(mut motion) = self.wheel_motion.take() else {
            return;
        };
        let scroll = self.list_scroll.0.borrow();
        let handle = &scroll.base_handle;
        let mut offset = handle.offset();
        if f32::from(offset.y) != motion.last
            || scroll.deferred_scroll_to_item.is_some()
            || self.tree_collapsed
            || self.editing
        {
            return;
        }
        motion.target = motion.target.clamp(-f32::from(handle.max_offset().y), 0.);
        motion.last = if cx.reduce_motion() {
            motion.target
        } else {
            motion.sample(Instant::now())
        };
        offset.y = px(motion.last);
        handle.set_offset(offset);
        cx.notify();
        if motion.last != motion.target {
            self.wheel_motion = Some(motion);
            self.wheel_frame_pending = true;
            cx.on_next_frame(window, Self::advance_topic_wheel);
        }
    }
    fn topic_window_needed(&self, visible: &Range<usize>) -> Option<usize> {
        const PREFETCH: usize = 32;
        let snapshot = self.snapshot.as_ref()?;
        let end = snapshot.topic_start + snapshot.topics.len();
        if self.tree_window_pending
            || self.tree_expanding
            || self.tree_collapsed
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
        self.wheel_motion = None;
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
            snapshot.searching_values = false;
        }
    }

    pub(super) fn apply_topic_search(
        &mut self,
        search: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_debounce = None;
        self.commit_topic_search(search, window, cx);
    }

    pub(super) fn schedule_topic_search(
        &mut self,
        search: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_debounce = None;
        if search == self.search {
            return;
        }
        if search.is_empty() {
            self.commit_topic_search(search, window, cx);
            return;
        }
        // Coalesce typed and pasted input before asking the worker to scan
        // the trie. Enter and Clear bypass the delay.
        self.search_debounce = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(160))
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.commit_topic_search(search, window, cx);
            });
        }));
    }

    fn commit_topic_search(&mut self, search: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.search == search {
            return;
        }
        self.search = search;
        self.tree_collapsed = false;
        self.reset_topic_viewport();
        self.revision = self.revision.wrapping_add(1);
        self.history_loading = false;
        self.history_cursor = None;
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
                self.selected_topic_stats = Some(row.into());
            }
            snapshot.topics = rows.rows;
            snapshot.topic_start = rows.start;
            snapshot.topic_total = rows.total;
            snapshot.topics_truncated = rows.truncated;
            snapshot.searching_values = rows.searching_values;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_distance_is_preserved_independently_of_frame_rate() {
        let now = Instant::now();
        let motion = WheelMotion::retarget(None, -10., -60., 1000., now);
        for step in [8, 16, 25] {
            let mut previous = motion.start;
            for ms in (step..=125).step_by(step as usize) {
                let next = motion.sample(now + Duration::from_millis(ms));
                assert!(next <= previous && next >= -70.);
                if ms < 100 {
                    assert!(next < previous);
                }
                previous = next;
            }
            assert_eq!(previous, -70.);
        }
    }

    #[test]
    fn wheel_coalesces_bursts_but_reverses_from_the_visible_offset() {
        let now = Instant::now();
        let mut first = WheelMotion::retarget(None, 0., -60., 100., now);
        first.last = -20.;
        let next =
            |offset, delta| WheelMotion::retarget(Some(first), offset, delta, 100., now).target;
        assert_eq!(next(-20., -10.), -70.);
        assert_eq!(next(-20., -60.), -100.);
        assert_eq!(next(-20., 10.), -10.);
        assert_eq!(next(-20., 60.), 0.);
        assert_eq!(next(-5., -10.), -15.);
    }
}

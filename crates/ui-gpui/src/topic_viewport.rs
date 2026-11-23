//! Viewport-sized topic reads keep scrolling independent of the live poll.
use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use app_core::{TOPIC_WINDOW_SIZE, TopicRow, TopicRows};
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, Font, FontWeight, Hsla, IntoElement as _,
    ParentElement as _, Pixels, Point, ScrollDelta, ScrollEvent, ScrollStrategy, Styled as _,
    TextRun, UniformListDecoration, UniformListScrollHandle, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::{Explorer, ui_px};

pub(super) const TOPIC_FONT_FAMILY: &str = if cfg!(target_os = "windows") {
    "Segoe UI"
} else {
    "DejaVu Sans"
};

pub(super) const TOPIC_FONT_WEIGHT: FontWeight = if cfg!(target_os = "windows") {
    FontWeight::BOLD
} else {
    FontWeight::NORMAL
};

pub(super) fn topic_label(path: &str) -> Cow<'_, str> {
    let label = path
        .rsplit('/')
        .next()
        .filter(|level| !level.is_empty())
        .unwrap_or("(empty level)");
    if label.contains(['\r', '\n']) {
        // Keep legal MQTT line breaks readable within a fixed-height tree row.
        return Cow::Owned(label.replace('\r', "\\r").replace('\n', "\\n"));
    }
    Cow::Borrowed(label)
}

pub(super) fn topic_indent(depth: usize, cx: &App) -> Pixels {
    ui_px(4. + depth.min(32) as f32 * 14., cx)
}

pub(super) fn topic_row_metadata(
    row: &TopicRow,
    preview: Option<&str>,
    muted: Hsla,
    cx: &App,
) -> Div {
    // Start with zero width so metadata uses only spare space and never
    // contributes to the virtual list's intrinsic horizontal scroll range.
    div()
        .w(px(0.))
        .min_w_0()
        .flex_grow(1.)
        .flex()
        .items_center()
        .overflow_hidden()
        .when(row.has_children && !row.expanded, |d| {
            d.child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_xs()
                    .text_color(muted)
                    .child(format!(
                        "  ({} {}, {} {})",
                        row.subtopics,
                        if row.subtopics == 1 {
                            "topic"
                        } else {
                            "topics"
                        },
                        row.subtree_messages,
                        if row.subtree_messages == 1 {
                            "message"
                        } else {
                            "messages"
                        },
                    )),
            )
        })
        .when_some(preview, |d, preview| {
            d.child(
                div()
                    .ml_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .text_size(ui_px(14., cx))
                    // Keep the separator out of the ellipsis so the preview
                    // never looks like a clipped topic name.
                    .child(div().flex_shrink_0().mr_1().child("="))
                    .child(div().min_w_0().truncate().child(preview.to_owned())),
            )
        })
}

#[derive(Default)]
pub(super) struct TopicWidths {
    last_rows: Option<Arc<[TopicRow]>>,
    font: Option<Font>,
    scale: (Pixels, Pixels),
    widths: HashMap<String, Pixels>,
    widest: usize,
}

impl TopicWidths {
    pub(super) fn widest(&mut self, rows: &Arc<[TopicRow]>, window: &Window, cx: &App) -> usize {
        let mut font = window.text_style().font();
        font.family = TOPIC_FONT_FAMILY.into();
        font.weight = TOPIC_FONT_WEIGHT;
        let scale = (window.rem_size() * 0.875, ui_px(1., cx));
        if self.font.as_ref() != Some(&font) || self.scale != scale {
            self.font = Some(font.clone());
            self.scale = scale;
            self.widths.clear();
            self.last_rows = None;
        }
        if self
            .last_rows
            .as_ref()
            .is_some_and(|last| Arc::ptr_eq(last, rows))
        {
            return self.widest;
        }
        if self.widths.len() > TOPIC_WINDOW_SIZE * 2 {
            self.widths.clear();
        }
        // UniformList measures one representative row for its scroll width.
        // Pick the widest name in the bounded working set, ignoring inline
        // previews. Cache shaping across live snapshots and divider drags.
        self.widest = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let label = topic_label(&row.name);
                let text = if let Some(&width) = self.widths.get(label.as_ref()) {
                    width
                } else {
                    let run = TextRun {
                        len: label.len(),
                        font: font.clone(),
                        ..Default::default()
                    };
                    let width = window
                        .text_system()
                        .layout_line(&label, scale.0, &[run], None)
                        .width;
                    // A broker can send very long levels. Don't hold a second
                    // copy of those strings in the reusable width cache.
                    if label.len() <= 256 {
                        self.widths.insert(label.into_owned(), width);
                    }
                    width
                };
                let indent = topic_indent(row.depth, cx);
                let expander = if row.has_children {
                    ui_px(12., cx) + window.rem_size() * 0.25
                } else {
                    px(0.)
                };
                (index, text + indent + expander)
            })
            .max_by_key(|(_, width)| *width)
            .map_or(0, |(index, _)| index);
        self.last_rows = Some(rows.clone());
        self.widest
    }
}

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
        self.topic_widths = TopicWidths::default();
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
    fn topic_labels_keep_the_whole_level_and_render_line_breaks_inline() {
        let name = "用户设备-12345678901234567890".repeat(15);
        assert_eq!(topic_label(&format!("root/sub/{name}")), name);
        assert_eq!(topic_label("root/"), "(empty level)");
        assert_eq!(topic_label("root/first\r\nsecond"), "first\\r\\nsecond");
    }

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

//! Viewport-sized topic reads keep scrolling independent of the live poll.
use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use app_core::{Compression, ListPreviewKey, TOPIC_WINDOW_SIZE, TopicRow, TopicRows};
use domain::TopicId;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, Font, FontWeight, Hsla, IntoElement as _, MouseUpEvent,
    ParentElement as _, Pixels, Point, ScrollDelta, ScrollEvent, ScrollStrategy, Styled as _,
    TextRun, UniformListDecoration, UniformListScrollHandle, WeakEntity, Window,
    component::WindowExt as _, div, prelude::FluentBuilder as _, px, rgb,
};

use super::{
    Explorer,
    list_preview::{ListPreviews, PreviewList},
    ui_px,
};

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

#[derive(Clone, Copy)]
pub(super) struct TopicPress {
    id: TopicId,
    origin: Point<Pixels>,
}

impl TopicPress {
    pub(super) fn new(id: TopicId, origin: Point<Pixels>) -> Self {
        Self { id, origin }
    }

    pub(super) fn is_near(self, position: Point<Pixels>) -> bool {
        // Allow small pointer jitter without interpreting a drag as a click
        // on a row which has moved away from the pointer.
        (position - self.origin).magnitude() <= 4.
    }

    fn released_at(self, position: Point<Pixels>) -> Option<TopicId> {
        self.is_near(position).then_some(self.id)
    }
}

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

const ACTIVITY_DURATION: Duration = Duration::from_millis(500);
// A live poll runs every 500 ms. Start the pulse when the window observes the
// update, so a message arriving just after a poll still gets a full fade.
const ACTIVITY_FRESHNESS: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct TopicActivity(HashMap<TopicId, (SystemTime, Instant)>);

impl TopicActivity {
    pub(super) fn sync(&mut self, rows: &[TopicRow], received_now: SystemTime, now: Instant) {
        // Keep only recent activity in the bounded topic window. Replacing or
        // repainting the same rows must not restart an existing pulse.
        let mut next = HashMap::new();
        next.extend(rows.iter().filter_map(|row| {
            let received = row.last_received_at?;
            let age = received_now.duration_since(received).ok()?;
            let start = match self.0.get(&row.id).filter(|&&(at, _)| at == received) {
                Some(&(_, start))
                    if age < ACTIVITY_FRESHNESS
                        || now.saturating_duration_since(start) < ACTIVITY_DURATION =>
                {
                    start
                }
                None if age < ACTIVITY_FRESHNESS => now,
                _ => return None,
            };
            Some((row.id, (received, start)))
        }));
        self.0 = next;
    }

    fn age(&self, id: TopicId, selected: Option<TopicId>, now: Instant) -> Option<Duration> {
        if Some(id) == selected {
            return None;
        }
        let age = now.saturating_duration_since(self.0.get(&id)?.1);
        (age < ACTIVITY_DURATION).then_some(age)
    }

    pub(super) fn color(
        &self,
        id: TopicId,
        selected: Option<TopicId>,
        now: Instant,
        dark: bool,
    ) -> Option<Hsla> {
        let progress = self.age(id, selected, now)?.as_secs_f32() / ACTIVITY_DURATION.as_secs_f32();
        // Fade in, hold briefly, then fade out like the classic title highlight.
        let opacity = (progress * 4.).min(1.).min((1. - progress) * 2.);
        let tint: Hsla = rgb(if dark { 0x595585 } else { 0xc0c8c0 }).into();
        Some(tint.opacity(opacity))
    }
}

pub(super) fn topic_row_metadata(
    row: &TopicRow,
    preview: Option<&str>,
    muted: Hsla,
    activity: Option<Hsla>,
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
                    .h(ui_px(18., cx))
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(muted)
                    .when_some(activity, |d, tint| {
                        d.bg(tint).when(preview.is_none(), |d| {
                            d.rounded_tr(px(4.)).rounded_br(px(4.))
                        })
                    })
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
                    .pl_1()
                    .min_w_0()
                    .overflow_hidden()
                    .flex()
                    .h(ui_px(18., cx))
                    .items_center()
                    .text_size(ui_px(14., cx))
                    .when_some(activity, |d, tint| {
                        d.bg(tint).rounded_tr(px(4.)).rounded_br(px(4.))
                    })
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
        // Only painted rows can keep the fade running. UniformList also builds
        // a representative row for width measurement outside the viewport.
        if !cx.reduce_motion()
            && self.0.upgrade().is_some_and(|view| {
                let view = view.read(cx);
                view.settings.as_ref().is_none_or(|s| s.show_activity)
                    && view.snapshot.as_ref().is_some_and(|snapshot| {
                        let now = Instant::now();
                        visible.clone().any(|i| {
                            i.checked_sub(snapshot.topic_start)
                                .and_then(|i| snapshot.topics.get(i))
                                .is_some_and(|row| {
                                    view.topic_activity
                                        .age(row.id, view.selection.topic(), now)
                                        .is_some()
                                })
                        })
                    })
            })
        {
            window.request_animation_frame();
        }
        // GPUI reports the actual viewport for wheel, thumb, keyboard, and resize
        // alike. Defer the update until layout is done; never fetch during painting.
        let should_load = self.0.upgrade().is_some_and(|view| {
            let view = view.read(cx);
            view.topic_window_needed(&visible).is_some()
                || !view.missing_topic_previews(&visible).is_empty()
        });
        if should_load {
            let view = self.0.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |view, cx| {
                    if let Some(start) = view.topic_window_needed(&visible) {
                        view.load_topic_window(start, window, cx);
                    } else {
                        let keys = view.missing_topic_previews(&visible);
                        ListPreviews::load(PreviewList::Topics, view, keys, cx);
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
    pub(super) fn activate_topic_row(
        &mut self,
        id: TopicId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing || self.tree_collapsed || window.has_active_dialog(cx) {
            return;
        }
        let Some(row) = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.topics.iter().find(|row| row.id == id))
        else {
            return;
        };
        let has_children = row.has_children;
        self.tree_focus.focus(window, cx);
        self.select_topic(id, window, cx);
        // The whole row, including its triangle and metadata, toggles once.
        if has_children {
            self.change_topic_expansion(id, None, cx);
        }
    }

    pub(super) fn finish_topic_press(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // GPUI cancels a row's click if a live sort moves its hitbox between
        // press and release. Keep the pressed ID instead of resolving the
        // row currently under the pointer. A viewport reset drops the press.
        if let Some(id) = self
            .topic_press
            .take()
            .and_then(|press| press.released_at(event.position))
        {
            self.activate_topic_row(id, window, cx);
        }
    }

    fn topic_summary_key(&self, row: &TopicRow) -> Option<ListPreviewKey> {
        let original = row.preview.as_deref()?;
        let compression = self.topic_compression(&row.name);
        if original.is_empty() || (compression == Compression::Original && !original.ends_with('…'))
        {
            return None;
        }
        // Complete, printable messages already have their final Auto preview.
        // A shortened prefix may look like text even when the full input isn't.
        if compression == Compression::Auto
            && !original.starts_with("[binary: ")
            && !original.ends_with('…')
        {
            return None;
        }
        Some(ListPreviewKey {
            message: row.preview_message?,
            compression,
        })
    }

    pub(super) fn topic_summary<'a>(&'a self, row: &'a TopicRow) -> Option<&'a str> {
        self.topic_summary_key(row)
            .and_then(|key| self.tree_previews.get(key).flatten())
            .or(row.preview.as_deref())
    }

    fn missing_topic_previews(&self, visible: &Range<usize>) -> Vec<ListPreviewKey> {
        if self.tree_collapsed || self.editing {
            return Vec::new();
        }
        let Some(snapshot) = &self.snapshot else {
            return Vec::new();
        };
        self.tree_previews.missing(visible.clone().filter_map(|i| {
            let row = snapshot.topics.get(i.checked_sub(snapshot.topic_start)?)?;
            self.topic_summary_key(row)
        }))
    }

    pub(super) fn topic_wheel(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.topic_press = None;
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
        self.topic_press = None;
        self.wheel_motion = None;
        self.topic_activity = TopicActivity::default();
        self.tree_previews.clear();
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
        let reveal = search
            .is_empty()
            .then_some(self.selection.topic())
            .flatten();
        self.search = search;
        self.tree_collapsed = false;
        self.reset_topic_viewport();
        self.revision = self.revision.wrapping_add(1);
        self.history_loading = false;
        self.history_cursor = None;
        // Search and clear the filter without waiting for the live-data timer.
        if let (Some(core), Some(connection), Some(topic)) =
            (self.core.clone(), self.selected_connection, reveal)
        {
            let generation = self.tree_generation;
            self.tree_window_pending = true;
            cx.spawn_in(window, async move |view, cx| {
                let result = core.reveal_topic(connection, topic).await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.tree_generation != generation {
                        return;
                    }
                    this.tree_window_pending = false;
                    match result {
                        Ok((index, rows)) if this.selection.topic() == Some(topic) => {
                            this.apply_topic_window(rows);
                            // Do not reselect: preserve the user's Value and History state.
                            this.list_scroll
                                .scroll_to_item(index, ScrollStrategy::Nearest);
                        }
                        _ => this.load_topic_window(0, window, cx),
                    }
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.load_topic_window(0, window, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_topic_window(&mut self, rows: TopicRows) {
        if let Some(snapshot) = &mut self.snapshot {
            if let Some(row) = rows
                .rows
                .iter()
                .find(|row| Some(row.id) == self.selection.topic())
            {
                self.selection.set_topic_stats(Some(row.into()));
            }
            self.topic_activity
                .sync(&rows.rows, SystemTime::now(), Instant::now());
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
    use gpui_kit::point;

    #[test]
    fn stationary_release_targets_the_pressed_topic_after_a_reorder() {
        let first_row = point(px(60.), px(115.));
        let target = TopicId(24);
        let press = TopicPress::new(target, first_row);

        // A new row above the original topic changes the row at first_row,
        // but a release at that position still activates the saved ID.
        assert_eq!(press.released_at(first_row), Some(target));
        assert_eq!(
            press.released_at(point(px(62.), px(116.))),
            Some(target),
            "small pointer jitter must not cancel the click"
        );
        assert_eq!(
            press.released_at(point(px(60.), px(135.))),
            None,
            "moving to another row is not a stationary release"
        );
    }

    #[test]
    fn activity_fades_from_the_first_snapshot_and_does_not_restart_on_refresh() {
        let first_poll = Instant::now();
        let wall_time = SystemTime::UNIX_EPOCH + Duration::from_secs(2);
        let mut row = TopicRow {
            id: TopicId(1),
            name: "telemetry".into(),
            count: 1,
            subtopics: 1,
            subtree_messages: 1,
            last_received_at: Some(wall_time - Duration::from_millis(470)),
            preview: None,
            preview_message: None,
            depth: 0,
            has_children: true,
            expanded: false,
        };
        let mut activity = TopicActivity::default();
        activity.sync(std::slice::from_ref(&row), wall_time, first_poll);
        let id = row.id;
        let color = |activity: &TopicActivity, ms| {
            activity.color(id, None, first_poll + Duration::from_millis(ms), false)
        };
        assert_eq!(color(&activity, 0).unwrap().a, 0.);
        let peak = color(&activity, 180).unwrap().a;
        assert!(color(&activity, 65).unwrap().a < peak);
        assert!(color(&activity, 375).unwrap().a < peak);
        assert!(
            activity
                .color(
                    row.id,
                    Some(row.id),
                    first_poll + Duration::from_millis(180),
                    false
                )
                .is_none()
        );

        let refresh = Duration::from_millis(380);
        let before = color(&activity, 380);
        activity.sync(
            std::slice::from_ref(&row),
            wall_time + refresh,
            first_poll + refresh,
        );
        assert_eq!(color(&activity, 380), before);
        assert!(color(&activity, 500).is_none());

        row.last_received_at = Some(wall_time - ACTIVITY_FRESHNESS);
        activity.sync(&[row], wall_time, first_poll);
        assert!(color(&activity, 180).is_none());
    }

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

//! Keyboard navigation and semantic helpers shared by the native workspace.

use super::*;

gpui_kit::actions!(
    accessibility,
    [
        FocusSearch,
        FocusTopics,
        FocusPublish,
        FocusNextRegion,
        FocusPreviousRegion,
        OpenPreferences,
        OpenConnections
    ]
);

pub(super) fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-f"
            } else {
                "ctrl-f"
            },
            FocusSearch,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-l"
            } else {
                "ctrl-l"
            },
            FocusTopics,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-shift-p"
            } else {
                "ctrl-shift-p"
            },
            FocusPublish,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-,"
            } else {
                "ctrl-,"
            },
            OpenPreferences,
            None,
        ),
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-o"
            } else {
                "ctrl-o"
            },
            OpenConnections,
            None,
        ),
        KeyBinding::new("f6", FocusNextRegion, None),
        KeyBinding::new("shift-f6", FocusPreviousRegion, None),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TreeCommand {
    Select(usize),
    Expand(usize, bool),
    None,
}

/// Navigate the visible preorder rather than treating every row as a Tab stop.
/// Depth identifies parents even for empty MQTT levels and filtered trees.
pub(super) fn tree_command(
    rows: &[app_core::TopicRow],
    current: Option<usize>,
    key: &str,
) -> TreeCommand {
    if rows.is_empty() {
        return TreeCommand::None;
    }
    let index = current.unwrap_or(0).min(rows.len() - 1);
    match key {
        "up" => TreeCommand::Select(if current.is_none() {
            0
        } else {
            index.saturating_sub(1)
        }),
        "down" => TreeCommand::Select(if current.is_none() {
            0
        } else {
            (index + 1).min(rows.len() - 1)
        }),
        "home" => TreeCommand::Select(0),
        "end" => TreeCommand::Select(rows.len() - 1),
        "enter" | "space" if rows[index].has_children => {
            TreeCommand::Expand(index, !rows[index].expanded)
        }
        "enter" | "space" => TreeCommand::Select(index),
        "right" if rows[index].has_children && !rows[index].expanded => {
            TreeCommand::Expand(index, true)
        }
        "right"
            if rows
                .get(index + 1)
                .is_some_and(|next| next.depth > rows[index].depth) =>
        {
            TreeCommand::Select(index + 1)
        }
        "left" if rows[index].has_children && rows[index].expanded => {
            TreeCommand::Expand(index, false)
        }
        "left" => (0..index)
            .rev()
            .find(|&i| rows[i].depth < rows[index].depth)
            .map(TreeCommand::Select)
            .unwrap_or(TreeCommand::None),
        _ => TreeCommand::None,
    }
}

impl Explorer {
    pub(super) fn focus_topics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing || window.has_active_dialog(cx) {
            return;
        }
        self.tree_focus.focus(window, cx);
        if let Some(index) = self.snapshot.as_ref().and_then(|s| {
            s.topics
                .iter()
                .position(|row| Some(row.id) == self.selection.topic())
                .map(|i| s.topic_start + i)
        }) {
            self.list_scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    pub(super) fn tree_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.topic_press = None;
        self.wheel_motion = None;
        if self.tree_collapsed {
            if matches!(key, "right" | "enter" | "space" | "down" | "home" | "end") {
                self.tree_collapsed = false;
                cx.notify();
            }
            return;
        }
        let Some(snapshot) = &self.snapshot else {
            return;
        };
        let current = snapshot
            .topics
            .iter()
            .position(|row| Some(row.id) == self.selection.topic());
        let start = snapshot.topic_start;
        let end = start + snapshot.topics.len();
        let jump = match key {
            "home" => Some(0),
            "end" if snapshot.topic_total > 0 => Some(snapshot.topic_total - 1),
            "up" if current == Some(0) && start > 0 => Some(start - 1),
            "down"
                if current == snapshot.topics.len().checked_sub(1)
                    && current.is_some()
                    && end < snapshot.topic_total =>
            {
                Some(end)
            }
            "right"
                if current.is_some_and(|i| i + start + 1 == end && snapshot.topics[i].expanded)
                    && end < snapshot.topic_total =>
            {
                Some(end)
            }
            _ => None,
        };
        self.tree_jump = jump;
        if jump.is_some() {
            self.finish_tree_jump(window, cx);
            cx.notify();
            return;
        }
        match tree_command(&snapshot.topics, current, key) {
            TreeCommand::Select(index) => {
                let id = snapshot.topics[index].id;
                self.list_scroll
                    .scroll_to_item(start + index, ScrollStrategy::Nearest);
                self.select_topic(id, window, cx);
                cx.notify();
            }
            TreeCommand::Expand(index, expanded) => {
                let id = snapshot.topics[index].id;
                if self.selection.topic() != Some(id) {
                    self.select_topic(id, window, cx);
                }
                self.set_topic_expanded(id, expanded, cx);
            }
            TreeCommand::None => {}
        }
    }

    pub(super) fn set_topic_expanded(
        &mut self,
        id: TopicId,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        self.change_topic_expansion(id, Some(expanded), cx);
    }

    pub(super) fn change_topic_expansion(
        &mut self,
        id: TopicId,
        expanded: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let (Some(core), Some(connection)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        let search = self.search.clone();
        self.tree_request = self.tree_request.wrapping_add(1);
        self.tree_expanding = true;
        self.tree_jump = None;
        let request = self.tree_request;
        let generation = self.tree_generation;
        let start = self.snapshot.as_ref().map_or(0, |s| s.topic_start);
        let measure = std::env::var_os(app_core::TOPIC_TIMING_ENV).is_some();
        let clicked = measure.then(std::time::Instant::now);
        cx.spawn(async move |view, cx| {
            let requested = clicked.map(|_| std::time::Instant::now());
            let result = core
                .expand_filtered_topic_rows_at(connection, id, expanded, start, search)
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.tree_generation != generation || this.tree_request != request {
                    return;
                }
                this.tree_expanding = false;
                this.expansion_timing = clicked.zip(requested).map(|(clicked, requested)| {
                    eprintln!(
                        "topic-perf ui spawn_us={} reply_us={}",
                        requested.duration_since(clicked).as_micros(),
                        requested.elapsed().as_micros()
                    );
                    std::time::Instant::now()
                });
                match result {
                    Ok(result) => this.apply_topic_window(result),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn cycle_region(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Respect dialogs and the editor's focus trap. F6 never escapes a modal.
        if self.editing || window.has_active_dialog(cx) {
            return;
        }
        let mut regions = vec![self.fields.search.focus_handle(cx), self.tree_focus.clone()];
        let value = self.value_focus(cx);
        if let Some(focus) = value.clone() {
            regions.push(focus);
        }
        let publish_topic = self.fields.topic.focus_handle(cx);
        let publish_payload = self.fields.payload.focus_handle(cx);
        regions.extend([
            publish_topic.clone(),
            publish_payload.clone(),
            self.status_focus.clone(),
        ]);
        let current = regions
            .iter()
            .position(|focus| focus.contains_focused(window, cx));
        let next = if backwards {
            current.map_or(regions.len() - 1, |i| {
                (i + regions.len() - 1) % regions.len()
            })
        } else {
            current.map_or(0, |i| (i + 1) % regions.len())
        };
        let target = regions[next].clone();
        if value.as_ref() == Some(&target) {
            self.value_open = true;
            self.detail_scroll
                .scroll_to_top_of_item(super::sidebar_ui::VALUE_CARD_INDEX);
        } else if target == publish_topic || target == publish_payload {
            self.publish_open = true;
            self.detail_scroll
                .scroll_to_top_of_item(super::sidebar_ui::PUBLISH_CARD_INDEX);
        }
        // Collapsed editors must be rendered before their focus handles can
        // participate in the window's focus tree.
        cx.on_next_frame(window, move |_, window, cx| target.focus(window, cx));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{TreeCommand, tree_command};
    use app_core::TopicRow;
    use domain::TopicId;

    fn row(id: u64, depth: usize, children: bool, expanded: bool) -> TopicRow {
        TopicRow {
            id: TopicId(id),
            name: format!("topic/{id}"),
            count: 0,
            subtopics: 0,
            subtree_messages: 0,
            last_received_at: None,
            preview: None,
            preview_message: None,
            depth,
            has_children: children,
            expanded,
        }
    }

    #[test]
    fn tree_navigation_respects_hierarchy_and_visible_boundaries() {
        let rows = [
            row(1, 0, true, true),
            row(2, 1, true, false),
            row(3, 1, false, false),
            row(4, 0, false, false),
        ];
        assert_eq!(tree_command(&rows, None, "down"), TreeCommand::Select(0));
        assert_eq!(tree_command(&rows, Some(0), "up"), TreeCommand::Select(0));
        assert_eq!(
            tree_command(&rows, Some(0), "right"),
            TreeCommand::Select(1)
        );
        assert_eq!(
            tree_command(&rows, Some(1), "right"),
            TreeCommand::Expand(1, true)
        );
        assert_eq!(tree_command(&rows, Some(2), "left"), TreeCommand::Select(0));
        assert_eq!(
            tree_command(&rows, Some(0), "left"),
            TreeCommand::Expand(0, false)
        );
        assert_eq!(tree_command(&rows, Some(3), "down"), TreeCommand::Select(3));
        assert_eq!(tree_command(&rows, Some(1), "end"), TreeCommand::Select(3));
        assert_eq!(tree_command(&rows, Some(3), "home"), TreeCommand::Select(0));
        assert_eq!(tree_command(&[], None, "down"), TreeCommand::None);
        assert_eq!(
            tree_command(&rows, Some(99), "enter"),
            TreeCommand::Select(3)
        );
    }
}

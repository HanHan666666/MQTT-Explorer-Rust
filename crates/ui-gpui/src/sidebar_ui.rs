//! The stacked Topic, Value and Publish panels and shared sidebar layout.

use super::*;
mod publish;
mod topic;
mod value;
use app_core::{Compression, CompressionError, ValueFallback, ValueSource, codecs};
use button_ui::{ButtonPalette, TEAL};
use gpui_kit::component::{
    Icon,
    button::ButtonRounded,
    diff::{Diff, DiffHunkSeparator},
    input::{Copy, SelectAll},
    menu::PopupMenu,
    theme::Theme,
};

pub(super) const VALUE_CARD_INDEX: usize = 1;
pub(super) const PUBLISH_CARD_INDEX: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyTarget {
    Topic(selection::TopicRevision),
    Value(selection::ValueRevision, MessageId),
    Agent(&'static str, selection::TopicRevision),
}

pub(super) fn card(id: &'static str, label: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label)
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .bg(cx.theme().background)
        .border_b_1()
        .border_color(cx.theme().border)
}

/// Use a real disclosure control for keyboard and screen-reader activation.
/// Header tools are siblings, so using Copy or Delete never folds the card.
pub(super) fn card_header(
    id: &'static str,
    title: &'static str,
    open: bool,
    toggle: fn(&mut Explorer, &mut Context<Explorer>),
    tools: impl IntoIterator<Item = AnyElement>,
    cx: &mut Context<Explorer>,
) -> Div {
    let on_click =
        move |this: &mut Explorer, _: &ClickEvent, _: &mut Window, cx: &mut Context<Explorer>| {
            toggle(this, cx);
            cx.notify();
        };
    div()
        .flex()
        .items_center()
        .px(ui_px(24., cx))
        .h(ui_px(if open { 68. } else { 48. }, cx))
        .gap(ui_px(6., cx))
        .child(
            div()
                .id((id, 0usize))
                .role(Role::Button)
                .aria_label(title)
                .aria_expanded(open)
                .focusable()
                .tab_stop(true)
                .cursor_pointer()
                .focus(|d| d.bg(rgba(0x335c6730)))
                .h_full()
                .flex()
                .items_center()
                .text_size(ui_px(15., cx))
                .child(title)
                .on_click(cx.listener(on_click)),
        )
        .children(tools)
        .child(
            div()
                .id((id, 1usize))
                .h_full()
                .flex()
                .flex_1()
                .justify_end()
                .items_center()
                .cursor_pointer()
                .text_color(cx.theme().muted_foreground)
                .on_click(cx.listener(on_click))
                .child(
                    Icon::new(if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    })
                    .size(ui_px(18., cx)),
                ),
        )
}

pub(super) fn icon_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    cx: &App,
) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .icon(icon)
        .accessibility_label(label)
        .tooltip(label)
        .w(ui_px(30., cx))
        .h(ui_px(30., cx))
}

fn editor_surface(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().muted
    } else {
        rgb(0xf6f6f6).into()
    }
}

fn gutter_surface(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        cx.theme().border
    } else {
        rgb(0xe8e8e8).into()
    }
}

/// Let the editor paint its own gutter and caret row. Putting a strip beside
/// it would create two gutters and would misalign the highlight when scrolling.
pub(super) fn sync_editor_palette(cx: &mut App) {
    let gutter = Some(gutter_surface(cx));
    let active = Some(if cx.theme().is_dark() {
        rgb(0x34404c).into()
    } else {
        rgb(0xdfe4ee).into()
    });
    let current = &cx.theme().highlight_theme.style;
    if current.editor_gutter_background != gutter || current.editor_active_line != active {
        Theme::update(cx, |theme| {
            let style = &mut std::sync::Arc::make_mut(&mut theme.highlight_theme).style;
            style.editor_gutter_background = gutter;
            style.editor_active_line = active;
        });
    }
}

fn history_bar(
    id: &'static str,
    label: &'static str,
    open: bool,
    count: usize,
    truncated: bool,
    toggle: fn(&mut Explorer, &mut Context<Explorer>),
    cx: &mut Context<Explorer>,
) -> Stateful<Div> {
    let accessible_count = if truncated {
        format!("at least {count} entries")
    } else {
        format!("{count} entries")
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(format!("{label}, {accessible_count}"))
        .aria_expanded(open)
        .focusable()
        .tab_stop(true)
        .flex()
        .flex_1()
        .min_w_0()
        .h(ui_px(24., cx))
        .items_center()
        .gap(ui_px(6., cx))
        .pl(ui_px(3., cx))
        .cursor_pointer()
        .text_size(ui_px(14., cx))
        .hover(|d| d.bg(cx.theme().border))
        .focus(|d| d.bg(rgba(0x335c6730)))
        .child(if open { "▾" } else { "▸" })
        .child("History")
        .when(!open && count > 0, |d| {
            d.child(
                div()
                    .h(ui_px(18., cx))
                    .min_w(ui_px(18., cx))
                    .px(ui_px(4., cx))
                    .rounded_full()
                    .bg(rgb(TEAL))
                    .text_color(rgb(0xffffff))
                    .text_size(ui_px(11., cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(if truncated {
                        format!("{count}+")
                    } else {
                        count.to_string()
                    }),
            )
        })
        .on_click(cx.listener(move |this, _, _, cx| {
            toggle(this, cx);
            cx.notify();
        }))
}

impl Explorer {
    pub(super) fn show_copy_feedback(&mut self, target: CopyTarget, cx: &mut Context<Self>) {
        let reset = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = view.update(cx, |this, cx| {
                this.copy_feedback = None;
                cx.notify();
            });
        });
        self.copy_feedback = Some((target, reset));
        cx.notify();
    }

    pub(super) fn recently_copied(&self, target: CopyTarget) -> bool {
        self.copy_feedback
            .as_ref()
            .is_some_and(|(copied, _)| *copied == target)
    }

    fn sidebar_copy_button(
        &self,
        id: &'static str,
        target: Option<CopyTarget>,
        label: &'static str,
        copied_label: &'static str,
        cx: &App,
    ) -> Button {
        let copied = target.is_some_and(|target| self.recently_copied(target));
        icon_button(
            id,
            if copied {
                IconName::Check
            } else {
                IconName::Copy
            },
            if copied { copied_label } else { label },
            cx,
        )
        .disabled(target.is_none())
    }

    pub(super) fn value_focus(&self, cx: &App) -> Option<FocusHandle> {
        if self.selection.message().is_some() {
            if self.value_comparison.diff_lines().is_some() {
                return Some(self.value_comparison.model.focus_handle(cx));
            }
            if self.history.rows.iter().any(|message| {
                self.selection.message() == Some(message.id) && message.payload_len > 0
            }) {
                return Some(self.fields.preview.focus_handle(cx));
            }
        }
        None
    }

    pub(super) fn detail_sidebar(
        &mut self,
        width: Pixels,
        connected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scrollbar = self.detail_scroll.clone();
        let topic = self.topic_details(connected, cx);
        let value = self.value_details(connected, cx);
        let publish = self.publish_details(cx);
        let stats = self.stats_panel(cx);
        div()
            .w(width)
            .h_full()
            .min_w_0()
            .flex_shrink_0()
            .relative()
            .overflow_hidden()
            .bg(cx.theme().muted)
            .child(
                div()
                    .id("detail-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&scrollbar)
                    .flex()
                    .flex_col()
                    .gap(ui_px(14., cx))
                    .pr(px(12.))
                    .child(topic)
                    .child(value)
                    .child(publish)
                    .child(stats),
            )
            .child(
                Scrollbar::vertical(&scrollbar)
                    .mode(ScrollbarMode::Always)
                    .styles(|style| style.track(|track| track.width(px(12.)))),
            )
            .into_any_element()
    }
}

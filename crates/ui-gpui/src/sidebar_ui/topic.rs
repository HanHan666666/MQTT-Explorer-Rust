use super::*;

impl Explorer {
    pub(super) fn topic_details(&self, connected: bool, cx: &mut Context<Self>) -> AnyElement {
        let path = self.selection.topic_path();
        let copy = (!path.is_empty()).then_some(CopyTarget::Topic(self.selection.topic_revision()));
        let tools = self
            .copy_for_ai_button("copy-ai-topic", cx)
            .map(IntoElement::into_any_element)
            .into_iter()
            .chain([
                self.sidebar_copy_button("copy-topic", copy, "Copy topic", "Topic copied", cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let path = this.selection.topic_path();
                        if !path.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(path.to_owned()));
                            this.show_copy_feedback(
                                CopyTarget::Topic(this.selection.topic_revision()),
                                cx,
                            );
                        }
                    }))
                    .into_any_element(),
                icon_button(
                    "clear-retained-topic",
                    IconName::Trash,
                    "Clear retained topic",
                    cx,
                )
                .disabled(
                    path.is_empty()
                        || !connected
                        || self.retained_clear_pending()
                        || self.clearing_all_history,
                )
                .on_click(
                    cx.listener(|this, _, window, cx| this.confirm_clear_retained(window, cx)),
                )
                .into_any_element(),
            ]);
        card("topic-details", "Selected topic", cx)
            .child(card_header(
                "topic-panel",
                "Topic",
                self.topic_open,
                |this, _| this.topic_open = !this.topic_open,
                tools,
                cx,
            ))
            .when_some(
                self.retained_clear.as_ref().filter(|clear| {
                    Some(clear.connection) == self.selected_connection
                        && clear.topic.as_str() == path
                }),
                |card, clear| {
                    card.child(
                        div()
                            .id("retained-clear-status")
                            .role(Role::Status)
                            .a11y_synthetic_children(|builder| {
                                builder
                                    .parent_node()
                                    .set_live(gpui_kit::accesskit::Live::Polite);
                            })
                            .px(ui_px(24., cx))
                            .py_2()
                            .bg(cx.theme().muted)
                            .text_sm()
                            .child(clear.status()),
                    )
                },
            )
            .when(self.topic_open, |d| {
                let chunks = breadcrumb_parts(path);
                d.child(
                    div()
                        .id("topic-path")
                        .min_h(ui_px(65., cx))
                        .px(ui_px(24., cx))
                        .pt(ui_px(12., cx))
                        .pb(ui_px(22., cx))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(ui_px(4., cx))
                        .when(self.selection.topic().is_some(), |d| {
                            d.children(chunks.into_iter().enumerate().map(
                                |(index, (part, end))| {
                                    let path = path[..end].to_owned();
                                    let label = if part.is_empty() { " " } else { part };
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(ui_px(4., cx))
                                        .max_w_full()
                                        .min_w_0()
                                        .when(index > 0, |d| {
                                            d.child(div().flex_shrink_0().child("/"))
                                        })
                                        .child(
                                            ButtonPalette::teal()
                                                .button(("topic-crumb", index), cx)
                                                .compact()
                                                .min_w(ui_px(28., cx))
                                                .max_w_full()
                                                .min_h(ui_px(28., cx))
                                                .h_auto()
                                                .px(ui_px(5., cx))
                                                .py(ui_px(4., cx))
                                                .rounded_sm()
                                                .shadow_sm()
                                                .label(label.to_owned())
                                                .accessibility_label(if path.is_empty() {
                                                    "Select empty topic level".to_owned()
                                                } else {
                                                    format!("Select topic: {path}")
                                                })
                                                .tooltip(path.clone())
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.select_topic_path(
                                                            path.clone(),
                                                            window,
                                                            cx,
                                                        )
                                                    },
                                                )),
                                        )
                                },
                            ))
                        }),
                )
            })
            .into_any_element()
    }
}

/// Keep MQTT's empty segments and byte offsets intact for breadcrumb clicks.
/// On deeply nested paths, retain the first and final levels without building
/// thousands of buttons or repeatedly splitting the path for each prefix.
fn breadcrumb_parts(path: &str) -> Vec<(&str, usize)> {
    let mut end = 0;
    let mut chunks = path.split('/').map(|part| {
        end += part.len();
        let result = (part, end);
        end += 1;
        result
    });
    let mut parts: Vec<_> = chunks.by_ref().take(63).collect();
    if let Some(last) = chunks.last() {
        parts.push(last);
    }
    parts
}

use super::*;
use crate::time_ui::{TIME_FORMATS, format_name};
use gpui_kit::component::{
    button::{ButtonVariant, ButtonVariants as _},
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
};

impl Explorer {
    pub(super) fn settings_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        use app_core::config::{ThemeMode, TopicOrder};

        let settings = self.settings.clone().unwrap_or_default();
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let background = cx.theme().background;
        let foreground = cx.theme().foreground;
        let auto_expand = match settings.auto_expand_limit {
            0 => "First level only".to_string(),
            1_000_000 => "All".to_string(),
            n => format!("≤ {n} topics"),
        };
        let topic_order = match settings.topic_order {
            TopicOrder::Default => "default",
            TopicOrder::Alphabetical => "a-z",
            TopicOrder::Messages => "messages",
            TopicOrder::Topics => "topics",
        };
        let time_format = format_name(settings.time_format);
        let auto_view = cx.weak_entity();
        let order_view = cx.weak_entity();
        let time_view = cx.weak_entity();
        let selected_auto = settings.auto_expand_limit;
        let selected_order = settings.topic_order;
        let selected_time = settings.time_format;

        div()
            .id("settings-region")
            .role(Role::Group)
            .aria_label("Settings")
            .w(ui_px(300., cx))
            .h_full()
            .flex()
            .flex_col()
            .bg(background)
            .text_color(foreground)
            .border_r_1()
            .border_color(border)
            .child(
                div()
                    .h(ui_px(64., cx))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(border)
                    .child(
                        Button::new("close-settings")
                            .track_focus(&self.settings_focus)
                            .ghost()
                            .icon(IconName::ChevronRight)
                            .accessibility_label("Close settings")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(window,cx);
                            })),
                    )
                    .child(div().text_xl().child("Settings")),
            )
            .child(
                div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .p_2()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("Auto Expand"),
                            )
                            .child(
                                div().w(ui_px(150., cx)).border_b_1().border_color(muted).child(
                                    Button::new("auto-expand")
                                        .disabled(self.preferences_pending)
                                        .ghost()
                                        .w_full()
                                        .child(div().w_full().flex().justify_between()
                                            .child(auto_expand.clone())
                                            .child("▾"))
                                        .accessibility_label(format!("Auto Expand: {auto_expand}"))
                                        .dropdown_menu(move |menu, _, cx| {
                                            [("First level only", 0), ("≤ 2 topics", 2), ("≤ 5 topics", 5),
                                             ("≤ 15 topics", 15), ("≤ 30 topics", 30), ("All", 1_000_000)]
                                                .into_iter().fold(menu.min_w(ui_px(150., cx)), |menu, (label, value)| {
                                                    let view = auto_view.clone();
                                                    menu.item(PopupMenuItem::new(label).checked(selected_auto == value)
                                                        .on_click(move |_, _, cx| {
                                                            let _ = view.update(cx, |this, cx| {
                                                                if let Some(settings) = &mut this.settings {
                                                                    settings.auto_expand_limit = value;
                                                                    this.persist_preferences(cx);
                                                                }
                                                            });
                                                        }))
                                                })
                                        }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .p_2()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("Topic Order"),
                            )
                            .child(
                                div().w(ui_px(150., cx)).border_b_1().border_color(muted).child(
                                    Button::new("topic-order")
                                        .disabled(self.preferences_pending)
                                        .ghost()
                                        .w_full()
                                        .child(div().w_full().flex().justify_between()
                                            .child(topic_order)
                                            .child("▾"))
                                        .accessibility_label(format!("Topic Order: {topic_order}"))
                                        .dropdown_menu(move |menu, _, cx| {
                                            [("default", TopicOrder::Default), ("a-z", TopicOrder::Alphabetical),
                                             ("messages", TopicOrder::Messages), ("topics", TopicOrder::Topics)]
                                                .into_iter().fold(menu.min_w(ui_px(150., cx)), |menu, (label, value)| {
                                                    let view = order_view.clone();
                                                    menu.item(PopupMenuItem::new(label).checked(selected_order == value)
                                                        .on_click(move |_, _, cx| {
                                                            let _ = view.update(cx, |this, cx| {
                                                                if let Some(settings) = &mut this.settings {
                                                                    settings.topic_order = value;
                                                                    this.persist_preferences(cx);
                                                                }
                                                            });
                                                        }))
                                                })
                                        }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .p_2()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .text_sm()
                                    .text_color(muted)
                                    .child("Time Locale"),
                            )
                            .child(
                                div().w(ui_px(150., cx)).border_b_1().border_color(muted).child(
                                    Button::new("time-locale")
                                        .disabled(self.preferences_pending)
                                        .ghost()
                                        .w_full()
                                        .child(div().w_full().flex().justify_between()
                                            .child(time_format)
                                            .child("▾"))
                                        .accessibility_label(format!("Time Locale: {time_format}"))
                                        .dropdown_menu(move |menu, _, cx| {
                                            // Use the same instant in every example so the formats are easy to compare.
                                            let now = std::time::SystemTime::now();
                                            TIME_FORMATS.into_iter().fold(
                                                menu.min_w(ui_px(150., cx)).scrollable(true),
                                                |menu, (value, label)| {
                                                    let view = time_view.clone();
                                                    let label = format!("{label}  ·  {}", display_time(now, value));
                                                    menu.item(PopupMenuItem::new(label).checked(selected_time == value)
                                                        .on_click(move |_, _, cx| {
                                                            let _ = view.update(cx, |this, cx| {
                                                                if let Some(settings) = &mut this.settings {
                                                                    settings.time_format = value;
                                                                    this.persist_preferences(cx);
                                                                }
                                                            });
                                                        }))
                                                })
                                        }),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_sm().text_color(muted).child("Show Activity"))
                            .child(
                                Switch::new("show-activity")
                                    .disabled(self.preferences_pending)
                                    .checked(settings.show_activity)
                                    .color(rgb(0x335c67))
                                    .accessibility_label("Show Activity")
                                    .tooltip("Topics blink when a new message arrives")
                                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                                        if let Some(settings) = &mut this.settings {
                                            settings.show_activity = *value;
                                            this.persist_preferences(cx);
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_sm().text_color(muted).child("Quick Preview"))
                            .child(
                                Switch::new("quick-preview")
                                    .disabled(self.preferences_pending)
                                    .checked(settings.quick_preview)
                                    .color(rgb(0x335c67))
                                    .accessibility_label("Quick Preview")
                                    .tooltip("Select topics on mouse over")
                                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                                        if let Some(settings) = &mut this.settings {
                                            settings.quick_preview = *value;
                                            this.persist_preferences(cx);
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_sm().text_color(muted).child("Dark Mode"))
                            .child(
                                Switch::new("dark-mode")
                                    .disabled(self.preferences_pending)
                                    .checked(settings.theme == ThemeMode::Dark)
                                    .color(rgb(0x335c67))
                                    .accessibility_label("Dark Mode")
                                    .tooltip("Enable dark theme")
                                    .on_change(cx.listener(|this, value: &bool, _, cx| {
                                        if let Some(settings) = &mut this.settings {
                                            settings.theme = if *value {
                                                ThemeMode::Dark
                                            } else {
                                                ThemeMode::Light
                                            };
                                            this.persist_preferences(cx);
                                        }
                                    })),
                            ),
                    )
                    .child(
                        div().border_t_1().border_color(border).p_2().flex().flex_col().gap_1()
                            .child(Button::new("reset-pane-sizes").ghost().label("Reset pane sizes").on_click(cx.listener(|this,_,_,cx|{this.split_fraction=0.6;this.chart_fraction=0.42;cx.notify();})))
                            .child(Button::new("settings-charts-toggle").ghost().label(self.charts_toggle_label()).on_click(cx.listener(|this, _, _, cx| this.toggle_charts(cx))))
                            .child(Button::new("clear-local-history").ghost().label("Clear connection history").disabled(self.selected_connection.is_none()).on_click(cx.listener(|this,_,window,cx|this.confirm_clear(false,window,cx))))
                            .child(
                                Button::new("clear-all-history")
                                    .ghost()
                                    .icon(IconName::Trash)
                                    .label(if self.clearing_all_history {
                                        "Clearing local history…"
                                    } else {
                                        "Clear all history"
                                    })
                                    .disabled(self.core.is_none() || self.clearing_all_history)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_clear_all_history(window, cx);
                                    })),
                            )
                    )
                    .child(
                        div().border_t_1().border_color(border).px_2().pt_2().child(
                            Button::new("storage-settings")
                                .ghost()
                                .label(if self.storage_settings_open {
                                    "▾  Storage"
                                } else {
                                    "▸  Storage"
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.storage_settings_open = !this.storage_settings_open;
                                    cx.notify();
                                })),
                        ),
                    )
                    .when(self.storage_settings_open, |d| {
                        d.child(
                            div()
                                .p_2()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .when(self.snapshot.as_ref().is_some_and(|s| s.memory_profile == app_core::MemoryProfile::Compact), |d| {
                                    let bytes = app_core::MemoryProfile::Compact.hot_bytes(&settings);
                                    let limit = if bytes.is_multiple_of(1024 * 1024) {
                                        format!("{} MiB", bytes / (1024 * 1024))
                                    } else {
                                        format!("{bytes} bytes")
                                    };
                                    d.child(div().text_sm().text_color(muted).child(format!("Compact mode · Hot cache limit {limit}")))
                                })
                                .child(div().text_sm().child("Hot payload budget (bytes)"))
                                .child(
                                    Input::new(&self.fields.hot_limit)
                                        .aria_label("Hot budget bytes"),
                                )
                                .child(div().text_sm().child("Archive quota (bytes)"))
                                .child(
                                    Input::new(&self.fields.archive_limit)
                                        .aria_label("Archive quota bytes"),
                                )
                                .child(
                                    Button::new("save-storage-settings")
                                        .disabled(self.preferences_pending)
                                        .label("Save storage limits")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.save_settings(cx)),
                                        ),
                                ),
                        )
                    }),
            )
            .into_any_element()
    }

    fn confirm_clear_all_history(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let view = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let core = core.clone();
            let view = view.clone();
            alert
                .title("Clear all local message history?")
                .description("This permanently removes local messages for every connection in this workspace. Large archives may take a while. Connection settings, subscriptions, saved charts, and broker data are kept. Connected brokers can still deliver messages after the clear.")
                .confirm()
                .ok_text("Clear all history")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    let core = core.clone();
                    let view = view.clone();
                    let _ = view.update(cx, |this, cx| {
                        this.clearing_all_history = true;
                        this.error = None;
                        this.notice.clear();
                        cx.notify();
                    });
                    cx.spawn(async move |cx| {
                        let result = core.clear_all_history().await;
                        let _ = view.update_in(cx, |this, window, cx| {
                            this.clearing_all_history = false;
                            this.notice.clear();
                            match result {
                                Ok(generation) => {
                                    this.accept_history_clear(generation, window, cx);
                                    this.error = None;
                                    this.notice = "All local message history cleared".into();
                                }
                                Err(app_core::CoreError::Busy) => {
                                    this.error = Some("Unable to clear history while the application is busy. Finish any export and try again.".into());
                                }
                                Err(error) => {
                                    this.error = Some(format!("Unable to clear history: {error}"));
                                }
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    true
                })
        });
    }
}

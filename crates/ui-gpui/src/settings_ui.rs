use super::*;
use crate::time_ui::{TIME_FORMATS, format_name};
use app_core::config::{AppSettings, ThemeMode, TopicOrder};
use gpui_kit::component::{Icon, button::ButtonVariant, switch::Switch};

const AUTO_EXPAND: [(&str, u32); 6] = [
    ("First level only", 0),
    ("≤ 2 topics", 2),
    ("≤ 5 topics", 5),
    ("≤ 15 topics", 15),
    ("≤ 30 topics", 30),
    ("All", 1_000_000),
];
const TOPIC_ORDER: [(&str, TopicOrder); 4] = [
    ("Default", TopicOrder::Default),
    ("Alphabetical", TopicOrder::Alphabetical),
    ("Most messages", TopicOrder::Messages),
    ("Most subtopics", TopicOrder::Topics),
];

impl Explorer {
    pub(super) fn settings_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        let defaults;
        let settings = match &self.settings {
            Some(settings) => settings,
            None => {
                defaults = AppSettings::default();
                &defaults
            }
        };

        div()
            .id("settings-region")
            .role(Role::Group)
            .aria_label("Settings")
            .w(ui_px(300., cx))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .h(ui_px(64., cx))
                    .px(ui_px(16., cx))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    )
                    .child(
                        Button::new("close-settings")
                            .track_focus(&self.settings_focus)
                            .ghost()
                            .icon(IconName::X)
                            .accessibility_label("Close settings")
                            .tooltip("Close settings")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_settings(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("settings-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.settings_scroll)
                            .px(ui_px(14., cx))
                            .py(ui_px(16., cx))
                            .flex()
                            .flex_col()
                            .gap(ui_px(18., cx))
                            .child(self.topic_tree_settings(settings, cx))
                            .child(self.display_settings(settings, cx))
                            .child(self.storage_settings(settings, cx))
                            .child(self.agent_settings(settings, cx))
                            .child(self.history_settings(cx)),
                    )
                    .child(Scrollbar::vertical(&self.settings_scroll).mode(ScrollbarMode::Hover)),
            )
            .into_any_element()
    }

    fn agent_settings(&self, settings: &AppSettings, cx: &mut Context<Self>) -> Stateful<Div> {
        settings_section("agent-settings", "AI / Agent Integration", cx).child(
            settings_card(cx)
                .child(
                    settings_row(cx).child("Local agent interface").child(
                        self.setting_switch(
                            "enable-agent",
                            "Local agent interface",
                            settings.agent_enabled,
                        )
                        .on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                if !*checked {
                                    AgentUi::revoke(cx);
                                }
                                if let Some(settings) = &mut this.settings {
                                    settings.agent_enabled = *checked;
                                    this.persist_preferences(cx);
                                    cx.notify();
                                }
                            },
                        )),
                    ),
                )
                .child(settings_hint(
                    "Off by default. When enabled, local tools can read message history.",
                    cx,
                ))
                .child(
                    settings_row(cx).child("Confirm broker control").child(
                        self.setting_switch(
                            "agent-confirm",
                            "Confirm broker control",
                            settings.agent_permission == agent_api::Permission::Confirm,
                        )
                        .disabled(!settings.agent_enabled || self.preferences_pending)
                        .on_click(cx.listener(
                            |this, checked: &bool, _, cx| {
                                if !*checked {
                                    AgentUi::revoke(cx);
                                }
                                if let Some(settings) = &mut this.settings {
                                    settings.agent_permission = if *checked {
                                        agent_api::Permission::Confirm
                                    } else {
                                        agent_api::Permission::ReadOnly
                                    };
                                    this.persist_preferences(cx);
                                }
                            },
                        )),
                    ),
                )
                .child(
                    settings_row(cx).child("Follow AI").child(
                        self.setting_switch("follow-agent", "Follow AI", self.agent.follow)
                            .disabled(!settings.agent_enabled)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.agent.follow = *checked;
                                cx.notify();
                            })),
                    ),
                )
                .child(self.agent_test_profile_row(settings, cx))
                .child(
                    Button::new("agent-revoke")
                        .label("Revoke session permissions")
                        .ghost()
                        .on_click(cx.listener(|_, _, _, cx| AgentUi::revoke(cx))),
                )
                .child(
                    Button::new("copy-agent-skill")
                        .label("Copy Skill")
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.copy_agent_skill(cx))),
                )
                .child(
                    Button::new("export-agent-skill")
                        .label("Export SKILL.md")
                        .ghost()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.export_agent_skill(window, cx)),
                        ),
                ),
        )
    }

    fn topic_tree_settings(&self, settings: &AppSettings, cx: &mut Context<Self>) -> Stateful<Div> {
        let auto_expand = settings.auto_expand_limit;
        let expand_label = choice_label(&AUTO_EXPAND, auto_expand)
            .map(SharedString::from)
            .unwrap_or_else(|| format!("≤ {auto_expand} topics").into());
        let order = settings.topic_order;
        let order_label = choice_label(&TOPIC_ORDER, order).unwrap_or("Default");
        settings_section("settings-tree", "Topic tree", cx).child(
            settings_card(cx)
                .child(settings_row(cx).child("Auto Expand").child(setting_choice(
                    self.select_button("auto-expand", "Auto Expand", expand_label, cx),
                    auto_expand,
                    &AUTO_EXPAND,
                    |settings, limit| settings.auto_expand_limit = limit,
                    cx,
                )))
                .child(settings_row(cx).child("Topic Order").child(setting_choice(
                    self.select_button("topic-order", "Topic Order", order_label, cx),
                    order,
                    &TOPIC_ORDER,
                    |settings, order| settings.topic_order = order,
                    cx,
                )))
                .child(
                    settings_row(cx).child("Show Activity").child(
                        self.setting_switch(
                            "show-activity",
                            "Show Activity",
                            settings.show_activity,
                        )
                        .tooltip("Highlight topics when a new message arrives")
                        .on_change(cx.listener(
                            |this, value: &bool, _, cx| {
                                if let Some(settings) = &mut this.settings {
                                    settings.show_activity = *value;
                                    this.persist_preferences(cx);
                                }
                            },
                        )),
                    ),
                )
                .child(
                    settings_row(cx).child("Quick Preview").child(
                        self.setting_switch(
                            "quick-preview",
                            "Quick Preview",
                            settings.quick_preview,
                        )
                        .tooltip("Select topics when the pointer moves over them")
                        .on_change(cx.listener(
                            |this, value: &bool, _, cx| {
                                if let Some(settings) = &mut this.settings {
                                    settings.quick_preview = *value;
                                    this.persist_preferences(cx);
                                }
                            },
                        )),
                    ),
                ),
        )
    }

    fn display_settings(&self, settings: &AppSettings, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = cx.weak_entity();
        let time = settings.time_format;
        settings_section("settings-display", "Display & layout", cx).child(
            settings_card(cx)
                .child(
                    settings_row(cx).child("Time Locale").child(
                        self.select_button("time-locale", "Time Locale", format_name(time), cx)
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                let now = SystemTime::now();
                                TIME_FORMATS.into_iter().fold(
                                    menu.scrollable(true),
                                    |menu, (value, label)| {
                                        let view = view.clone();
                                        let label =
                                            format!("{label}  ·  {}", display_time(now, value));
                                        menu.item(
                                            PopupMenuItem::new(label)
                                                .checked(time == value)
                                                .on_click(move |_, _, cx| {
                                                    let _ = view.update(cx, |this, cx| {
                                                        if let Some(settings) = &mut this.settings {
                                                            settings.time_format = value;
                                                            this.persist_preferences(cx);
                                                        }
                                                    });
                                                }),
                                        )
                                    },
                                )
                            }),
                    ),
                )
                .child(
                    settings_row(cx).child("Dark Mode").child(
                        self.setting_switch(
                            "dark-mode",
                            "Dark Mode",
                            settings.theme == ThemeMode::Dark,
                        )
                        .tooltip("Enable dark theme")
                        .on_change(cx.listener(
                            |this, value: &bool, _, cx| {
                                if let Some(settings) = &mut this.settings {
                                    settings.theme = if *value {
                                        ThemeMode::Dark
                                    } else {
                                        ThemeMode::Light
                                    };
                                    this.persist_preferences(cx);
                                }
                            },
                        )),
                    ),
                )
                .child(settings_separator(cx))
                .child(
                    action_row(
                        "settings-charts-toggle",
                        self.charts_toggle_label(),
                        IconName::ChartNoAxesColumn,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_charts(cx))),
                )
                .child(
                    action_row(
                        "reset-pane-sizes",
                        "Reset pane sizes",
                        IconName::RefreshCw,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.split_fraction = 0.6;
                        this.chart_fraction = 0.42;
                        cx.notify();
                    })),
                ),
        )
    }

    fn storage_settings(&self, settings: &AppSettings, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = self.storage_settings_open;
        settings_section("settings-storage", "Storage", cx).child(
            settings_card(cx)
                .child(
                    div()
                        .id("storage-settings")
                        .focusable()
                        .tab_stop(true)
                        .role(Role::Button)
                        .aria_label("Payload cache")
                        .aria_expanded(open)
                        .cursor_pointer()
                        .rounded_md()
                        .hover(|row| row.bg(cx.theme().accent))
                        .focus(|row| row.bg(cx.theme().accent))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.storage_settings_open = !this.storage_settings_open;
                            cx.notify();
                        }))
                        .child(settings_row(cx).child("Payload cache").child(
                            Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight })
                                .size(ui_px(14., cx))
                                .text_color(cx.theme().muted_foreground),
                        )),
                )
                .when(open, |card| {
                    card.child(
                        div()
                            .px(ui_px(8., cx))
                            .py(ui_px(6., cx))
                            .flex()
                            .flex_col()
                            .gap(ui_px(7., cx))
                            .text_sm()
                            .child("Hot payload budget")
                            .child(settings_hint("Limits the in-memory payload cache, not disk history. Changing the budget disconnects active sessions.", cx))
                            .when(self.snapshot.as_ref().is_some_and(|snapshot| snapshot.memory_profile == app_core::MemoryProfile::Compact), |body| {
                                let bytes = app_core::MemoryProfile::Compact.hot_bytes(settings);
                                let limit = if bytes.is_multiple_of(1024 * 1024) {
                                    format!("{} MiB", bytes / (1024 * 1024))
                                } else {
                                    format!("{bytes} bytes")
                                };
                                body.child(settings_hint(format!("Compact mode · Hot cache limit {limit}"), cx))
                            })
                            .child(self.hot_budget_editor(cx)),
                    )
                }),
        )
    }

    fn hot_budget_editor(&self, cx: &mut Context<Self>) -> Div {
        let unit = self.hot_budget_unit;
        let disabled = self.preferences_pending || self.settings.is_none();
        let view = cx.weak_entity();
        let height = ui_px(32., cx);
        div()
            .flex()
            .flex_col()
            .gap(ui_px(8., cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui_px(6., cx))
                    .child(div().flex_1().min_w_0().child(text_menu::input(
                        &self.fields.hot_limit,
                        |input| {
                            input
                                .h(height)
                                .disabled(disabled)
                                .aria_label(format!("Hot payload budget in {}", unit.label()))
                        },
                    )))
                    .child(
                        Button::new("hot-budget-unit")
                            .w(ui_px(76., cx))
                            .h(height)
                            .px(ui_px(10., cx))
                            .disabled(disabled)
                            .accessibility_label(format!(
                                "Hot payload budget unit: {}",
                                unit.label()
                            ))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(ui_px(6., cx))
                                    .child(div().flex_shrink_0().child(unit.label()))
                                    .child(
                                        Icon::new(IconName::ChevronDown)
                                            .size(ui_px(14., cx))
                                            .flex_shrink_0(),
                                    ),
                            )
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                BudgetUnit::ALL.into_iter().fold(menu, |menu, choice| {
                                    let view = view.clone();
                                    menu.item(
                                        PopupMenuItem::new(choice.label())
                                            .checked(unit == choice)
                                            .on_click(move |_, window, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.change_hot_budget_unit(choice, window, cx);
                                                });
                                            }),
                                    )
                                })
                            }),
                    ),
            )
            .when_some(self.hot_budget_error.clone(), |editor, error| {
                editor.child(
                    div()
                        .id("hot-budget-error")
                        .role(Role::Alert)
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(error),
                )
            })
            .child(
                Button::new("save-storage-settings")
                    .label("Save hot payload budget")
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, _, cx| this.save_hot_budget(cx))),
            )
    }

    pub(super) fn sync_hot_budget_field(
        &mut self,
        bytes: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let amount = self.hot_budget_unit.format(bytes);
        self.hot_budget_error = None;
        self.fields
            .hot_limit
            .update(cx, |state, cx| state.set_value(amount, window, cx));
    }

    fn change_hot_budget_unit(
        &mut self,
        unit: BudgetUnit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.hot_budget_unit == unit || self.preferences_pending {
            return;
        }
        let amount = self.fields.hot_limit.read(cx).value();
        if amount.trim().is_empty() {
            self.hot_budget_unit = unit;
            self.hot_budget_error = None;
        } else {
            match self.hot_budget_unit.parse(&amount) {
                Ok(bytes) => {
                    self.hot_budget_unit = unit;
                    self.sync_hot_budget_field(bytes, window, cx);
                }
                Err(error) => self.hot_budget_error = Some(error.into()),
            }
        }
        cx.notify();
    }

    fn save_hot_budget(&mut self, cx: &mut Context<Self>) {
        if self.preferences_pending {
            return;
        }
        let Some(mut settings) = self.settings.clone() else {
            return;
        };
        let amount = self.fields.hot_limit.read(cx).value();
        let result = self
            .hot_budget_unit
            .parse(&amount)
            .map_err(str::to_owned)
            .and_then(|bytes| {
                if bytes < settings.max_payload_bytes {
                    let min = BudgetUnit::Mebibytes;
                    return Err(format!(
                        "Enter at least {} {} to fit one maximum-size payload.",
                        min.format(settings.max_payload_bytes),
                        min.label()
                    ));
                }
                settings.hot_bytes = bytes;
                settings.validate().map_err(|error| error.to_string())
            });
        match result {
            Ok(()) => {
                self.hot_budget_error = None;
                self.settings = Some(settings);
                self.persist_preferences(cx);
            }
            Err(error) => self.hot_budget_error = Some(error),
        }
        cx.notify();
    }

    fn history_settings(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let clearing = self.clearing_all_history;
        settings_section("settings-history", "Local history", cx).child(
            settings_card(cx)
                .child(div().px(ui_px(8., cx)).py(ui_px(4., cx)).child(settings_hint(
                    "Clears messages on this device only. Broker data and connection settings are kept.", cx,
                )))
                .child(action_row("clear-local-history", "Clear connection history", IconName::Trash, cx)
                    .disabled(self.selected_connection.is_none() || clearing)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_clear(false, window, cx))))
                .child(action_row(
                    "clear-all-history",
                    if clearing { "Clearing local history…" } else { "Clear all history" },
                    IconName::Trash,
                    cx,
                )
                    .danger()
                    .outline()
                    .disabled(self.core.is_none() || clearing)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_clear_all_history(window, cx)))),
        )
    }

    fn select_button(
        &self,
        id: &'static str,
        label: &str,
        value: impl Into<SharedString>,
        cx: &App,
    ) -> Button {
        let value = value.into();
        Button::new(id)
            .h(ui_px(30., cx))
            .w(ui_px(128., cx))
            .px(ui_px(8., cx))
            .disabled(self.preferences_pending)
            .accessibility_label(format!("{label}: {value}"))
            .child(div().min_w_0().flex_1().truncate().child(value))
            .dropdown_caret(true)
    }

    fn setting_switch(&self, id: &'static str, label: &'static str, checked: bool) -> Switch {
        Switch::new(id)
            .disabled(self.preferences_pending)
            .checked(checked)
            .color(rgb(button_ui::TEAL))
            .accessibility_label(label)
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

fn choice_label<T: Copy + Eq>(options: &[(&'static str, T)], selected: T) -> Option<&'static str> {
    options
        .iter()
        .find_map(|&(label, value)| (selected == value).then_some(label))
}

fn setting_choice<T: Copy + Eq + 'static>(
    trigger: Button,
    selected: T,
    options: &'static [(&'static str, T)],
    apply: fn(&mut AppSettings, T),
    cx: &Context<Explorer>,
) -> impl IntoElement + use<T> {
    let view = cx.weak_entity();
    trigger.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
        options
            .iter()
            .fold(menu.min_w(ui_px(148., cx)), |menu, &(label, value)| {
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new(label)
                        .checked(selected == value)
                        .on_click(move |_, _, cx| {
                            let _ = view.update(cx, |this, cx| {
                                if let Some(settings) = &mut this.settings {
                                    apply(settings, value);
                                    this.persist_preferences(cx);
                                }
                            });
                        }),
                )
            })
    })
}

fn settings_section(id: &'static str, label: &'static str, cx: &App) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(label)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(ui_px(6., cx))
        .child(
            div()
                .px(ui_px(3., cx))
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
}

fn settings_card(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(ui_px(2., cx))
        .p(ui_px(4., cx))
        .rounded(ui_px(8., cx))
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx
            .theme()
            .background
            .blend(cx.theme().foreground.opacity(0.035)))
}

fn settings_row(cx: &App) -> Div {
    div()
        .min_h(ui_px(34., cx))
        .px(ui_px(8., cx))
        .flex()
        .items_center()
        .justify_between()
        .gap(ui_px(6., cx))
        .text_sm()
}

fn settings_separator(cx: &App) -> Div {
    div().mx(ui_px(8., cx)).h(px(1.)).bg(cx.theme().border)
}

fn settings_hint(message: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(message.into())
}

fn action_row(id: &'static str, label: &'static str, icon: IconName, cx: &App) -> Button {
    Button::new(id)
        .ghost()
        .h(ui_px(32., cx))
        .px(ui_px(8., cx))
        .w_full()
        .accessibility_label(label)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(ui_px(8., cx))
                .child(Icon::new(icon).size(ui_px(14., cx)).flex_shrink_0())
                .child(div().min_w_0().truncate().child(label)),
        )
}

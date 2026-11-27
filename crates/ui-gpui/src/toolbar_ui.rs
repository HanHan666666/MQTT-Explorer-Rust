//! Compact toolbar and the actions shared with the connection editor.

use super::*;
use app_core::CoreError;
use button_ui::{ButtonPalette, TEAL as TOOLBAR};
use gpui_kit::component::Icon;
use session_manager::State;

const INK: u32 = 0xffffff;

fn tool(id: &'static str, label: &'static str, cx: &App) -> Button {
    ButtonPalette::overlay(rgb(INK))
        .button(id, cx)
        .compact()
        .size(ui_px(40., cx))
        .rounded_full()
        .flex_shrink_0()
        .accessibility_label(label)
}

impl Explorer {
    pub(super) fn selected_session_state(&self) -> Option<State> {
        let id = self.selected_connection?;
        self.snapshot
            .as_ref()?
            .connections
            .iter()
            .find(|connection| connection.id == id)
            .map(|connection| connection.state)
    }

    pub(super) fn toolbar(
        &self,
        session: Option<State>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let drawer_width = if self.settings_open {
            ui_px(300., cx)
        } else {
            px(0.)
        };
        let width = window.viewport_size().width - drawer_width;
        let show_title = width >= ui_px(750., cx);
        let compact = width < ui_px(520., cx);
        let disconnecting = self.disconnecting_profile.is_some();
        let (health, color) = if disconnecting {
            ("Disconnecting", 0x975914)
        } else {
            match session {
                Some(State::Connected) => ("Connected", 0x328547),
                Some(State::Connecting) => ("Connecting", 0x975914),
                Some(State::Backoff) => ("Reconnecting", 0x975914),
                Some(State::Backpressure) => ("Backpressure", 0x975914),
                Some(State::Stopped) | None => ("Disconnected", 0x555f65),
            }
        };
        let connections = format!("Connections: {health}");
        let show_charts = self.charts_open
            || self.settings.as_ref().is_some_and(|settings| {
                settings
                    .saved_charts
                    .iter()
                    .any(|chart| Some(chart.connection_id) == self.selected_connection)
            });
        let pause = if self.paused {
            "Resume live updates"
        } else {
            "Pause live updates"
        };

        div()
            .id("workspace-toolbar")
            .role(Role::Toolbar)
            .aria_label("MQTT Explorer toolbar")
            .overflow_x_scroll()
            .flex_shrink_0()
            .h(ui_px(64., cx))
            .pl(ui_px(if compact { 4. } else { 12. }, cx))
            .pr(ui_px(if compact { 8. } else { 24. }, cx))
            .flex()
            .items_center()
            .bg(rgb(TOOLBAR))
            .text_color(rgb(INK))
            .child(
                tool("menu", "Settings", cx)
                    .child(Icon::new(IconName::Menu).size(ui_px(22., cx)))
                    .tooltip("Settings")
                    .toggled(self.settings_open)
                    .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))),
            )
            .when(show_title, |bar| {
                bar.child(
                    div()
                        .ml(ui_px(24., cx))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .text_size(ui_px(20., cx))
                        .font_weight(FontWeight::MEDIUM)
                        .child("MQTT Explorer"),
                )
            })
            .child(self.toolbar_search(show_title, compact, cx))
            .child(
                tool("live-toggle", pause, cx)
                    .tooltip(pause)
                    .toggled(self.paused)
                    .when(self.paused, |button| {
                        button.child(Icon::new(IconName::Play).size(ui_px(20., cx)))
                    })
                    .when(!self.paused, |button| {
                        button.child(
                            div()
                                .size(ui_px(20., cx))
                                .rounded_full()
                                .bg(rgb(INK))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(IconName::Pause)
                                        .size(ui_px(12., cx))
                                        .text_color(rgb(TOOLBAR)),
                                ),
                        )
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.toggle_live_updates(window, cx)),
                    ),
            )
            .child(div().flex_1())
            .when(show_charts, |bar| {
                let label = self.charts_toggle_label();
                bar.child(
                    tool("charts-panel-toggle", label, cx)
                        .child(crate::chart_ui::chart_icon(
                            crate::chart_ui::ChartIcon::Line,
                            ui_px(22., cx),
                        ))
                        .tooltip(label)
                        .toggled(self.charts_open)
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_charts(cx))),
                )
            })
            .when(
                session.is_some_and(|state| state != State::Stopped) || disconnecting,
                |bar| {
                    bar.child(
                        tool("toolbar-disconnect", "Disconnect", cx)
                            .when(!compact, |button| {
                                button
                                    .w_auto()
                                    .px(ui_px(10., cx))
                                    .rounded_sm()
                                    .mr(ui_px(12., cx))
                            })
                            .disabled(disconnecting)
                            .tooltip(if disconnecting {
                                "Disconnecting…"
                            } else {
                                "Disconnect from broker"
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(ui_px(8., cx))
                                    .when(!compact, |row| {
                                        row.child(
                                            div()
                                                .text_size(ui_px(14., cx))
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(if disconnecting {
                                                    "DISCONNECTING…"
                                                } else {
                                                    "DISCONNECT"
                                                }),
                                        )
                                    })
                                    .child(Icon::new(IconName::CloudOff).size(ui_px(17., cx))),
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.disconnect_from_toolbar(window, cx)
                            })),
                    )
                },
            )
            .child(
                ButtonPalette::surface(rgb(0xeeeeee), rgb(color))
                    .button("connections", cx)
                    .compact()
                    .size(ui_px(35., cx))
                    .rounded_full()
                    .flex_shrink_0()
                    .shadow_sm()
                    .child(Icon::new(IconName::Share2).size(ui_px(20., cx)))
                    .disabled(self.snapshot.is_none() || disconnecting)
                    .accessibility_label(connections.clone())
                    .tooltip(connections)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.open_connection_editor(window, cx)),
                    ),
            )
            .into_any_element()
    }

    fn toolbar_search(
        &self,
        show_title: bool,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_text = !self.fields.search.read(cx).value().is_empty();
        let left_inset = ui_px(if compact { 8. } else { 14. }, cx);
        let glyph = ui_px(20., cx);
        let gap = ui_px(if compact { 6. } else { 10. }, cx);
        div()
            .id("toolbar-search")
            .role(Role::Search)
            .relative()
            .min_w(ui_px(if compact { 70. } else { 140. }, cx))
            .when(show_title, |search| {
                search.w(relative(0.30)).ml(ui_px(32., cx))
            })
            .when(!show_title, |search| {
                search.flex_1().max_w(relative(0.60)).ml(ui_px(4., cx))
            })
            .mr(ui_px(if compact { 2. } else { 8. }, cx))
            .h(ui_px(36., cx))
            .overflow_hidden()
            .rounded(ui_px(4., cx))
            .bg(rgba(0xffffff26))
            .hover(|search| search.bg(rgba(0xffffff40)))
            // GPUI's stock placeholder uses the workspace's muted color.
            // Paint this one under the transparent search input for contrast.
            .when(!has_text, |search| {
                search.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(left_inset + glyph + gap)
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .text_color(rgba(0xffffffbd))
                        .text_size(ui_px(16., cx))
                        .child("Search…"),
                )
            })
            .child(text_menu::input(&self.fields.search, |input| {
                input
                    .appearance(false)
                    .role(Role::SearchInput)
                    .aria_label("Search topics")
                    .prefix(Icon::new(IconName::Search).size(glyph).text_color(rgb(INK)))
                    .when(has_text, |input| {
                        input.suffix(
                            tool("clear-topic-search", "Clear topic search", cx)
                                .size(ui_px(26., cx))
                                .child(Icon::new(IconName::X).size(ui_px(16., cx)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.fields.search.update(cx, |state, cx| {
                                        state.set_value("", window, cx);
                                        state.focus(window, cx);
                                    });
                                    this.apply_topic_search(String::new(), window, cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .h_full()
                    .gap(gap)
                    .px_0()
                    .pl(left_inset)
                    .text_size(ui_px(16., cx))
                    .text_color(rgb(INK))
            }))
            .into_any_element()
    }

    fn toggle_live_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paused = !self.paused;
        self.history_loading = false;
        self.revision = self.revision.wrapping_add(1);
        self.history_cursor = None;
        if !self.paused {
            self.history.scroll_to_latest();
            self.selected_message = None;
            self.decode_revision = self.decode_revision.wrapping_add(1);
            self.value_comparison.reset();
            self.chart_preview = None;
            self.scalar_chart.eligible = false;
            self.sync_scalar_chart(cx);
            self.fields
                .preview
                .update(cx, |state, cx| state.set_value("", window, cx));
            self.fields
                .properties_preview
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    pub(super) fn charts_toggle_label(&self) -> &'static str {
        if self.charts_open {
            "Hide charts panel"
        } else {
            "Show charts panel"
        }
    }

    pub(super) fn toggle_charts(&mut self, cx: &mut Context<Self>) {
        self.charts_open = !self.charts_open;
        self.chart_workspace.update(cx, |workspace, cx| {
            workspace.set_visible(self.charts_open, cx)
        });
        cx.notify();
    }

    pub(super) fn restore_chart_panel(&mut self, cx: &mut Context<Self>) {
        let has_charts = self.settings.as_ref().is_some_and(|settings| {
            settings
                .saved_charts
                .iter()
                .any(|chart| Some(chart.connection_id) == self.selected_connection)
        });
        self.charts_scroll.set_offset(Point::default());
        if self.charts_open != has_charts {
            self.toggle_charts(cx);
        }
    }

    fn disconnect_from_toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(core), Some(id)) = (self.core.clone(), self.selected_connection) else {
            return;
        };
        if self.disconnecting_profile.is_some() {
            return;
        }
        self.disconnecting_profile = Some(id);
        cx.spawn_in(window, async move |view, cx| {
            let result = core.disconnect(id).await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.disconnecting_profile = None;
                let warning = match result {
                    Ok(()) | Err(CoreError::NotFound) => None,
                    // The session is gone even when its graceful send fails.
                    Err(CoreError::Connection) => {
                        Some("The session stopped without a graceful MQTT disconnect.".into())
                    }
                    Err(error) => {
                        this.error = Some(format!("Unable to disconnect: {error}"));
                        cx.notify();
                        return;
                    }
                };
                // A poll queued before the stop must not restore the old badge.
                this.revision = this.revision.wrapping_add(1);
                this.history_loading = false;
                if let Some(snapshot) = &mut this.snapshot {
                    snapshot.connections.retain(|session| session.id != id);
                }
                if this.selected_connection == Some(id) && !this.editing {
                    this.fields
                        .search
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    this.apply_topic_search(String::new(), window, cx);
                    this.workspace_focus.focus(window, cx);
                    this.open_connection_editor(window, cx);
                }
                this.notice = "Disconnected".into();
                this.error = warning;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

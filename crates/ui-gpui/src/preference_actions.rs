use super::*;

impl Explorer {
    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Settings are loaded at startup and updated after each write. Toggling
        // cached state avoids a late read reopening a drawer the user closed.
        self.settings_open = !self.settings_open;
        if self.settings_open {
            self.settings_previous_focus = window.focused(cx);
            cx.on_next_frame(window, |this, window, cx| {
                if this.settings_open {
                    this.settings_focus.focus(window, cx);
                }
            });
        } else if let Some(focus) = self.settings_previous_focus.take() {
            focus.focus(window, cx);
        }
        if self.settings_open
            && let Some(settings) = &self.settings
        {
            self.sync_hot_budget_field(settings.hot_bytes, window, cx);
        }
        cx.notify();
    }
    pub(super) fn apply_preference_theme(&self, cx: &mut Context<Self>) {
        let Some(settings) = &self.settings else {
            return;
        };
        match settings.theme {
            app_core::ThemeMode::Light => gpui_kit::component::theme::Theme::change(
                gpui_kit::component::theme::ThemeMode::Light,
                None,
                cx,
            ),
            app_core::ThemeMode::Dark => gpui_kit::component::theme::Theme::change(
                gpui_kit::component::theme::ThemeMode::Dark,
                None,
                cx,
            ),
            app_core::ThemeMode::System => {
                gpui_kit::component::theme::Theme::sync_system_appearance(None, cx)
            }
        }
    }
    pub(super) fn persist_preferences(&mut self, cx: &mut Context<Self>) {
        self.preferences_revision = self.preferences_revision.wrapping_add(1);
        self.apply_preference_theme(cx);
        self.flush_preferences(cx);
    }
    pub(super) fn accept_preferences(
        &mut self,
        settings: app_core::AppSettings,
        cx: &mut Context<Self>,
    ) {
        let theme_changed = self.settings.as_ref().map(|s| s.theme) != Some(settings.theme);
        self.chart_workspace.update(cx, |workspace, cx| {
            workspace.set_charts(settings.saved_charts.clone(), cx);
            workspace.set_time_format(settings.time_format, cx);
        });
        self.persisted_settings = Some(settings.clone());
        self.settings = Some(settings);
        if theme_changed {
            self.apply_preference_theme(cx);
        }
    }
    pub(super) fn flush_preferences(&mut self, cx: &mut Context<Self>) {
        // Only one write may be outstanding. Later changes coalesce into the
        // latest desired settings, so an older async task cannot overwrite them.
        if self.preferences_pending {
            return;
        }
        let (Some(core), Some(edited), Some(base)) = (
            self.core.clone(),
            self.settings.clone(),
            self.persisted_settings.clone(),
        ) else {
            return;
        };
        self.preferences_pending = true;
        let revision = self.preferences_revision;
        cx.spawn(async move |view, cx| {
            let result = core.save_preferences(base, edited.clone()).await;
            let _ = view.update(cx, |this, cx| {
                this.preferences_pending = false;
                let superseded = this.preferences_revision != revision;
                this.preferences_revision = this.preferences_revision.wrapping_add(1);
                match result {
                    Ok(mut committed) => {
                        // Profile deletion also removes its saved charts. A write
                        // that completed just before deletion must not restore them
                        // into the UI's rollback baseline.
                        committed.saved_charts.retain(|chart| {
                            !this.deleted_connections.contains(&chart.connection_id)
                        });
                        if superseded {
                            // Replay only edits made locally during this write on the new baseline.
                            if let Some(next) = this
                                .settings
                                .as_ref()
                                .and_then(|next| committed.merge_preferences(&edited, next))
                            {
                                this.settings = Some(next);
                                this.persisted_settings = Some(committed);
                            } else {
                                this.accept_preferences(committed, cx);
                                this.error =
                                    Some(app_core::CoreError::PreferenceConflict.to_string());
                                cx.notify();
                                return;
                            }
                        } else {
                            this.accept_preferences(committed, cx);
                            this.error = None;
                            this.notice = "Preferences saved".into();
                            this.storage_settings_open = false;
                        }
                    }
                    Err(error) => {
                        if !superseded {
                            this.settings = this.persisted_settings.clone();
                            let charts = this
                                .settings
                                .as_ref()
                                .map(|s| s.saved_charts.clone())
                                .unwrap_or_default();
                            let time_format = this
                                .settings
                                .as_ref()
                                .map(|s| s.time_format)
                                .unwrap_or_default();
                            this.chart_workspace.update(cx, |workspace, cx| {
                                workspace.set_charts(charts, cx);
                                workspace.set_time_format(time_format, cx);
                            });
                            this.apply_preference_theme(cx);
                        }
                        this.error = Some(error.to_string());
                    }
                }
                if superseded {
                    this.flush_preferences(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

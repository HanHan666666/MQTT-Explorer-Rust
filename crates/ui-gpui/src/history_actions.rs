use super::*;

impl Explorer {
    pub(super) fn accept_history_clear(
        &mut self,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation <= self.history_generation {
            return;
        }
        self.history_generation = generation;
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        self.reset_topic_viewport();
        self.clear_topic_selection(window, cx);
        self.chart_workspace
            .update(cx, |charts, cx| charts.invalidate_history(cx));
    }
    pub(super) fn export(
        &mut self,
        format: app_core::ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selection.topic(),
        ) else {
            return;
        };
        // Save the topic and its decode choice together before opening the dialog.
        let compression = self.value_compression();
        let weak = cx.weak_entity();
        let name = match format {
            app_core::ExportFormat::Csv => "messages.csv",
            app_core::ExportFormat::Jsonl => "messages.jsonl",
        };
        let response = cx.prompt_for_new_path(std::path::Path::new("."), Some(name));
        cx.spawn_in(window, async move |_, cx| {
            let destination = match response.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(error)) => {
                    let _ = weak.update(cx, |this, cx| {
                        this.error = Some(format!("Save dialog failed: {error}"));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let result = core
                .export_history(connection, topic, destination, format, compression)
                .await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(stats) => {
                        this.notice = format!(
                            "Exported {} messages ({} bytes)",
                            stats.export.messages, stats.export.bytes
                        );
                        if stats.decode_fallbacks > 0 {
                            this.notice.push_str(&format!(
                                " · {} kept in original form after decode failure",
                                stats.decode_fallbacks
                            ));
                        }
                        this.error = None;
                    }
                    Err(error) => this.error = Some(format!("Export failed: {error}")),
                };
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn confirm_clear(
        &mut self,
        delete_profile: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Saving a draft no longer selects it in the workspace. Delete still
        // targets the saved profile shown in the editor.
        let edited = self
            .original_profile
            .as_ref()
            .filter(|p| Some(p.id) == self.edit_id);
        let target = if delete_profile {
            edited.map(|p| p.id)
        } else {
            self.selected_connection
        };
        let (Some(core), Some(id)) = (self.core.clone(), target) else {
            return;
        };
        let name = edited
            .filter(|p| p.id == id)
            .or_else(|| self.snapshot.as_ref()?.profiles.iter().find(|p| p.id == id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "connection".into());
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let core = core.clone();
            let weak = weak.clone();
            alert
                .title(if delete_profile {
                    format!("Delete {name}?")
                } else {
                    format!("Clear history for {name}?")
                })
                .description(if delete_profile {
                    "This permanently removes the connection profile, its local message history, saved subscriptions and saved charts."
                } else {
                    "Stored messages for this connection will be removed."
                })
                .confirm()
                .ok_text(if delete_profile {
                    "Delete"
                } else {
                    "Clear history"
                })
                .on_ok(move |_, _, cx| {
                    let core = core.clone();
                    let weak = weak.clone();
                    cx.spawn(async move |cx| {
                        let result = if delete_profile {
                            core.delete_profile(id).await
                        } else {
                            core.clear_history(id).await
                        };
                        let _ = weak.update_in(cx, |this, window, cx| {
                            match result {
                                Ok(()) => {
                                    if delete_profile {
                                        this.deleted_connections.insert(id);
                                        if let Some(settings) = &mut this.settings {
                                            settings
                                                .saved_charts
                                                .retain(|chart| chart.connection_id != id);
                                        }
                                        if let Some(settings) = &mut this.persisted_settings {
                                            settings
                                                .saved_charts
                                                .retain(|chart| chart.connection_id != id);
                                        }
                                        let charts = this
                                            .settings
                                            .as_ref()
                                            .map(|s| s.saved_charts.clone())
                                            .unwrap_or_default();
                                        this.chart_workspace.update(cx, |workspace, cx| {
                                            workspace.set_charts(charts, cx)
                                        });
                                        // Queue cleanup after any preference write already in flight.
                                        this.persist_preferences(cx);
                                        // Invalidate old polls and pending publish callbacks, even
                                        // when the user switched profiles while deletion ran.
                                        this.revision = this.revision.wrapping_add(1);
                                        this.history_loading = false;
                                        this.published.retain(|entry| entry.connection != id);
                                        let generation =
                                            this.publish_generation.entry(id).or_default();
                                        *generation = generation.wrapping_add(1);
                                        if let Some(snapshot) = &mut this.snapshot {
                                            snapshot.profiles.retain(|profile| profile.id != id);
                                        }
                                        if this.edit_id == Some(id) {
                                            this.close_editor(window, cx);
                                            this.edit_id = None;
                                        }
                                    }
                                    if this.selected_connection == Some(id) {
                                        if delete_profile {
                                            this.selected_connection = None;
                                            this.chart_workspace.update(cx, |workspace, cx| {
                                                workspace.set_connection(None, cx)
                                            });
                                            this.restore_chart_panel(cx);
                                            this.saved_subscriptions.clear();
                                            this.subscription_revision =
                                                this.subscription_revision.wrapping_add(1);
                                            this.fields.topic.update(cx, |state, cx| {
                                                state.set_value("", window, cx)
                                            });
                                            this.fields
                                                .publish_properties
                                                .update(cx, |state, cx| {
                                                    state.set_value("", window, cx)
                                                });
                                        }
                                        if let Some(snapshot) = &mut this.snapshot {
                                            snapshot.messages.clear();
                                            snapshot.messages_truncated = false;
                                            snapshot.message_topics.clear();
                                        }
                                        this.reset_topic_viewport();
                                        this.clear_topic_selection(window, cx);
                                    }
                                    this.notice = if delete_profile {
                                        "Connection deleted".into()
                                    } else {
                                        "History cleared".into()
                                    };
                                }
                                Err(error) => this.error = Some(error.to_string()),
                            };
                            cx.notify();
                        });
                    })
                    .detach();
                    true
                })
        });
    }
    pub(super) fn confirm_clear_retained(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.retained_clear_pending() || self.clearing_all_history {
            return;
        }
        let (Some(core), Some(id), Ok(topic)) = (
            self.core.clone(),
            self.selected_connection,
            TopicName::new(self.selection.topic_path().to_owned()),
        ) else {
            return;
        };
        let weak = cx.weak_entity();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let core = core.clone();
            let topic = topic.clone();
            let weak = weak.clone();
            alert.title("Clear retained topic?")
                .description(format!("Send an empty retained message to {} on the selected broker and wait for acknowledgement. Local history is kept.", topic.as_str()))
                .confirm().ok_text("Clear retained")
                .on_ok(move |_, _, cx| {
                    let core = core.clone();
                    let topic = topic.clone();
                    let _ = weak.update(cx, |this, cx| {
                        if this.retained_clear_pending() || this.clearing_all_history {
                            return;
                        }
                        this.retained_clear = Some(RetainedClear {
                            connection: id,
                            topic: topic.clone(),
                            result: None,
                        });
                        cx.spawn(async move |view, cx| {
                            let result = match core.clear_retained(id, topic).await {
                                Ok(receipt) => Ok(receipt.wait().await),
                                Err(error) => Err(error),
                            };
                            let _ = view.update(cx, |this, cx| {
                                if let Some(clear) = &mut this.retained_clear {
                                    clear.result = Some(result);
                                    cx.notify();
                                }
                            });
                        })
                        .detach();
                        cx.notify();
                    });
                    true
                })
        });
    }
    pub(super) fn retained_clear_pending(&self) -> bool {
        self.retained_clear
            .as_ref()
            .is_some_and(|clear| clear.result.is_none())
    }
    pub(super) fn load_older(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(connection), Some(topic)) = (
            self.core.clone(),
            self.selected_connection,
            self.selection.topic(),
        ) else {
            return;
        };
        if self.history_loading
            || !self.history.more
            || self.history.rows.len() >= history_ui::MAX_HISTORY_ROWS
        {
            return;
        }
        let cursor = self.history_cursor.clone().or_else(|| {
            self.history.rows.last().map(|m| app_core::HistoryCursor {
                received_at: m.received_at,
                id: m.id,
            })
        });
        let Some(cursor) = cursor else {
            return;
        };
        self.selection.pause();
        self.history_loading = true;
        let revision = self.revision;
        let remaining = history_ui::MAX_HISTORY_ROWS - self.history.rows.len();
        cx.spawn(async move |view, cx| {
            let result = core
                .history(connection, topic, Some(cursor), remaining.min(200))
                .await;
            let _ = view.update(cx, |this, cx| {
                if revision != this.revision || !this.selection.paused() {
                    return;
                }
                this.history_loading = false;
                match result {
                    Ok(page) => {
                        // An absent next cursor marks the final page; it must
                        // not restart from the last displayed row.
                        let more = page.next.is_some();
                        this.history_cursor = page.next;
                        this.history.append(page.messages, more);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }
}

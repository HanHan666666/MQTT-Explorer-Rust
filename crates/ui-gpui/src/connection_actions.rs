use super::*;

impl Explorer {
    pub(super) fn select_connection(
        &mut self,
        id: ConnectionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.tree_collapsed = false;
        self.reset_topic_viewport();
        self.chart_workspace
            .update(cx, |workspace, cx| workspace.set_connection(Some(id), cx));
        let switched_profile = self.selected_connection != Some(id);
        self.selected_connection = Some(id);
        if switched_profile {
            // Action notices from the previous broker do not describe this workspace.
            self.notice.clear();
            self.restore_chart_panel(cx);
        }
        // The snapshot still contains the previous connection until the next poll.
        if let Some(snapshot) = &mut self.snapshot {
            snapshot.messages.clear();
            snapshot.messages_truncated = false;
            snapshot.message_topics.clear();
        }
        self.detail_scroll.set_offset(point(px(0.), px(0.)));
        // The composer belongs to the selected broker. Carrying a topic from
        // another profile across this switch makes accidental publish likely.
        self.fields
            .topic
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.fields
            .publish_properties
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.saved_subscriptions.clear();
        self.subscription_search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.clear_topic_selection(window, cx);
        self.refresh_subscriptions(cx);
    }
    pub(super) fn refresh_subscriptions(&mut self, cx: &mut Context<Self>) {
        self.subscription_revision = self.subscription_revision.wrapping_add(1);
        let revision = self.subscription_revision;
        let (Some(core), Some(id)) = (self.core.clone(), self.selected_connection) else {
            self.saved_subscriptions.clear();
            cx.notify();
            return;
        };
        // A profile switch invalidates an in-flight query. Saved filters are
        // useful even while the broker is disconnected.
        cx.spawn(async move |view, cx| {
            let result = core.subscriptions(id).await;
            let _ = view.update(cx, |this, cx| {
                if this.subscription_revision != revision || this.selected_connection != Some(id) {
                    return;
                }
                match result {
                    Ok(filters) => this.saved_subscriptions = filters,
                    Err(error) => {
                        this.error = Some(format!("Unable to list subscriptions: {error}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn subscription_action(
        &mut self,
        connection: ConnectionId,
        future: impl std::future::Future<Output = Result<(), app_core::CoreError>> + 'static,
        success: &'static str,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |view, cx| {
            let result = future.await;
            let _ = view.update(cx, |this, cx| {
                if this.selected_connection != Some(connection) {
                    return;
                }
                match result {
                    Ok(()) => {
                        this.notice = success.into();
                        this.error = None;
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                // Desired filters may already have persisted when the broker
                // request fails. Always read the authoritative saved list.
                this.refresh_subscriptions(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

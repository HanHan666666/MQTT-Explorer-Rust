use super::*;

impl Worker {
    // A shared trie changes once, but each window reconciles its own expansion
    // choices on demand. Reading window A must not mark window B up to date.
    pub(super) fn invalidate_tree(&mut self, id: ConnectionId) {
        let revision = self.tree_revisions.entry(id).or_default();
        *revision = revision.wrapping_add(1);
    }
    pub(super) fn prepare_browse_view(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: ConnectionId,
    ) -> Result<(), CoreError> {
        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
        let revision = self.tree_revisions.get(&id).copied().unwrap_or_default();
        let view = self
            .visible
            .entry((**window, id))
            .or_insert_with(|| BrowseView {
                window: Arc::downgrade(window),
                revision: None,
                rows: topic_engine::VisibleRowIndex::new(trie),
            });
        if view.revision == Some(revision) {
            return Ok(());
        }
        view.rows
            .refresh_with_preferences(
                trie,
                row_order(self.settings.topic_order),
                self.settings.auto_expand_limit as usize,
            )
            .map_err(|_| CoreError::Storage)?;
        view.revision = Some(revision);
        Ok(())
    }
    // The archive maintains one aggregate per topic, so hydration visits topic
    // metadata in bounded pages rather than reading messages or payloads.
    // Propagation costs O(sum of topic depths), bounded by trie capacity.
    fn hydrate_aggregates(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        self.pending_hydration.insert(id);
        self.trie(id)?.reset_message_aggregates();
        let mut after = None;
        loop {
            let page = self
                .archive
                .topic_aggregates(id, after.as_deref(), 500)
                .map_err(|_| CoreError::Storage)?;
            if page.is_empty() {
                break;
            }
            after = page.last().map(|row| row.topic.as_str().to_owned());
            let done = page.len() < 500;
            let trie = self.tries.get_mut(&id).ok_or(CoreError::Storage)?;
            for aggregate in page {
                let topic = trie
                    .ensure(&aggregate.topic)
                    .map_err(|_| CoreError::Storage)?;
                let latest = aggregate
                    .latest
                    .map(|(message, at)| (message, at, aggregate.latest_has_payload));
                trie.add_message_aggregate(topic, aggregate.count, latest)
                    .map_err(|_| CoreError::Storage)?;
            }
            if done {
                break;
            }
        }
        let trie = self.tries.get_mut(&id).ok_or(CoreError::Storage)?;
        let mut pending_error = false;
        self.hot.visit_unarchived_metadata(|meta| {
            if meta.connection_id == id {
                pending_error |= trie
                    .record_existing(
                        meta.topic_id,
                        meta.id,
                        meta.received_at,
                        meta.payload_len > 0,
                    )
                    .is_err();
            }
        });
        if pending_error {
            return Err(CoreError::Storage);
        }
        self.invalidate_tree(id);
        self.pending_hydration.remove(&id);
        Ok(())
    }
    pub(super) fn apply_tree_settings(&mut self, previous: &AppSettings) {
        let expand_changed = previous.auto_expand_limit != self.settings.auto_expand_limit;
        if !expand_changed && previous.topic_order == self.settings.topic_order {
            return;
        }
        if expand_changed {
            for view in self.visible.values_mut() {
                view.rows.reset_auto_expansion();
            }
        }
        let ids: Vec<_> = self.tries.keys().copied().collect();
        for id in ids {
            self.invalidate_tree(id);
        }
    }

    pub(super) fn trie(&mut self, id: ConnectionId) -> Result<&mut TopicTrie, CoreError> {
        if !self.tries.contains_key(&id) && self.tries.len() >= 10 {
            // Topic IDs in an export remain valid until the export finishes.
            if self.export_slot.available_permits() == 0 {
                return Err(CoreError::Busy);
            }
            let idle = self
                .tries
                .keys()
                .copied()
                .find(|candidate| !self.handles.contains_key(candidate))
                .ok_or(CoreError::Busy)?;
            // Hot metadata uses the old topic IDs. Persist it before dropping
            // that index, then reload it from the archive if needed later.
            self.flush_all()?;
            self.hot
                .clear_connection(idle)
                .map_err(|_| CoreError::Storage)?;
            self.tries.remove(&idle);
            self.clear_tree_views(idle);
            self.pending_hydration.remove(&idle);
        }
        if let std::collections::hash_map::Entry::Vacant(entry) = self.tries.entry(id) {
            let trie = TopicTrie::new(TopicLimits {
                max_nodes: 100_001,
                max_segments: 100_000,
                max_segment_bytes: 8 * 1024 * 1024,
            })
            .map_err(|_| CoreError::Storage)?;
            entry.insert(trie);
        }
        self.tries.get_mut(&id).ok_or(CoreError::Storage)
    }

    pub(super) fn prepare_topic_trie(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        if !self.tries.contains_key(&id) {
            self.restore(id)?;
        } else if self.pending_hydration.contains(&id) {
            self.hydrate_aggregates(id)?;
        }
        Ok(())
    }
    pub(super) fn clear_tree_views(&mut self, id: ConnectionId) {
        self.visible.retain(|(_, connection), _| *connection != id);
        self.topic_previews.clear_connection(id);
        self.tree_revisions.remove(&id);
        self.searches.retain(|_, (_, state)| state.connection != id);
    }
    pub(super) fn topic_rows(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: Option<ConnectionId>,
        search: &str,
        start: usize,
    ) -> Result<TopicRows, CoreError> {
        let mut topics = Vec::new();
        let mut topics_truncated = false;
        let mut page_start = 0;
        let mut total = 0;
        let mut searching_values = false;
        self.visible
            .retain(|_, view| view.window.strong_count() != 0);
        self.searches
            .retain(|_, (owner, _)| owner.strong_count() != 0);
        if search.is_empty() {
            self.searches.remove(window.as_ref());
            if let Some(id) = id {
                self.prepare_browse_view(window, id)?;
            }
        }
        if let Some((id, trie)) = id.and_then(|id| self.tries.get(&id).map(|trie| (id, trie))) {
            let rows: Vec<topic_engine::FilteredRow> = if search.is_empty() {
                let view = &self
                    .visible
                    .get(&(**window, id))
                    .ok_or(CoreError::Storage)?
                    .rows;
                total = view.rows().len();
                page_start = start.min(total.saturating_sub(TOPIC_WINDOW_SIZE));
                view.viewport(page_start, TOPIC_WINDOW_SIZE)
                    .iter()
                    .map(|r| topic_engine::FilteredRow {
                        id: r.id,
                        depth: r.depth,
                        has_children: trie.has_children(r.id),
                        expanded: view.is_expanded(r.id),
                        matched: true,
                    })
                    .collect()
            } else {
                let (_, state) = self.searches.entry(**window).or_insert_with(|| {
                    (
                        Arc::downgrade(window),
                        crate::topic_search::TopicSearch::new(id, search),
                    )
                });
                if state.connection != id || state.query != search {
                    *state = crate::topic_search::TopicSearch::new(id, search);
                }
                state.refresh(
                    trie,
                    row_order(self.settings.topic_order),
                    &self.hot,
                    &self.archive,
                )?;
                topics_truncated = state.truncated;
                searching_values = state.pending;
                total = state.rows.len();
                page_start = start.min(total.saturating_sub(TOPIC_WINDOW_SIZE));
                state.rows[page_start..total.min(page_start + TOPIC_WINDOW_SIZE)].to_vec()
            };
            let mut archived_preview_ids = Vec::new();
            let mut archived_preview_rows = Vec::new();
            for topic_engine::FilteredRow {
                id: tid,
                depth,
                has_children,
                expanded,
                matched,
            } in rows
            {
                let name = trie.topic(tid).unwrap_or_default();
                let meta = trie.get(tid).ok_or(CoreError::Storage)?;
                let mut preview_message = None;
                let preview = meta
                    .direct_latest_message
                    .filter(|_| matched)
                    .and_then(|message| {
                        if let Some(payload) = self.hot.hot_payload(message) {
                            preview_message = (!payload.is_empty()).then_some(message);
                            let prefix = &payload[..payload.len().min(PREVIEW_PREFIX)];
                            Some(topic_payload_preview(prefix, payload.len() as u64))
                        } else if let Some((preview, has_payload)) =
                            self.topic_previews.get(id, message)
                        {
                            preview_message = has_payload.then_some(message);
                            Some(preview.to_owned())
                        } else {
                            archived_preview_ids.push(message);
                            archived_preview_rows.push(topics.len());
                            None
                        }
                    });
                topics.push(TopicRow {
                    id: tid,
                    name,
                    count: meta.direct_message_count,
                    subtopics: meta.subtree_topics_with_payload,
                    subtree_messages: meta.subtree_message_count,
                    last_received_at: meta.last_received_at,
                    preview,
                    preview_message,
                    depth,
                    has_children,
                    expanded,
                });
            }
            if !archived_preview_ids.is_empty() {
                let previews = self
                    .archive
                    .message_previews(&archived_preview_ids)
                    .map_err(|_| CoreError::Storage)?;
                for (index, preview) in archived_preview_rows.into_iter().zip(previews) {
                    if let Some(preview) = preview {
                        let text = topic_payload_preview(&preview.prefix, preview.payload_len);
                        let message = (preview.payload_len > 0).then_some(preview.id);
                        self.topic_previews.insert(
                            (id, preview.id),
                            text.clone(),
                            message.is_some(),
                        );
                        topics[index].preview = Some(text);
                        topics[index].preview_message = message;
                    }
                }
            }
        }
        Ok(TopicRows {
            rows: topics.into(),
            start: page_start,
            total,
            truncated: topics_truncated,
            searching_values,
        })
    }
    pub(super) fn set_topic_expanded(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: ConnectionId,
        topic: TopicId,
        expanded: Option<bool>,
    ) -> Result<(), CoreError> {
        self.prepare_topic_trie(id)?;
        self.prepare_browse_view(window, id)?;
        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
        let view = &mut self
            .visible
            .get_mut(&(**window, id))
            .ok_or(CoreError::NotFound)?
            .rows;
        if expanded.unwrap_or_else(|| !view.is_expanded(topic)) {
            view.expand(trie, topic)
        } else {
            view.collapse(topic)
        }
        .map_err(|_| CoreError::NotFound)
    }

    pub(super) fn restore(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        let result = self.hydrate_aggregates(id);
        if result.is_err() {
            self.tries.remove(&id);
            self.clear_tree_views(id);
            self.pending_hydration.remove(&id);
        }
        result
    }
}

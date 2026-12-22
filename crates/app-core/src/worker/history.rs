use super::*;

impl Worker {
    pub(super) fn snapshot(
        &mut self,
        window: &Arc<uuid::Uuid>,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
        search: &str,
        start: usize,
        include_history: bool,
    ) -> Result<Snapshot, CoreError> {
        let profiles = self
            .config
            .profiles()
            .map_err(|_| CoreError::Configuration)?;
        let connections: Vec<_> = self
            .handles
            .iter()
            .map(|(&id, h)| {
                let status = h.status.borrow();
                let (queue_count, inflight_bytes) = h.incoming_occupancy();
                ConnectionSummary {
                    id,
                    state: status.state,
                    authentication_rejected: status.authentication_rejected,
                    persistent_session_unavailable: status.persistent_session_unavailable,
                    qos0_dropped: status.qos0_dropped,
                    unacknowledged_rejected: status.unacknowledged_rejected,
                    oversized: status.oversized,
                    invalid_messages: status.invalid_messages,
                    subscription_errors: status.subscription_errors,
                    request_errors: status.request_errors,
                    reconnects: status.reconnects,
                    received_messages: self.received.get(&id).map_or(0, |v| v.0),
                    received_bytes: self.received.get(&id).map_or(0, |v| v.1),
                    queue_count,
                    queue_capacity: h.incoming_queue_capacity(),
                    queue_high_water: status.queue_high_water,
                    inflight_bytes,
                    inflight_bytes_high_water: status.inflight_bytes_high_water,
                }
            })
            .collect();
        if topic_timing_enabled() {
            for connection in &connections {
                eprintln!(
                    "topic-perf live received={} dropped={} rejected={} pending={}",
                    connection.received_messages,
                    connection.qos0_dropped,
                    connection.unacknowledged_rejected,
                    self.hot.unarchived_count()
                );
            }
        }
        let TopicRows {
            rows: topics,
            start: topic_start,
            total: topic_total,
            truncated: topics_truncated,
            searching_values,
        } = self.topic_rows(window, id, search, start)?;
        let selected_topic_stats = id
            .and_then(|id| self.tries.get(&id))
            .zip(topic)
            .and_then(|(trie, topic)| trie.get(topic))
            .map(|meta| TopicStats {
                messages: meta.direct_message_count,
                topics_with_payload: meta.subtree_topics_with_payload,
                subtree_messages: meta.subtree_message_count,
            });
        // An old window selection can refer to a topic removed by a clear.
        // Still deliver the snapshot so the window can see the new generation.
        let (messages, messages_truncated) =
            if include_history && (topic.is_none() || selected_topic_stats.is_some()) {
                self.snapshot_messages(id, topic)?
            } else {
                (Vec::new(), false)
            };
        let message_topics = messages
            .iter()
            .filter_map(|message| {
                self.tries
                    .get(&message.connection_id)
                    .and_then(|trie| trie.topic(message.topic_id))
                    .map(|name| (message.topic_id, name))
            })
            .collect();
        let sizes = self.archive.file_sizes().map_err(|_| CoreError::Storage)?;
        let archive_bytes = sizes
            .database
            .saturating_add(sizes.wal)
            .saturating_add(sizes.shm);
        Ok(Snapshot {
            history_generation: self.history_generation,
            preferences: self.preferences.clone(),
            memory_profile: self.memory_profile,
            profiles,
            connections,
            topics,
            topic_start,
            topic_total,
            topics_truncated,
            searching_values,
            selected_topic_stats,
            messages,
            messages_truncated,
            message_topics,
            hot_bytes: self.hot.hot_bytes(),
            archive_metrics: self.archive_metrics,
            archive_bytes,
            quota_level: QuotaLevel::Normal,
            evicted_messages: 0,
            degraded: self.degraded,
        })
    }

    pub(super) fn message_previews(
        &self,
        ids: &[MessageId],
    ) -> Result<Vec<Option<String>>, CoreError> {
        let mut result = vec![None; ids.len()];
        let mut cold = Vec::new();
        for (index, &id) in ids.iter().enumerate() {
            if let Some(payload) = self.hot.hot_payload(id) {
                result[index] = Some(topic_payload_preview(
                    &payload[..payload.len().min(PREVIEW_PREFIX)],
                    payload.len() as u64,
                ));
            } else {
                cold.push((index, id));
            }
        }
        if !cold.is_empty() {
            let missing: Vec<_> = cold.iter().map(|&(_, id)| id).collect();
            let previews = self
                .archive
                .message_previews(&missing)
                .map_err(|_| CoreError::Storage)?;
            for ((index, _), preview) in cold.into_iter().zip(previews) {
                result[index] = preview.map(|p| topic_payload_preview(&p.prefix, p.payload_len));
            }
        }
        Ok(result)
    }

    pub(super) fn list_preview_inputs(
        &self,
        keys: &[ListPreviewKey],
        size: ListPreviewSize,
    ) -> Result<Vec<ListPreviewInput>, CoreError> {
        let prefix_bytes = size.prefix_bytes();
        let mut inputs = vec![None; keys.len()];
        let mut original = Vec::new();
        let mut decode = Vec::new();
        for (index, key) in keys.iter().enumerate() {
            let raw = key.compression == decoder::Compression::Original;
            if let Some(bytes) = self.hot.hot_payload(key.message) {
                let len = bytes.len();
                let bytes = if raw || len > LIST_PREVIEW_INPUT {
                    // Do not keep a large hot payload alive for a short summary.
                    Bytes::copy_from_slice(&bytes[..len.min(prefix_bytes)])
                } else {
                    bytes
                };
                inputs[index] = Some((bytes, len as u64));
            } else if raw {
                original.push((index, key.message));
            } else {
                decode.push((index, key.message));
            }
        }
        for (cold, limit) in [(original, prefix_bytes), (decode, LIST_PREVIEW_INPUT)] {
            if cold.is_empty() {
                continue;
            }
            let ids: Vec<_> = cold.iter().map(|&(_, id)| id).collect();
            let rows = self
                .archive
                .preview_inputs_with_prefix(&ids, limit, prefix_bytes)
                .map_err(|_| CoreError::Storage)?;
            for ((index, _), row) in cold.into_iter().zip(rows) {
                inputs[index] = row.map(|row| (Bytes::from(row.prefix), row.payload_len));
            }
        }
        Ok(inputs)
    }
    fn snapshot_messages(
        &self,
        id: Option<ConnectionId>,
        topic: Option<TopicId>,
    ) -> Result<(Vec<MessageMeta>, bool), CoreError> {
        if let (Some(id), Some(topic)) = (id, topic) {
            let page = self.history(id, topic, None, 200)?;
            Ok((page.messages, page.next.is_some()))
        } else if let Some(id) = id {
            let mut rows = Vec::new();
            if let Some(trie) = self.tries.get(&id) {
                for (topic, mut meta) in self
                    .archive
                    .recent(id, 201)
                    .map_err(|_| CoreError::Storage)?
                {
                    if let Some(tid) = trie.find(&topic) {
                        meta.topic_id = tid;
                        rows.push(meta);
                    }
                }
            }
            rows.sort_unstable_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
            self.hot.visit_unarchived_metadata(|m| {
                if m.connection_id == id {
                    let index = rows
                        .partition_point(|old| (old.received_at, old.id) > (m.received_at, m.id));
                    if index <= 200 {
                        rows.insert(index, m.clone());
                        rows.truncate(201);
                    }
                }
            });
            rows.sort_unstable_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
            let more = rows.len() > 200;
            rows.truncate(200);
            Ok((rows, more))
        } else {
            Ok((Vec::new(), false))
        }
    }
    pub(super) fn history(
        &self,
        id: ConnectionId,
        topic_id: TopicId,
        cursor: Option<&HistoryCursor>,
        limit: usize,
    ) -> Result<HistoryPage, CoreError> {
        if limit == 0 || limit > 200 {
            return Err(CoreError::Configuration);
        }
        let topic = self
            .tries
            .get(&id)
            .and_then(|trie| trie.topic(topic_id))
            .ok_or(CoreError::NotFound)?;
        if topic.is_empty() {
            return Ok(HistoryPage {
                messages: Vec::new(),
                next: None,
            });
        }
        let topic = TopicName::new(topic).map_err(|_| CoreError::Storage)?;
        let archive_cursor = cursor
            .map(|c| {
                let ns = c
                    .received_at
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_err(|_| CoreError::Storage)?
                    .as_nanos();
                Ok::<_, CoreError>(archive_sqlite::repository::Cursor {
                    received_at_ns: i64::try_from(ns).map_err(|_| CoreError::Storage)?,
                    id: c.id,
                })
            })
            .transpose()?;
        let started = topic_timing_enabled().then(Instant::now);
        let page = self
            .archive
            .query_page(id, &topic, topic_id, archive_cursor.as_ref(), limit + 1)
            .map_err(|_| CoreError::Storage)?;
        let mut all: Vec<MessageMeta> = page.messages.into_iter().map(|m| m.meta).collect();
        let sql = started.map(|at| at.elapsed());
        self.hot.visit_unarchived_topic(
            id,
            topic_id,
            cursor.map(|c| (c.received_at, c.id)),
            limit + 1,
            |meta| all.push(meta.clone()),
        );
        all.sort_unstable_by_key(|m| std::cmp::Reverse((m.received_at, m.id)));
        all.dedup_by_key(|m| m.id);
        let more = all.len() > limit || page.next.is_some();
        all.truncate(limit);
        let next = if more {
            all.last().map(|m| HistoryCursor {
                received_at: m.received_at,
                id: m.id,
            })
        } else {
            None
        };
        if let Some((at, sql)) = started.zip(sql) {
            eprintln!(
                "topic-perf history limit={limit} pending={} sql_us={} merge_us={}",
                self.hot.unarchived_count(),
                sql.as_micros(),
                at.elapsed().saturating_sub(sql).as_micros()
            );
        }
        Ok(HistoryPage {
            messages: all,
            next,
        })
    }
    pub(super) fn export_page(
        &self,
        id: ConnectionId,
        topic: Option<TopicId>,
        cursor: Option<&HistoryCursor>,
    ) -> Result<Vec<(String, MessageMeta)>, CoreError> {
        const LIMIT: usize = 100;
        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
        let archive_cursor = cursor
            .map(|c| {
                let ns = c
                    .received_at
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_err(|_| CoreError::Storage)?
                    .as_nanos();
                Ok::<_, CoreError>(archive_sqlite::repository::Cursor {
                    received_at_ns: i64::try_from(ns).map_err(|_| CoreError::Storage)?,
                    id: c.id,
                })
            })
            .transpose()?;
        let mut rows: Vec<(String, MessageMeta)> = if let Some(tid) = topic {
            let name = trie.topic(tid).ok_or(CoreError::NotFound)?;
            if name.is_empty() {
                return Ok(Vec::new());
            }
            let parsed = TopicName::new(name.clone()).map_err(|_| CoreError::Storage)?;
            self.archive
                .query_page(id, &parsed, tid, archive_cursor.as_ref(), LIMIT)
                .map_err(|_| CoreError::Storage)?
                .messages
                .into_iter()
                .map(|m| (name.clone(), m.meta))
                .collect()
        } else {
            self.archive
                .recent_before(id, archive_cursor.as_ref(), LIMIT)
                .map_err(|_| CoreError::Storage)?
                .into_iter()
                .filter_map(|(name, mut meta)| {
                    meta.topic_id = trie.find(&name)?;
                    Some((name.as_str().to_owned(), meta))
                })
                .collect()
        };
        rows.sort_unstable_by_key(|(_, m)| std::cmp::Reverse((m.received_at, m.id)));
        self.hot.visit_unarchived_metadata(|m| {
            if m.connection_id != id
                || topic.is_some_and(|t| t != m.topic_id)
                || cursor.is_some_and(|c| (m.received_at, m.id) >= (c.received_at, c.id))
            {
                return;
            }
            let Some(name) = trie.topic(m.topic_id) else {
                return;
            };
            let index =
                rows.partition_point(|(_, old)| (old.received_at, old.id) > (m.received_at, m.id));
            if index < LIMIT {
                rows.insert(index, (name, m.clone()));
                rows.truncate(LIMIT);
            }
        });
        Ok(rows)
    }
}

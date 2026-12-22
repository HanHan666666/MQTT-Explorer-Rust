use super::*;

impl Worker {
    pub(super) fn clear_all_history(&mut self) -> Result<u64, CoreError> {
        // Exclude an export for the whole operation: it reads multiple pages
        // and must not see a partially cleared history or recycled topic IDs.
        let _slot = self
            .export_slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| CoreError::Busy)?;
        let replacement = Self::hot_store(self.memory_profile, &self.settings)?;
        self.archive.clear_all().map_err(|_| CoreError::Storage)?;

        // Leave pending messages and caches intact if the archive rejects the
        // write. Once committed, drop all processed messages, including ones
        // that were still hot. Session actors and preferences stay in place.
        self.hot = replacement;
        self.tries.clear();
        self.visible.clear();
        self.searches.clear();
        self.topic_previews = TopicPreviews::default();
        self.tree_revisions.clear();
        self.pending_hydration.clear();
        self.degraded = false;
        self.history_generation = self.history_generation.wrapping_add(1);
        Ok(self.history_generation)
    }

    fn flush_one(&mut self, live: bool) -> Result<bool, CoreError> {
        // The worker also serves clicks and snapshots. Limit how much work a
        // single live request can do before yielding to the next request.
        let batch = if live {
            self.hot
                .prepare_archive_up_to(LIVE_ARCHIVE_ROWS, LIVE_ARCHIVE_BYTES)
        } else {
            self.hot.prepare_archive()
        };
        let Some(batch) = batch.map_err(|_| CoreError::Storage)? else {
            return Ok(false);
        };
        let started = Instant::now();
        let ids: Vec<_> = batch.records.iter().map(|r| r.meta.id).collect();
        let records: Result<Vec<_>, CoreError> = batch
            .records
            .iter()
            .map(|r| {
                let topic = self
                    .tries
                    .get(&r.meta.connection_id)
                    .and_then(|t| t.topic(r.meta.topic_id))
                    .ok_or(CoreError::Storage)?;
                Ok(ArchiveRecord {
                    meta: r.meta.clone(),
                    topic: TopicName::new(topic).map_err(|_| CoreError::Storage)?,
                    payload: r.payload.clone(),
                })
            })
            .collect();
        let append_started = Instant::now();
        let result = records.and_then(|records| {
            self.archive
                .append_batch(&records)
                .map_err(|error| archive_write_error(error, self.hot.unarchived_count()))
        });
        let append_time = append_started.elapsed();
        let elapsed = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.archive_metrics.batches = self.archive_metrics.batches.saturating_add(1);
        self.archive_metrics.total_micros =
            self.archive_metrics.total_micros.saturating_add(elapsed);
        self.archive_metrics.max_micros = self.archive_metrics.max_micros.max(elapsed);
        if result.is_ok() {
            self.archive_metrics.records = self
                .archive_metrics
                .records
                .saturating_add(ids.len() as u64);
            self.hot
                .commit_archive(batch.token, &ids)
                .map_err(|_| CoreError::Storage)?;
            if topic_timing_enabled() {
                eprintln!(
                    "topic-perf flush records={} append_us={} other_us={}",
                    ids.len(),
                    append_time.as_micros(),
                    started.elapsed().saturating_sub(append_time).as_micros()
                );
            }
        } else {
            self.archive_metrics.failed_batches =
                self.archive_metrics.failed_batches.saturating_add(1);
            self.hot
                .fail_archive(batch.token, &ids)
                .map_err(|_| CoreError::Storage)?;
            self.degraded = true;
        }
        result.map(|_| true)
    }
    pub(super) fn flush_all(&mut self) -> Result<(), CoreError> {
        self.flush_all_reporting(|_| {})
    }
    pub(super) fn flush_all_reporting(
        &mut self,
        mut remaining: impl FnMut(usize),
    ) -> Result<(), CoreError> {
        while self.flush_one(false)? {
            remaining(self.hot.unarchived_count());
        }
        self.degraded = false;
        Ok(())
    }
    pub(super) fn flush_on_drop(&mut self) -> Result<(), CoreError> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while self.hot.unarchived_count() > 0 {
            if std::time::Instant::now() >= deadline {
                self.degraded = true;
                return Err(CoreError::Storage);
            }
            if !self.flush_one(false)? {
                break;
            }
        }
        Ok(())
    }
    pub(super) fn ingest(
        &mut self,
        id: ConnectionId,
        envelope: session_manager::ReceivedEnvelope,
    ) -> (bool, session_manager::ReceivedEnvelope) {
        let message = &envelope.message;
        let message_id = MessageId::new();
        // Reclaim already committed metadata first. At the metadata limit,
        // flushing first would write the small uncommitted tail repeatedly,
        // even when most entries could be forgotten without any SQLite work.
        let metadata_limit = self.hot.policy().metadata_count;
        if self.hot.metadata_len() >= metadata_limit {
            self.hot.forget_archived(100);
        }
        // One legal maximum-sized message can need more than one transaction's
        // worth of room in a compact store. Every successful flush makes progress.
        while self.hot.hot_bytes().saturating_add(message.payload.len())
            > self.hot.policy().hot_bytes
            || self.hot.metadata_len() >= metadata_limit
        {
            if !matches!(self.flush_one(false), Ok(true)) {
                return (false, envelope);
            }
            if self.hot.metadata_len() >= metadata_limit {
                self.hot.forget_archived(100);
            }
        }
        let topic = message.topic.clone();
        let payload = message.payload.clone();
        let qos = message.qos;
        let retain = message.retain;
        let duplicate = message.duplicate;
        let properties = message.properties.clone();
        let at = SystemTime::now();
        let has_payload = !payload.is_empty();
        let mut topology_changed = false;
        let topic_id = match self.trie(id).and_then(|trie| {
            let old_nodes = trie.stats().node_count;
            let topic_id = trie.ensure(&topic).map_err(|_| CoreError::Storage)?;
            topology_changed = trie.stats().node_count != old_nodes;
            Ok(topic_id)
        }) {
            Ok(v) => v,
            Err(_) => return (false, envelope),
        };
        let meta = MessageMeta {
            id: message_id,
            connection_id: id,
            topic_id,
            received_at: at,
            qos,
            retain,
            duplicate,
            payload_len: payload.len() as u64,
            properties,
            payload_state: PayloadState::Hot,
        };
        let agent_event = (self.settings.agent_enabled && self.agent_events.receiver_count() != 0)
            .then(|| crate::agent::Record::new(topic.as_str(), &meta));
        if self.hot.insert(meta, payload).is_err() {
            self.degraded = true;
            return (false, envelope);
        }
        if self
            .trie(id)
            .and_then(|t| {
                t.record_existing(topic_id, message_id, at, has_payload)
                    .map_err(|_| CoreError::Storage)
            })
            .is_err()
        {
            self.degraded = true;
            return (false, envelope);
        }
        if topology_changed
            || matches!(
                self.settings.topic_order,
                TopicOrder::Messages | TopicOrder::Topics
            )
        {
            self.invalidate_tree(id);
        }
        let counters = self.received.entry(id).or_default();
        counters.0 = counters.0.saturating_add(1);
        counters.1 = counters
            .1
            .saturating_add(envelope.message.payload.len() as u64);
        if let Some(event) = agent_event {
            let _ = self.agent_events.send(event);
        }
        if (self.hot.hot_bytes() >= self.hot.policy().hot_bytes.saturating_mul(4) / 5
            || self
                .memory_profile
                .should_archive(self.hot.unarchived_count()))
            && self.flush_one(true).is_err()
        {
            self.degraded = true;
        }
        (true, envelope)
    }
}

fn archive_write_error(error: archive_sqlite::repository::Error, pending: usize) -> CoreError {
    use archive_sqlite::repository::Error;
    use rusqlite::{Error as SqliteError, ErrorCode};

    let Error::Sqlite(SqliteError::SqliteFailure(error, _)) = error else {
        return CoreError::Storage;
    };
    let reason = match error.code {
        ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => {
            "The history database is busy or locked"
        }
        ErrorCode::DiskFull => "The disk or database is full",
        ErrorCode::ReadOnly | ErrorCode::PermissionDenied => "The history database is not writable",
        ErrorCode::SystemIoFailure => "The history database reported an I/O error",
        ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => {
            "SQLite could not read the history database format"
        }
        _ => "SQLite refused to save message history",
    };
    CoreError::ArchiveWrite {
        reason,
        sqlite_code: error.extended_code,
        pending,
    }
}

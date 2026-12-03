use super::*;
use crate::agent::{
    HistoryBatch, HistoryBounds, Record, TopicBatch, TopicSummary, archive_history,
};

impl Worker {
    pub(super) fn agent_target(&self, id: ConnectionId) -> Result<crate::agent::Target, CoreError> {
        if !self.settings.agent_enabled
            || self.settings.agent_permission != agent_api::Permission::Confirm
        {
            return Err(CoreError::AgentDenied);
        }
        let profile = self
            .config
            .profile(id)
            .map_err(|_| CoreError::Storage)?
            .ok_or(CoreError::NotFound)?;
        let active = self
            .handles
            .get(&id)
            .is_some_and(|handle| handle.status.borrow().state != State::Stopped);
        if active && self.connected_profiles.get(&id) != Some(&profile) {
            return Err(CoreError::AgentDenied);
        }
        Ok(crate::agent::Target {
            profile: Box::new(profile),
            session: self.generations.get(&id).copied().filter(|_| active),
            revision: self.profile_revisions.get(&id).copied(),
        })
    }

    pub(super) fn check_agent_target(
        &self,
        id: ConnectionId,
        approved: Option<&crate::agent::Target>,
    ) -> Result<(), CoreError> {
        if let Some(approved) = approved
            && &self.agent_target(id)? != approved
        {
            return Err(CoreError::AgentDenied);
        }
        Ok(())
    }
    pub(super) fn agent_history(
        &self,
        connection: ConnectionId,
        topic: &TopicName,
        bounds: HistoryBounds,
    ) -> Result<HistoryBatch, CoreError> {
        let mut records = archive_history(&self.archive, connection, topic, bounds)?;
        if let Some(topic_id) = self
            .tries
            .get(&connection)
            .and_then(|trie| trie.find(topic))
        {
            self.hot.visit_unarchived_topic(
                connection,
                topic_id,
                Some(bounds.position()),
                bounds.limit,
                |meta| {
                    if agent_api::timestamp(meta.received_at) >= bounds.since_ns.unwrap_or(0) {
                        records.push(Record::new(topic.as_str(), meta));
                    }
                },
            );
        }
        records.sort_unstable_by_key(|record| {
            std::cmp::Reverse((record.received_at_ns, record.message_id))
        });
        records.dedup_by_key(|record| record.message_id);
        records.truncate(bounds.limit);
        Ok(HistoryBatch {
            generation: self.agent_generation,
            records,
        })
    }

    pub(super) fn agent_topics(
        &self,
        connection: ConnectionId,
        prefix: &str,
        after: &str,
        limit: usize,
    ) -> Result<TopicBatch, CoreError> {
        let mut topics = self
            .archive
            .agent_topic_page(connection, prefix, after, limit)
            .map_err(|_| CoreError::Storage)?
            .into_iter()
            .map(|row| (row.topic.as_str().to_owned(), TopicSummary::from(row)))
            .collect::<std::collections::BTreeMap<_, _>>();
        if self.hot.unarchived_count() != 0
            && let Some(trie) = self.tries.get(&connection)
        {
            self.hot.visit_pending_topics(connection, |meta, count| {
                let Some(name) = trie.topic(meta.topic_id) else {
                    return;
                };
                if name.as_str() > after && name.starts_with(prefix) {
                    let row = topics.entry(name).or_default();
                    row.count = row.count.saturating_add(count as u64);
                    row.latest = row
                        .latest
                        .max(Some((agent_api::timestamp(meta.received_at), meta.id)));
                    if topics.len() > limit {
                        topics.pop_last();
                    }
                }
            });
        }
        Ok(TopicBatch {
            generation: self.agent_generation,
            topics: topics
                .into_iter()
                .map(|(topic, mut summary)| {
                    summary.topic = topic;
                    summary
                })
                .collect(),
        })
    }

    pub(super) fn agent_message(&self, id: MessageId) -> Result<Record, CoreError> {
        if let Some(meta) = self.hot.metadata(id)
            && let Some(name) = self
                .tries
                .get(&meta.connection_id)
                .and_then(|trie| trie.topic(meta.topic_id))
        {
            return Ok(Record::new(&name, meta));
        }
        crate::agent::archived_message(&self.archive, id)
    }
}

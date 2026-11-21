use crate::{CoreError, TOPIC_WINDOW_SIZE};
use archive_sqlite::repository::{PayloadLookup, Repository};
use domain::{ConnectionId, MessageId, TopicId};
use message_store::HotStore;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use topic_engine::{FilteredRow, RowOrder, TopicTrie};

/// Only the active query has a cache. Store decisions, never paths or payload
/// bytes. A new latest message invalidates only its own value decision.
pub(crate) struct TopicSearch {
    pub connection: ConnectionId,
    pub query: String,
    folded: String,
    path_hits: HashMap<TopicId, bool>,
    value_hits: HashMap<TopicId, (MessageId, bool)>,
    overrides: HashMap<TopicId, bool>,
    pub rows: Vec<FilteredRow>,
    pub truncated: bool,
    pub pending: bool,
}

impl TopicSearch {
    pub fn new(connection: ConnectionId, query: &str) -> Self {
        Self {
            connection,
            query: query.to_owned(),
            folded: query.to_lowercase(),
            path_hits: HashMap::new(),
            value_hits: HashMap::new(),
            overrides: HashMap::new(),
            rows: Vec::new(),
            truncated: false,
            pending: false,
        }
    }

    pub fn expand(&mut self, id: TopicId, expanded: Option<bool>) -> Result<(), CoreError> {
        let row = self
            .rows
            .iter()
            .find(|row| row.id == id && row.has_children)
            .ok_or(CoreError::NotFound)?;
        self.overrides.insert(id, expanded.unwrap_or(!row.expanded));
        Ok(())
    }

    pub fn refresh(
        &mut self,
        trie: &TopicTrie,
        order: RowOrder,
        hot: &HotStore,
        archive: &Repository,
    ) -> Result<(), CoreError> {
        let mut matches = Vec::new();
        // Prioritize paths so even a cold archive immediately shows a named topic.
        for (id, _) in trie.searchable_topics() {
            if *self.path_hits.entry(id).or_insert_with(|| {
                trie.topic(id)
                    .is_some_and(|name| name.to_lowercase().contains(&self.folded))
            }) {
                matches.push(id);
                if matches.len() > TOPIC_WINDOW_SIZE {
                    break;
                }
            }
        }
        self.pending = false;
        if matches.len() <= TOPIC_WINDOW_SIZE {
            // Yield between batches of cold reads rather than scanning the archive
            // in one worker request. The next UI snapshot resumes from cached decisions.
            let deadline = Instant::now() + Duration::from_millis(12);
            let mut reads = 0;
            for (id, latest) in trie.searchable_topics() {
                let Some(latest) = latest.filter(|_| !self.path_hits[&id]) else {
                    continue;
                };
                let hit = if let Some((_, hit)) = self
                    .value_hits
                    .get(&id)
                    .filter(|(message, _)| *message == latest)
                {
                    *hit
                } else if reads > 0 && Instant::now() >= deadline {
                    self.pending = true;
                    continue;
                } else {
                    let value = match hot.hot_payload(latest) {
                        Some(value) => Some(value),
                        None => match archive.payload(latest).map_err(|_| CoreError::Storage)? {
                            PayloadLookup::Present(value) => Some(value),
                            _ => None,
                        },
                    };
                    reads += 1;
                    let hit = value
                        .as_deref()
                        .and_then(|bytes| std::str::from_utf8(bytes).ok())
                        .is_some_and(|text| text.to_lowercase().contains(&self.folded));
                    self.value_hits.insert(id, (latest, hit));
                    hit
                };
                if hit {
                    matches.push(id);
                    if matches.len() > TOPIC_WINDOW_SIZE {
                        break;
                    }
                }
            }
        }
        self.truncated = matches.len() > TOPIC_WINDOW_SIZE;
        if self.truncated {
            self.pending = false;
            matches.truncate(TOPIC_WINDOW_SIZE);
        }
        self.rows = trie.filtered_rows(&matches, order, &self.overrides);
        Ok(())
    }
}

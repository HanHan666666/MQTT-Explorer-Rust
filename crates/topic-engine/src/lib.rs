//! Bounded topic trie and independently maintained virtual-list row index.
//! Search is synchronous: callers must schedule large scans off the UI thread.
use domain::{MessageId, TopicFilter, TopicId, TopicName};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::SystemTime,
};
use thiserror::Error;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Includes the invisible root.
    pub max_nodes: usize,
    pub max_segments: usize,
    /// UTF-8 bytes of distinct interned segments, including no allocation overhead.
    pub max_segment_bytes: usize,
}
#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("topic node limit exceeded")]
    NodeLimit,
    #[error("segment count limit exceeded")]
    SegmentLimit,
    #[error("segment byte limit exceeded")]
    SegmentBytesLimit,
    #[error("unknown topic ID")]
    UnknownTopic,
    #[error("visible index belongs to a different trie")]
    WrongTrie,
}
#[derive(Debug)]
struct Node {
    parent: Option<TopicId>,
    segment: Option<usize>,
    children: BTreeMap<usize, TopicId>,
    terminal: bool,
    count: u64,
    latest: Option<MessageId>,
    direct_count: u64,
    last_received_at: Option<SystemTime>,
}
impl Node {
    fn new(parent: Option<TopicId>, segment: Option<usize>) -> Self {
        Self {
            parent,
            segment,
            children: BTreeMap::new(),
            terminal: false,
            count: 0,
            latest: None,
            direct_count: 0,
            last_received_at: None,
        }
    }
}
/// IDs are monotonic indices; this spike never removes or reuses a node.
pub struct TopicTrie {
    owner: Arc<()>,
    limits: Limits,
    nodes: Vec<Node>,
    segments: Vec<Arc<str>>,
    segment_ids: HashMap<Arc<str>, usize>,
    segment_bytes: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub node_count: usize,
    pub segment_count: usize,
    pub segment_bytes: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopicMeta {
    pub id: TopicId,
    pub terminal: bool,
    pub subtree_message_count: u64,
    pub direct_message_count: u64,
    pub latest_message: Option<MessageId>,
    pub last_received_at: Option<SystemTime>,
}
impl TopicTrie {
    pub fn new(limits: Limits) -> Result<Self, Error> {
        if limits.max_nodes == 0 {
            return Err(Error::NodeLimit);
        }
        Ok(Self {
            owner: Arc::new(()),
            limits,
            nodes: vec![Node::new(None, None)],
            segments: Vec::new(),
            segment_ids: HashMap::new(),
            segment_bytes: 0,
        })
    }
    pub fn stats(&self) -> Stats {
        Stats {
            node_count: self.nodes.len(),
            segment_count: self.segments.len(),
            segment_bytes: self.segment_bytes,
        }
    }
    fn node(&self, id: TopicId) -> Option<&Node> {
        usize::try_from(id.0).ok().and_then(|i| self.nodes.get(i))
    }
    /// Records one received message and updates each ancestor's aggregate.
    /// All resource limits are preflighted before mutation, including repeated new segments.
    pub fn record(&mut self, topic: &TopicName, message: MessageId) -> Result<TopicId, Error> {
        self.record_at(topic, message, SystemTime::now())
    }
    /// Records a caller-provided receive time; callers preserve per-session ordering.
    pub fn record_at(
        &mut self,
        topic: &TopicName,
        message: MessageId,
        received_at: SystemTime,
    ) -> Result<TopicId, Error> {
        let parts: Vec<_> = topic.as_str().split('/').collect();
        let mut new_segments = HashSet::new();
        let mut new_bytes = 0usize;
        let mut parent = Some(TopicId(0));
        let mut missing_nodes = 0usize;
        for part in &parts {
            if !self.segment_ids.contains_key(*part) && new_segments.insert(*part) {
                new_bytes = new_bytes
                    .checked_add(part.len())
                    .ok_or(Error::SegmentBytesLimit)?;
            }
            parent = parent.and_then(|p| {
                self.segment_ids
                    .get(*part)
                    .and_then(|s| self.node(p)?.children.get(s).copied())
            });
            if parent.is_none() {
                missing_nodes = missing_nodes.checked_add(1).ok_or(Error::NodeLimit)?;
            }
        }
        if self
            .nodes
            .len()
            .checked_add(missing_nodes)
            .is_none_or(|n| n > self.limits.max_nodes || u64::try_from(n).is_err())
        {
            return Err(Error::NodeLimit);
        }
        if self
            .segments
            .len()
            .checked_add(new_segments.len())
            .is_none_or(|n| n > self.limits.max_segments)
        {
            return Err(Error::SegmentLimit);
        }
        if self
            .segment_bytes
            .checked_add(new_bytes)
            .is_none_or(|n| n > self.limits.max_segment_bytes)
        {
            return Err(Error::SegmentBytesLimit);
        }
        let mut current = TopicId(0);
        self.nodes[0].count = self.nodes[0].count.saturating_add(1);
        self.nodes[0].latest = Some(message);
        self.nodes[0].last_received_at = Some(received_at);
        for part in parts {
            let segment = if let Some(&id) = self.segment_ids.get(part) {
                id
            } else {
                let id = self.segments.len();
                let shared: Arc<str> = Arc::from(part);
                self.segments.push(Arc::clone(&shared));
                self.segment_ids.insert(shared, id);
                self.segment_bytes += part.len();
                id
            };
            let index = current.0 as usize;
            current = if let Some(&id) = self.nodes[index].children.get(&segment) {
                id
            } else {
                let id = TopicId(self.nodes.len() as u64);
                self.nodes.push(Node::new(Some(current), Some(segment)));
                self.nodes[index].children.insert(segment, id);
                id
            };
            let node = &mut self.nodes[current.0 as usize];
            node.count = node.count.saturating_add(1);
            node.latest = Some(message);
            node.last_received_at = Some(received_at);
        }
        self.nodes[current.0 as usize].terminal = true;
        self.nodes[current.0 as usize].direct_count = self.nodes[current.0 as usize]
            .direct_count
            .saturating_add(1);
        Ok(current)
    }
    /// Records a message at a path already created by ensure.
    pub fn record_existing(
        &mut self,
        id: TopicId,
        message: MessageId,
        at: SystemTime,
    ) -> Result<(), Error> {
        if !self.node(id).is_some_and(|n| n.terminal) {
            return Err(Error::UnknownTopic);
        }
        self.nodes[id.0 as usize].direct_count =
            self.nodes[id.0 as usize].direct_count.saturating_add(1);
        let mut current = Some(id);
        while let Some(node_id) = current {
            let node = &mut self.nodes[node_id.0 as usize];
            node.count = node.count.saturating_add(1);
            node.latest = Some(message);
            node.last_received_at = Some(at);
            current = node.parent;
        }
        Ok(())
    }
    /// Creates a topic path without recording a message, for archive index restoration.
    pub fn ensure(&mut self, topic: &TopicName) -> Result<TopicId, Error> {
        if let Some(id) = self.find(topic) {
            return Ok(id);
        }
        let mut saved = Vec::new();
        let mut current = Some(TopicId(0));
        saved.push((
            TopicId(0),
            self.nodes[0].count,
            self.nodes[0].latest,
            self.nodes[0].last_received_at,
        ));
        for part in topic.as_str().split('/') {
            current = current.and_then(|id| {
                self.segment_ids
                    .get(part)
                    .and_then(|s| self.node(id)?.children.get(s).copied())
            });
            if let Some(id) = current {
                let n = &self.nodes[id.0 as usize];
                saved.push((id, n.count, n.latest, n.last_received_at));
            }
        }
        let id = self.record_at(topic, MessageId::new(), SystemTime::UNIX_EPOCH)?;
        let mut current = Some(id);
        while let Some(node_id) = current {
            let node = &mut self.nodes[node_id.0 as usize];
            node.count -= 1;
            if node.count == 0 {
                node.latest = None;
                node.last_received_at = None;
            }
            current = node.parent;
        }
        for (node_id, count, latest, at) in saved {
            let node = &mut self.nodes[node_id.0 as usize];
            node.count = count;
            node.latest = latest;
            node.last_received_at = at;
        }
        self.nodes[id.0 as usize].direct_count -= 1;
        Ok(id)
    }
    pub fn get(&self, id: TopicId) -> Option<TopicMeta> {
        self.node(id).map(|n| TopicMeta {
            id,
            terminal: n.terminal,
            subtree_message_count: n.count,
            direct_message_count: n.direct_count,
            latest_message: n.latest,
            last_received_at: n.last_received_at,
        })
    }
    pub fn topic(&self, id: TopicId) -> Option<String> {
        let mut current = id;
        let mut parts = Vec::new();
        loop {
            let n = self.node(current)?;
            match (n.parent, n.segment) {
                (Some(parent), Some(segment)) => {
                    parts.push(self.segments[segment].as_ref());
                    current = parent;
                }
                (None, None) => break,
                _ => return None,
            }
        }
        parts.reverse();
        Some(parts.join("/"))
    }
    pub fn find(&self, topic: &TopicName) -> Option<TopicId> {
        let mut id = TopicId(0);
        for part in topic.as_str().split('/') {
            id = *self.node(id)?.children.get(self.segment_ids.get(part)?)?;
        }
        self.node(id)?.terminal.then_some(id)
    }
    /// Searches terminal topics. Result size is bounded by max_nodes; run off UI thread.
    pub fn has_children(&self, id: TopicId) -> bool {
        self.node(id).is_some_and(|node| !node.children.is_empty())
    }
    /// Bounded scan of terminal topics, including reserved system namespaces.
    pub fn terminal_topics(&self, needle: &str, limit: usize) -> (Vec<TopicId>, bool) {
        let mut out = Vec::new();
        for index in 1..self.nodes.len() {
            let id = TopicId(index as u64);
            if self.nodes[index].terminal
                && self.topic(id).is_some_and(|name| name.contains(needle))
            {
                if out.len() == limit {
                    return (out, true);
                }
                out.push(id);
            }
        }
        (out, false)
    }
    pub fn matching(&self, filter: &TopicFilter) -> Vec<TopicId> {
        (1..self.nodes.len())
            .filter_map(|i| {
                let id = TopicId(i as u64);
                (self.nodes[i].terminal && matches_filter(filter, &self.topic(id)?)).then_some(id)
            })
            .collect()
    }
}

/// Apply MQTT wildcards to the validated effective filter, preserving empty levels.
pub fn matches_filter(filter: &TopicFilter, topic: &str) -> bool {
    let effective = filter.effective_filter();
    if topic.starts_with('$') && !effective.starts_with('$') {
        return false;
    }
    let mut levels = topic.split('/');
    for part in effective.split('/') {
        if part == "#" {
            return true;
        }
        match levels.next() {
            Some(level) if part == "+" || part == level => {}
            _ => return false,
        }
    }
    levels.next().is_none()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisibleRow {
    pub id: TopicId,
    pub depth: usize,
}
/// Snapshot of visible nodes. Expansion and collapse modify only the affected range.
/// Call refresh after trie insertions to reconcile newly visible nodes.
pub struct VisibleRowIndex {
    owner: Arc<()>,
    expanded: HashSet<TopicId>,
    rows: Vec<VisibleRow>,
}
impl VisibleRowIndex {
    pub fn new(trie: &TopicTrie) -> Self {
        let rows = trie.nodes[0]
            .children
            .values()
            .map(|&id| VisibleRow { id, depth: 0 })
            .collect();
        Self {
            owner: Arc::clone(&trie.owner),
            expanded: HashSet::new(),
            rows,
        }
    }
    pub fn rows(&self) -> &[VisibleRow] {
        &self.rows
    }
    pub fn is_expanded(&self, id: TopicId) -> bool {
        self.expanded.contains(&id)
    }
    pub fn expand(&mut self, trie: &TopicTrie, id: TopicId) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        let node = trie.node(id).ok_or(Error::UnknownTopic)?;
        let Some(pos) = self.rows.iter().position(|row| row.id == id) else {
            return Err(Error::UnknownTopic);
        };
        if !self.expanded.insert(id) {
            return Ok(());
        }
        let depth = self.rows[pos].depth + 1;
        let mut add = Vec::new();
        let mut stack: Vec<_> = node
            .children
            .values()
            .rev()
            .map(|&child| VisibleRow { id: child, depth })
            .collect();
        while let Some(row) = stack.pop() {
            add.push(row);
            if self.expanded.contains(&row.id) {
                stack.extend(
                    trie.node(row.id)
                        .unwrap()
                        .children
                        .values()
                        .rev()
                        .map(|&child| VisibleRow {
                            id: child,
                            depth: row.depth + 1,
                        }),
                );
            }
        }
        self.rows.splice(pos + 1..pos + 1, add);
        Ok(())
    }
    pub fn collapse(&mut self, id: TopicId) -> Result<(), Error> {
        let Some(pos) = self.rows.iter().position(|row| row.id == id) else {
            return Err(Error::UnknownTopic);
        };
        self.expanded.remove(&id);
        let depth = self.rows[pos].depth;
        let end = (pos + 1..self.rows.len())
            .find(|&i| self.rows[i].depth <= depth)
            .unwrap_or(self.rows.len());
        self.rows.drain(pos + 1..end);
        Ok(())
    }
    /// Reconcile after insertions without modifying or rebuilding the trie.
    pub fn refresh(&mut self, trie: &TopicTrie) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        let mut rows = Vec::new();
        let mut stack: Vec<_> = trie.nodes[0]
            .children
            .values()
            .rev()
            .map(|&id| VisibleRow { id, depth: 0 })
            .collect();
        while let Some(row) = stack.pop() {
            rows.push(row);
            if self.expanded.contains(&row.id) {
                stack.extend(
                    trie.node(row.id)
                        .unwrap()
                        .children
                        .values()
                        .rev()
                        .map(|&id| VisibleRow {
                            id,
                            depth: row.depth + 1,
                        }),
                );
            }
        }
        self.rows = rows;
        Ok(())
    }
    pub fn viewport(&self, start: usize, len: usize) -> &[VisibleRow] {
        let start = start.min(self.rows.len());
        &self.rows[start..start.saturating_add(len).min(self.rows.len())]
    }
}

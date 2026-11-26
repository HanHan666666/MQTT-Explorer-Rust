//! Bounded topic trie and independently maintained virtual-list row index.
//! Search is synchronous: callers must schedule large scans off the UI thread.
use domain::{MessageId, TopicFilter, TopicId, TopicName};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::SystemTime,
};
use thiserror::Error;

mod search;
pub use search::FilteredRow;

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
    direct_latest: Option<MessageId>,
    direct_last_received_at: Option<SystemTime>,
    direct_has_payload: bool,
    subtree_topics_with_payload: usize,
    last_received_at: Option<SystemTime>,
}
// Match archive ordering: latest receive time, then highest message ID.
fn is_newer(
    message: MessageId,
    at: SystemTime,
    previous_message: Option<MessageId>,
    previous_at: Option<SystemTime>,
) -> bool {
    previous_at.is_none_or(|old| {
        at > old || (at == old && previous_message.is_none_or(|id| message.0 > id.0))
    })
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
            direct_latest: None,
            direct_last_received_at: None,
            direct_has_payload: false,
            subtree_topics_with_payload: 0,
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
    /// Topics with a nonempty latest value, including the node itself.
    pub subtree_topics_with_payload: usize,
    pub direct_message_count: u64,
    pub direct_latest_message: Option<MessageId>,
    pub direct_last_received_at: Option<SystemTime>,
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
    /// Records a caller-provided receive time.
    pub fn record_at(
        &mut self,
        topic: &TopicName,
        message: MessageId,
        received_at: SystemTime,
    ) -> Result<TopicId, Error> {
        let id = self.ensure(topic)?;
        self.record_existing(id, message, received_at, true)?;
        Ok(id)
    }
    /// Creates a topic path without recording a message, for archive index restoration.
    pub fn ensure(&mut self, topic: &TopicName) -> Result<TopicId, Error> {
        if let Some(id) = self.find(topic) {
            return Ok(id);
        }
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
        }
        self.nodes[current.0 as usize].terminal = true;
        Ok(current)
    }
    /// Records a message at a path already created by ensure.
    pub fn record_existing(
        &mut self,
        id: TopicId,
        message: MessageId,
        at: SystemTime,
        has_payload: bool,
    ) -> Result<(), Error> {
        self.add_message_aggregate(id, 1, Some((message, at, has_payload)))
    }
    /// Clears message aggregates while retaining topic IDs and paths. Any visible
    /// row index must be refreshed after aggregates are rebuilt.
    pub fn reset_message_aggregates(&mut self) {
        for node in &mut self.nodes {
            node.count = 0;
            node.direct_count = 0;
            node.direct_latest = None;
            node.direct_last_received_at = None;
            node.direct_has_payload = false;
            node.subtree_topics_with_payload = 0;
            node.latest = None;
            node.last_received_at = None;
        }
    }
    /// Adds an aggregate for one existing terminal topic and its ancestors.
    /// Work is proportional to topic depth, independent of the message count.
    /// Call once per disjoint batch of messages to avoid double counting.
    pub fn add_message_aggregate(
        &mut self,
        id: TopicId,
        count: u64,
        latest: Option<(MessageId, SystemTime, bool)>,
    ) -> Result<(), Error> {
        if !self.node(id).is_some_and(|node| node.terminal) {
            return Err(Error::UnknownTopic);
        }
        let node = &mut self.nodes[id.0 as usize];
        node.direct_count = node.direct_count.saturating_add(count);
        let was_counted = node.direct_has_payload;
        if let Some((message, at, has_payload)) = latest
            && is_newer(
                message,
                at,
                node.direct_latest,
                node.direct_last_received_at,
            )
        {
            node.direct_latest = Some(message);
            node.direct_last_received_at = Some(at);
            node.direct_has_payload = has_payload;
        }
        let is_counted = node.direct_has_payload;
        let mut current = Some(id);
        while let Some(node_id) = current {
            let node = &mut self.nodes[node_id.0 as usize];
            node.count = node.count.saturating_add(count);
            match (was_counted, is_counted) {
                (false, true) => node.subtree_topics_with_payload += 1,
                (true, false) => node.subtree_topics_with_payload -= 1,
                _ => {}
            }
            if let Some((message, at, _)) = latest
                && is_newer(message, at, node.latest, node.last_received_at)
            {
                node.latest = Some(message);
                node.last_received_at = Some(at);
            }
            current = node.parent;
        }
        Ok(())
    }
    pub fn get(&self, id: TopicId) -> Option<TopicMeta> {
        self.node(id).map(|n| TopicMeta {
            id,
            terminal: n.terminal,
            subtree_message_count: n.count,
            subtree_topics_with_payload: n.subtree_topics_with_payload,
            direct_message_count: n.direct_count,
            direct_latest_message: n.direct_latest,
            direct_last_received_at: n.direct_last_received_at,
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
        let id = self.find_node(topic.as_str())?;
        self.node(id)?.terminal.then_some(id)
    }
    /// Resolves a display path, including structural ancestors and a leading
    /// empty level. The invisible synthetic root has no path and is excluded.
    pub fn find_node(&self, path: &str) -> Option<TopicId> {
        let mut id = TopicId(0);
        for part in path.split('/') {
            id = *self.node(id)?.children.get(self.segment_ids.get(part)?)?;
        }
        Some(id)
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
/// Sibling ordering within each level of the visible hierarchy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RowOrder {
    #[default]
    Default,
    Alphabetical,
    Messages,
    Topics,
}

/// Snapshot of visible nodes. Expansion and collapse modify only the affected range.
/// Call refresh after trie insertions or message updates to reconcile rows and counts.
pub struct VisibleRowIndex {
    owner: Arc<()>,
    expanded: HashSet<TopicId>,
    auto_considered: HashSet<TopicId>,
    order: RowOrder,
    rows: Vec<VisibleRow>,
}
impl VisibleRowIndex {
    pub fn new(trie: &TopicTrie) -> Self {
        let mut index = Self {
            owner: Arc::clone(&trie.owner),
            expanded: HashSet::new(),
            auto_considered: HashSet::new(),
            order: RowOrder::Default,
            rows: Vec::new(),
        };
        // A newly created index always belongs to this trie.
        index.refresh(trie).expect("new index belongs to trie");
        index
    }
    pub fn rows(&self) -> &[VisibleRow] {
        &self.rows
    }
    pub fn is_expanded(&self, id: TopicId) -> bool {
        self.expanded.contains(&id)
    }
    /// Changes sibling order while preserving expansion state and hierarchy.
    pub fn set_order(&mut self, trie: &TopicTrie, order: RowOrder) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        self.order = order;
        self.refresh(trie)
    }
    /// Automatically expands each newly encountered branch once if it has at most
    /// `limit` direct children. Manual expansion and collapse take precedence on
    /// later calls. New branches are considered even beneath a collapsed parent.
    pub fn auto_expand(&mut self, trie: &TopicTrie, limit: usize) -> Result<(), Error> {
        self.refresh_with_preferences(trie, self.order, limit)
    }
    /// Apply both preferences in one pass. The first-level-only mode does not
    /// inspect hidden branches unless they have been explicitly opened.
    pub fn refresh_with_preferences(
        &mut self,
        trie: &TopicTrie,
        order: RowOrder,
        limit: usize,
    ) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        self.order = order;
        if limit > 0 {
            for (index, node) in trie.nodes.iter().enumerate().skip(1) {
                let id = TopicId(index as u64);
                if !node.children.is_empty()
                    && self.auto_considered.insert(id)
                    && node.children.len() <= limit
                {
                    self.expanded.insert(id);
                }
            }
        }
        self.refresh(trie)
    }
    /// Allows a changed automatic expansion preference to be applied to all branches.
    /// Explicitly call auto_expand afterwards; this clears existing expansion choices.
    pub fn reset_auto_expansion(&mut self) {
        self.auto_considered.clear();
        self.expanded.clear();
    }
    fn children(&self, trie: &TopicTrie, id: TopicId) -> Vec<TopicId> {
        let mut children: Vec<_> = trie.node(id).unwrap().children.values().copied().collect();
        self.order.sort(trie, &mut children);
        children
    }
}

impl RowOrder {
    fn sort(self, trie: &TopicTrie, children: &mut [TopicId]) {
        children.sort_unstable_by(|a, b| {
            let na = &trie.nodes[a.0 as usize];
            let nb = &trie.nodes[b.0 as usize];
            let ordering = match self {
                RowOrder::Default => a.0.cmp(&b.0),
                RowOrder::Alphabetical => {
                    trie.segments[na.segment.unwrap()].cmp(&trie.segments[nb.segment.unwrap()])
                }
                RowOrder::Messages => nb.count.cmp(&na.count),
                RowOrder::Topics => nb
                    .subtree_topics_with_payload
                    .cmp(&na.subtree_topics_with_payload),
            };
            ordering.then_with(|| a.0.cmp(&b.0))
        });
    }
}

impl VisibleRowIndex {
    /// Open only the selected topic's ancestors. Rebuild at most once, even
    /// when a search result is several levels below the ordinary viewport.
    pub fn reveal(&mut self, trie: &TopicTrie, id: TopicId) -> Result<usize, Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        let mut parent = trie.node(id).ok_or(Error::UnknownTopic)?.parent;
        let mut changed = false;
        while let Some(branch) = parent.filter(|&branch| branch != TopicId(0)) {
            self.auto_considered.insert(branch);
            changed |= self.expanded.insert(branch);
            parent = trie.node(branch).and_then(|node| node.parent);
        }
        if changed {
            self.refresh(trie)?;
        }
        self.rows
            .iter()
            .position(|row| row.id == id)
            .ok_or(Error::UnknownTopic)
    }

    pub fn expand(&mut self, trie: &TopicTrie, id: TopicId) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        trie.node(id).ok_or(Error::UnknownTopic)?;
        let Some(pos) = self.rows.iter().position(|row| row.id == id) else {
            return Err(Error::UnknownTopic);
        };
        self.auto_considered.insert(id);
        if !self.expanded.insert(id) {
            return Ok(());
        }
        let depth = self.rows[pos].depth + 1;
        let mut add = Vec::new();
        let mut stack: Vec<_> = self
            .children(trie, id)
            .into_iter()
            .rev()
            .map(|id| VisibleRow { id, depth })
            .collect();
        while let Some(row) = stack.pop() {
            add.push(row);
            if self.expanded.contains(&row.id) {
                stack.extend(
                    self.children(trie, row.id)
                        .into_iter()
                        .rev()
                        .map(|id| VisibleRow {
                            id,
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
        self.auto_considered.insert(id);
        self.expanded.remove(&id);
        let depth = self.rows[pos].depth;
        let end = (pos + 1..self.rows.len())
            .find(|&i| self.rows[i].depth <= depth)
            .unwrap_or(self.rows.len());
        self.rows.drain(pos + 1..end);
        Ok(())
    }
    /// Reconcile after insertions or message updates without rebuilding the trie.
    pub fn refresh(&mut self, trie: &TopicTrie) -> Result<(), Error> {
        if !Arc::ptr_eq(&self.owner, &trie.owner) {
            return Err(Error::WrongTrie);
        }
        let mut rows = Vec::new();
        let mut stack: Vec<_> = self
            .children(trie, TopicId(0))
            .into_iter()
            .rev()
            .map(|id| VisibleRow { id, depth: 0 })
            .collect();
        while let Some(row) = stack.pop() {
            rows.push(row);
            if self.expanded.contains(&row.id) {
                stack.extend(
                    self.children(trie, row.id)
                        .into_iter()
                        .rev()
                        .map(|id| VisibleRow {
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

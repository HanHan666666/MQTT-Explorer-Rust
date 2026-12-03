//! Single-owner bounded in-memory message storage, with no I/O.
//!
//! Archive batches keep the originals until an explicit successful commit.
//! The caller is responsible for bounded queues and for retaining and executing
//! the archive transaction before acknowledging it here.

use bytes::Bytes;
use domain::{ConnectionId, MessageId, MessageMeta, PayloadState, TopicId, UnavailableReason};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ops::Bound::{Excluded, Unbounded};
use std::time::SystemTime;
use thiserror::Error;

/// Byte limits apply to logical payload length, not total process RSS.
#[derive(Clone, Copy, Debug)]
pub struct StoragePolicy {
    /// Hard limit for bytes owned by hot and pending entries together.
    pub hot_bytes: usize,
    /// Maximum accepted size of an individual payload.
    pub hard_payload_bytes: usize,
    pub metadata_count: usize,
    pub read_cache_bytes: usize,
    pub archive_batch_count: usize,
    /// Batch target; a single larger payload may be sent alone.
    pub archive_batch_bytes: usize,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum StoreError {
    #[error("invalid storage policy")]
    InvalidPolicy,
    #[error("payload exceeds the per-message limit")]
    Oversized,
    #[error("hot or metadata capacity exhausted; archive must progress")]
    Backpressure,
    #[error("message identifier already exists")]
    Duplicate,
    #[error("metadata does not match payload or is not hot")]
    InvalidMetadata,
    #[error("an archive batch is already pending")]
    BatchInFlight,
    #[error("archive receipt does not match the active batch")]
    InvalidReceipt,
    #[error("invalid page size")]
    InvalidPageSize,
    #[error("sequence space exhausted")]
    SequenceExhausted,
    #[error("message is not present or is not archived")]
    NotArchived,
}

/// Rejection returns the original metadata and payload without truncating either.
#[derive(Debug)]
pub struct Rejected {
    pub reason: StoreError,
    pub meta: MessageMeta,
    pub payload: Bytes,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub rejected_backpressure: u64,
    pub rejected_oversized: u64,
    pub archive_failures: u64,
}

struct Entry {
    meta: MessageMeta,
    payload: Option<Bytes>,
}
/// Opaque, stable insertion-order cursor; independent of equal timestamps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor(u64);
pub struct Page {
    pub messages: Vec<MessageMeta>,
    pub next: Option<Cursor>,
}
pub struct ArchiveRecord {
    pub meta: MessageMeta,
    pub payload: Bytes,
}
pub struct ArchiveBatch {
    pub token: u64,
    pub records: Vec<ArchiveRecord>,
}
struct ActiveBatch {
    token: u64,
    sequences: Vec<u64>,
}

type TopicKey = (ConnectionId, TopicId);
type PendingKey = (SystemTime, MessageId, u64);

pub struct HotStore {
    policy: StoragePolicy,
    entries: BTreeMap<u64, Entry>,
    // Includes pending entries until their archive transaction is committed.
    unarchived: BTreeSet<u64>,
    // History needs timestamp order even if the wall clock moves backwards.
    // Keep sequence order separately for oldest-insertion-first archive writes.
    pending_by_topic: HashMap<TopicKey, BTreeSet<PendingKey>>,
    ids: HashMap<MessageId, u64>,
    next_sequence: u64,
    next_batch: u64,
    active: Option<ActiveBatch>,
    hot_bytes: usize,
    read_bytes: usize,
    read_cache: HashMap<MessageId, Bytes>,
    read_lru: VecDeque<MessageId>,
    counters: Counters,
}

impl HotStore {
    pub fn new(policy: StoragePolicy) -> Result<Self, StoreError> {
        if policy.hot_bytes == 0
            || policy.hard_payload_bytes == 0
            || policy.metadata_count == 0
            || policy.archive_batch_count == 0
            || policy.archive_batch_bytes == 0
        {
            return Err(StoreError::InvalidPolicy);
        }
        Ok(Self {
            policy,
            entries: BTreeMap::new(),
            unarchived: BTreeSet::new(),
            pending_by_topic: HashMap::new(),
            ids: HashMap::new(),
            next_sequence: 0,
            next_batch: 0,
            active: None,
            hot_bytes: 0,
            read_bytes: 0,
            read_cache: HashMap::new(),
            read_lru: VecDeque::new(),
            counters: Counters::default(),
        })
    }

    /// Insert complete bytes or return them to the caller. No archive I/O occurs.
    pub fn insert(&mut self, meta: MessageMeta, payload: Bytes) -> Result<(), Box<Rejected>> {
        let reason = if payload.len() > self.policy.hard_payload_bytes {
            self.counters.rejected_oversized = self.counters.rejected_oversized.saturating_add(1);
            Some(StoreError::Oversized)
        } else if meta.payload_len != payload.len() as u64
            || meta.payload_state != PayloadState::Hot
        {
            Some(StoreError::InvalidMetadata)
        } else if self.ids.contains_key(&meta.id) {
            Some(StoreError::Duplicate)
        } else if self.next_sequence == u64::MAX {
            Some(StoreError::SequenceExhausted)
        } else if self
            .hot_bytes
            .checked_add(payload.len())
            .is_none_or(|n| n > self.policy.hot_bytes)
        {
            self.counters.rejected_backpressure =
                self.counters.rejected_backpressure.saturating_add(1);
            Some(StoreError::Backpressure)
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(Box::new(Rejected {
                reason,
                meta,
                payload,
            }));
        }

        if self.entries.len() == self.policy.metadata_count {
            // Only archived metadata may leave this in-memory index; uncommitted
            // messages and their payloads are never discarded to make space.
            let oldest_archived = self.entries.iter().find_map(|(&seq, entry)| {
                (entry.meta.payload_state == PayloadState::Archived).then_some(seq)
            });
            if let Some(seq) = oldest_archived {
                let removed = self.entries.remove(&seq).expect("entry exists");
                debug_assert!(!self.unarchived.contains(&seq));
                self.ids.remove(&removed.meta.id);
                self.remove_cached(removed.meta.id);
            } else {
                self.counters.rejected_backpressure =
                    self.counters.rejected_backpressure.saturating_add(1);
                return Err(Box::new(Rejected {
                    reason: StoreError::Backpressure,
                    meta,
                    payload,
                }));
            }
        }
        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.hot_bytes += payload.len();
        self.ids.insert(meta.id, sequence);
        self.unarchived.insert(sequence);
        self.pending_by_topic
            .entry((meta.connection_id, meta.topic_id))
            .or_default()
            .insert((meta.received_at, meta.id, sequence));
        self.entries.insert(
            sequence,
            Entry {
                meta,
                payload: Some(payload),
            },
        );
        Ok(())
    }

    /// Prepare one oldest-first batch. A large item is alone, never truncated.
    pub fn prepare_archive(&mut self) -> Result<Option<ArchiveBatch>, StoreError> {
        self.prepare_archive_up_to(
            self.policy.archive_batch_count,
            self.policy.archive_batch_bytes,
        )
    }

    /// Allows interactive callers to yield between smaller transactions. The
    /// storage policy remains the upper bound, including for shutdown flushes.
    pub fn prepare_archive_up_to(
        &mut self,
        count: usize,
        bytes: usize,
    ) -> Result<Option<ArchiveBatch>, StoreError> {
        if count == 0 || bytes == 0 {
            return Err(StoreError::InvalidPolicy);
        }
        if self.active.is_some() {
            return Err(StoreError::BatchInFlight);
        }
        let token = self
            .next_batch
            .checked_add(1)
            .ok_or(StoreError::SequenceExhausted)?;
        let mut records = Vec::new();
        let mut sequences = Vec::new();
        let count_limit = count.min(self.policy.archive_batch_count);
        let byte_limit = bytes.min(self.policy.archive_batch_bytes);
        let mut bytes = 0usize;
        for &sequence in &self.unarchived {
            let entry = self
                .entries
                .get_mut(&sequence)
                .expect("unarchived entry exists");
            debug_assert_eq!(entry.meta.payload_state, PayloadState::Hot);
            let payload = entry.payload.as_ref().expect("hot payload exists");
            if !records.is_empty() && payload.len() > byte_limit.saturating_sub(bytes) {
                break;
            }
            bytes += payload.len();
            entry.meta.payload_state = PayloadState::PendingArchive;
            records.push(ArchiveRecord {
                meta: entry.meta.clone(),
                payload: payload.clone(),
            });
            sequences.push(sequence);
            if bytes >= byte_limit || records.len() >= count_limit {
                break;
            }
        }
        if records.is_empty() {
            return Ok(None);
        }
        self.next_batch = token;
        self.active = Some(ActiveBatch { token, sequences });
        Ok(Some(ArchiveBatch { token, records }))
    }

    /// Acknowledge only after the entire matching database transaction commits.
    pub fn commit_archive(&mut self, token: u64, ids: &[MessageId]) -> Result<(), StoreError> {
        self.validate_receipt(token, ids)?;
        let active = self.active.take().expect("validated batch");
        for sequence in active.sequences {
            let removed = self.unarchived.remove(&sequence);
            debug_assert!(removed);
            let entry = self
                .entries
                .get_mut(&sequence)
                .expect("pending entry exists");
            let payload = entry.payload.take().expect("pending payload exists");
            self.hot_bytes -= payload.len();
            entry.meta.payload_state = PayloadState::Archived;
            Self::remove_pending_topic(&mut self.pending_by_topic, sequence, &entry.meta);
        }
        Ok(())
    }

    /// Failed transactions restore hot state without dropping original bytes.
    pub fn fail_archive(&mut self, token: u64, ids: &[MessageId]) -> Result<(), StoreError> {
        self.validate_receipt(token, ids)?;
        let active = self.active.take().expect("validated batch");
        for sequence in active.sequences {
            self.entries
                .get_mut(&sequence)
                .expect("pending entry exists")
                .meta
                .payload_state = PayloadState::Hot;
        }
        self.counters.archive_failures = self.counters.archive_failures.saturating_add(1);
        Ok(())
    }

    fn validate_receipt(&self, token: u64, ids: &[MessageId]) -> Result<(), StoreError> {
        let active = self.active.as_ref().ok_or(StoreError::InvalidReceipt)?;
        if token != active.token
            || ids.len() != active.sequences.len()
            || !active.sequences.iter().zip(ids).all(|(seq, id)| {
                self.entries.get(seq).is_some_and(|entry| {
                    entry.meta.id == *id && entry.meta.payload_state == PayloadState::PendingArchive
                })
            })
        {
            return Err(StoreError::InvalidReceipt);
        }
        Ok(())
    }

    /// Pages are newest insertion first. A cursor excludes all newer arrivals.
    pub fn page(
        &self,
        connection: ConnectionId,
        topic: Option<TopicId>,
        before: Option<Cursor>,
        limit: usize,
    ) -> Result<Page, StoreError> {
        const MAX_PAGE: usize = 500;
        if limit == 0 || limit > MAX_PAGE {
            return Err(StoreError::InvalidPageSize);
        }
        let upper = before.map_or(u64::MAX, |cursor| cursor.0);
        let mut matches = self.entries.range(..upper).rev().filter(|(_, entry)| {
            entry.meta.connection_id == connection
                && topic.is_none_or(|topic| entry.meta.topic_id == topic)
        });
        let mut messages = Vec::with_capacity(limit);
        let mut last = None;
        for (&sequence, entry) in matches.by_ref().take(limit) {
            messages.push(entry.meta.clone());
            last = Some(Cursor(sequence));
        }
        let next = if matches.next().is_some() { last } else { None };
        Ok(Page { messages, next })
    }

    pub fn hot_payload(&self, id: MessageId) -> Option<Bytes> {
        self.ids
            .get(&id)
            .and_then(|seq| self.entries.get(seq))
            .and_then(|entry| entry.payload.clone())
    }
    pub fn hot_bytes(&self) -> usize {
        self.hot_bytes
    }
    pub fn metadata_len(&self) -> usize {
        self.entries.len()
    }
    /// Forget up to `max` oldest archived metadata entries, preserving durable
    /// archive data and every hot or pending payload.
    pub fn forget_archived(&mut self, max: usize) -> usize {
        let sequences: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(&seq, entry)| {
                (entry.meta.payload_state == PayloadState::Archived).then_some(seq)
            })
            .take(max)
            .collect();
        for seq in &sequences {
            let entry = self.entries.remove(seq).expect("selected entry");
            debug_assert!(!self.unarchived.contains(seq));
            self.ids.remove(&entry.meta.id);
            self.remove_cached(entry.meta.id);
        }
        sequences.len()
    }
    /// Visit bounded in-memory metadata without cloning the complete index.
    pub fn visit_metadata(&self, mut visitor: impl FnMut(&MessageMeta)) {
        for entry in self.entries.values() {
            visitor(&entry.meta);
        }
    }
    /// Visit only messages whose archive transaction has not committed yet.
    /// History reads merge these with SQLite results, so archived entries must
    /// not add work even if their metadata is still retained in memory.
    pub fn visit_unarchived_metadata(&self, mut visitor: impl FnMut(&MessageMeta)) {
        for sequence in &self.unarchived {
            visitor(&self.entries[sequence].meta);
        }
    }

    pub fn visit_pending_topics(
        &self,
        connection: ConnectionId,
        mut visitor: impl FnMut(&MessageMeta, usize),
    ) {
        for ((id, _), entries) in &self.pending_by_topic {
            if *id == connection
                && let Some(&(_, _, sequence)) = entries.last()
            {
                visitor(&self.entries[&sequence].meta, entries.len());
            }
        }
    }

    /// Visit a single topic's pending history in newest-first keyset order.
    /// Both hot and pending-archive data remain visible until commit succeeds.
    pub fn visit_unarchived_topic(
        &self,
        connection: ConnectionId,
        topic: TopicId,
        before: Option<(SystemTime, MessageId)>,
        limit: usize,
        mut visitor: impl FnMut(&MessageMeta),
    ) {
        if let Some(entries) = self.pending_by_topic.get(&(connection, topic)) {
            let end = before.map_or(Unbounded, |(at, id)| Excluded((at, id, 0)));
            for &(_, _, sequence) in entries.range((Unbounded, end)).rev().take(limit) {
                visitor(&self.entries[&sequence].meta);
            }
        }
    }

    fn remove_pending_topic(
        index: &mut HashMap<TopicKey, BTreeSet<PendingKey>>,
        sequence: u64,
        meta: &MessageMeta,
    ) {
        let topic = (meta.connection_id, meta.topic_id);
        let entries = index.get_mut(&topic).expect("uncommitted topic is indexed");
        let removed = entries.remove(&(meta.received_at, meta.id, sequence));
        debug_assert!(removed);
        if entries.is_empty() {
            index.remove(&topic);
        }
    }
    pub fn counters(&self) -> Counters {
        self.counters
    }
    pub fn policy(&self) -> StoragePolicy {
        self.policy
    }
    pub fn read_cache_bytes(&self) -> usize {
        self.read_bytes
    }
    pub fn metadata(&self, id: MessageId) -> Option<&MessageMeta> {
        self.ids
            .get(&id)
            .and_then(|seq| self.entries.get(seq))
            .map(|entry| &entry.meta)
    }
    pub fn unarchived_count(&self) -> usize {
        self.unarchived.len()
    }

    /// Mark a pruned archive payload unavailable and invalidate its cached copy.
    /// All IDs are validated first; a missing or non-archived ID changes nothing.
    pub fn mark_unavailable(
        &mut self,
        ids: &[MessageId],
        reason: UnavailableReason,
    ) -> Result<(), StoreError> {
        if ids.iter().any(|id| {
            !self
                .metadata(*id)
                .is_some_and(|meta| meta.payload_state == PayloadState::Archived)
        }) {
            return Err(StoreError::NotArchived);
        }
        for id in ids {
            let seq = self.ids[id];
            self.entries
                .get_mut(&seq)
                .expect("validated entry")
                .meta
                .payload_state = PayloadState::Unavailable(reason.clone());
            self.remove_cached(*id);
        }
        Ok(())
    }

    /// Clear a connection only when no archive batch is active. The owner must
    /// first resolve archive I/O and separately clear its durable history.
    pub fn clear_connection(&mut self, connection: ConnectionId) -> Result<usize, StoreError> {
        if self.active.is_some() {
            return Err(StoreError::BatchInFlight);
        }
        let sequences: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(&seq, entry)| (entry.meta.connection_id == connection).then_some(seq))
            .collect();
        for seq in &sequences {
            let entry = self.entries.remove(seq).expect("selected entry");
            if self.unarchived.remove(seq) {
                Self::remove_pending_topic(&mut self.pending_by_topic, *seq, &entry.meta);
            }
            self.hot_bytes -= entry.payload.as_ref().map_or(0, Bytes::len);
            self.ids.remove(&entry.meta.id);
            self.remove_cached(entry.meta.id);
        }
        Ok(sequences.len())
    }

    /// Cache full bytes fetched elsewhere. Returns false if too large to cache.
    pub fn cache_read(&mut self, id: MessageId, payload: Bytes) -> bool {
        if !self
            .ids
            .get(&id)
            .and_then(|seq| self.entries.get(seq))
            .is_some_and(|entry| {
                entry.meta.payload_state == PayloadState::Archived
                    && entry.meta.payload_len == payload.len() as u64
            })
            || payload.len() > self.policy.read_cache_bytes
        {
            return false;
        }
        self.remove_cached(id);
        while payload.len() > self.policy.read_cache_bytes - self.read_bytes {
            let oldest = self.read_lru.front().copied().expect("cache has bytes");
            self.remove_cached(oldest);
        }
        self.read_bytes += payload.len();
        self.read_lru.push_back(id);
        self.read_cache.insert(id, payload);
        true
    }
    pub fn cached_read(&mut self, id: MessageId) -> Option<Bytes> {
        let bytes = self.read_cache.get(&id)?.clone();
        self.read_lru.retain(|item| *item != id);
        self.read_lru.push_back(id);
        Some(bytes)
    }
    fn remove_cached(&mut self, id: MessageId) {
        if let Some(value) = self.read_cache.remove(&id) {
            self.read_bytes -= value.len();
        }
        self.read_lru.retain(|item| *item != id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::QoS;
    use std::time::UNIX_EPOCH;

    fn policy() -> StoragePolicy {
        StoragePolicy {
            hot_bytes: 8,
            hard_payload_bytes: 8,
            metadata_count: 2,
            read_cache_bytes: 4,
            archive_batch_count: 2,
            archive_batch_bytes: 4,
        }
    }
    fn meta(connection_id: ConnectionId, topic_id: TopicId, len: usize) -> MessageMeta {
        MessageMeta {
            id: MessageId::new(),
            connection_id,
            topic_id,
            received_at: UNIX_EPOCH,
            qos: QoS::AtMostOnce,
            retain: false,
            duplicate: false,
            payload_len: len as u64,
            properties: None,
            payload_state: PayloadState::Hot,
        }
    }
    fn ids(batch: &ArchiveBatch) -> Vec<MessageId> {
        batch.records.iter().map(|item| item.meta.id).collect()
    }

    #[test]
    fn backpressure_failure_and_commit_preserve_original_until_receipt() {
        let mut store = HotStore::new(policy()).unwrap();
        let connection = ConnectionId::new();
        let first = meta(connection, TopicId(1), 4);
        let second = meta(connection, TopicId(1), 4);
        store
            .insert(first.clone(), Bytes::from_static(b"abcd"))
            .unwrap();
        store
            .insert(second.clone(), Bytes::from_static(b"efgh"))
            .unwrap();
        let rejected = store
            .insert(meta(connection, TopicId(1), 1), Bytes::from_static(b"x"))
            .unwrap_err();
        assert_eq!(rejected.reason, StoreError::Backpressure);
        assert_eq!(rejected.payload, Bytes::from_static(b"x"));
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(
            store.hot_payload(first.id).unwrap(),
            Bytes::from_static(b"abcd")
        );
        assert_eq!(
            store.commit_archive(batch.token, &[]),
            Err(StoreError::InvalidReceipt)
        );
        assert_eq!(store.hot_bytes(), 8);
        store.fail_archive(batch.token, &ids(&batch)).unwrap();
        assert_eq!(store.counters().archive_failures, 1);
        assert_eq!(
            store.hot_payload(first.id).unwrap(),
            Bytes::from_static(b"abcd")
        );
        let batch = store.prepare_archive().unwrap().unwrap();
        store.commit_archive(batch.token, &ids(&batch)).unwrap();
        assert_eq!(store.hot_bytes(), 4);
        assert!(store.hot_payload(first.id).is_none());
        store.insert(rejected.meta, rejected.payload).unwrap();
        assert_eq!(store.metadata_len(), 2);
    }

    #[test]
    fn pending_topic_pages_survive_write_failure_and_exclude_commits() {
        use std::time::Duration;

        let mut store = HotStore::new(StoragePolicy {
            hot_bytes: 100,
            metadata_count: 10,
            ..policy()
        })
        .unwrap();
        let connection = ConnectionId::new();
        let unrelated = ConnectionId::new();
        let topic = TopicId(1);
        let first = meta(connection, topic, 1);
        let mut newest = meta(connection, topic, 1);
        newest.received_at += Duration::from_secs(2);
        let mut middle = meta(connection, topic, 1);
        middle.received_at += Duration::from_secs(1);
        let other_profile = meta(unrelated, topic, 1);
        let other_topic = meta(connection, TopicId(2), 1);
        for item in [&first, &newest, &middle, &other_profile, &other_topic] {
            store
                .insert(item.clone(), Bytes::from_static(b"x"))
                .unwrap();
        }
        let collect = |store: &HotStore, before, limit| {
            let mut result = Vec::new();
            store.visit_unarchived_topic(connection, topic, before, limit, |m| result.push(m.id));
            result
        };
        assert_eq!(collect(&store, None, 2), [newest.id, middle.id]);
        let cursor = Some((middle.received_at, middle.id));
        assert_eq!(collect(&store, cursor, 2), [first.id]);

        let batch = store.prepare_archive_up_to(1, 1).unwrap().unwrap();
        assert_eq!(ids(&batch), [first.id]);
        assert_eq!(collect(&store, cursor, 2), [first.id]);
        store.fail_archive(batch.token, &[first.id]).unwrap();
        assert_eq!(collect(&store, cursor, 2), [first.id]);
        assert_eq!(store.hot_payload(first.id), Some(Bytes::from_static(b"x")));

        let batch = store.prepare_archive_up_to(1, 1).unwrap().unwrap();
        store.commit_archive(batch.token, &[first.id]).unwrap();
        assert!(collect(&store, cursor, 2).is_empty());
        assert_eq!(store.clear_connection(connection), Ok(4));
        assert!(collect(&store, None, 2).is_empty());
        assert_eq!(
            store.hot_payload(other_profile.id),
            Some(Bytes::from_static(b"x"))
        );
    }

    #[test]
    fn metadata_cap_rejects_when_no_archived_entry_can_be_evicted() {
        let mut store = HotStore::new(policy()).unwrap();
        let c = ConnectionId::new();
        store.insert(meta(c, TopicId(1), 0), Bytes::new()).unwrap();
        store.insert(meta(c, TopicId(1), 0), Bytes::new()).unwrap();
        assert_eq!(
            store
                .insert(meta(c, TopicId(1), 0), Bytes::new())
                .unwrap_err()
                .reason,
            StoreError::Backpressure
        );
        assert_eq!(store.metadata_len(), 2);
    }

    #[test]
    fn large_binary_is_alone_in_batch_and_oversized_is_returned() {
        let limit = 16 * 1024 * 1024;
        let mut store = HotStore::new(StoragePolicy {
            hot_bytes: limit,
            hard_payload_bytes: limit,
            ..policy()
        })
        .unwrap();
        let c = ConnectionId::new();
        let payload = Bytes::from(vec![0xff; limit]);
        store
            .insert(meta(c, TopicId(2), payload.len()), payload.clone())
            .unwrap();
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(batch.records.len(), 1);
        assert_eq!(batch.records[0].payload, payload);
        let too_big = Bytes::from(vec![0u8; limit + 1]);
        let rejected = store
            .insert(meta(c, TopicId(2), too_big.len()), too_big.clone())
            .unwrap_err();
        assert_eq!(rejected.reason, StoreError::Oversized);
        assert_eq!(rejected.payload, too_big);
    }

    #[test]
    fn pages_keep_anchor_with_equal_timestamps_and_new_arrivals() {
        let mut store = HotStore::new(StoragePolicy {
            metadata_count: 10,
            ..policy()
        })
        .unwrap();
        let c = ConnectionId::new();
        let entries: Vec<_> = (0..4).map(|_| meta(c, TopicId(7), 0)).collect();
        for entry in &entries {
            store.insert(entry.clone(), Bytes::new()).unwrap();
        }
        let first = store.page(c, Some(TopicId(7)), None, 2).unwrap();
        assert_eq!(
            first.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![entries[3].id, entries[2].id]
        );
        store.insert(meta(c, TopicId(7), 0), Bytes::new()).unwrap();
        let second = store.page(c, Some(TopicId(7)), first.next, 2).unwrap();
        assert_eq!(
            second.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![entries[1].id, entries[0].id]
        );
        assert!(second.next.is_none());
    }

    #[test]
    fn archived_read_cache_is_lru_and_counted() {
        let mut store = HotStore::new(policy()).unwrap();
        let c = ConnectionId::new();
        let a = meta(c, TopicId(1), 2);
        let b = meta(c, TopicId(1), 2);
        store.insert(a.clone(), Bytes::from_static(b"aa")).unwrap();
        store.insert(b.clone(), Bytes::from_static(b"bb")).unwrap();
        let batch = store.prepare_archive().unwrap().unwrap();
        store.commit_archive(batch.token, &ids(&batch)).unwrap();
        assert!(store.cache_read(a.id, Bytes::from_static(b"aa")));
        assert!(store.cache_read(b.id, Bytes::from_static(b"bb")));
        assert_eq!(store.cached_read(a.id), Some(Bytes::from_static(b"aa")));
        assert!(!store.cache_read(a.id, Bytes::from_static(b"bad")));
        assert_eq!(store.read_bytes, 4);
    }

    #[test]
    fn unavailable_and_clear_preserve_batch_and_cache_contracts() {
        let mut store = HotStore::new(policy()).unwrap();
        let c = ConnectionId::new();
        let a = meta(c, TopicId(1), 2);
        let b = meta(c, TopicId(1), 2);
        store.insert(a.clone(), Bytes::from_static(b"aa")).unwrap();
        store.insert(b.clone(), Bytes::from_static(b"bb")).unwrap();
        assert_eq!(store.unarchived_count(), 2);
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(store.clear_connection(c), Err(StoreError::BatchInFlight));
        store.commit_archive(batch.token, &ids(&batch)).unwrap();
        assert_eq!(store.unarchived_count(), 0);
        assert!(store.cache_read(a.id, Bytes::from_static(b"aa")));
        assert_eq!(
            store.mark_unavailable(&[a.id, MessageId::new()], UnavailableReason::Evicted),
            Err(StoreError::NotArchived)
        );
        assert_eq!(store.read_cache_bytes(), 2);
        store
            .mark_unavailable(&[a.id], UnavailableReason::Evicted)
            .unwrap();
        assert_eq!(
            store.metadata(a.id).unwrap().payload_state,
            PayloadState::Unavailable(UnavailableReason::Evicted)
        );
        assert_eq!(store.read_cache_bytes(), 0);
        assert_eq!(store.clear_connection(c).unwrap(), 2);
        assert_eq!(store.metadata_len(), 0);
        assert_eq!(store.hot_bytes(), 0);
    }

    #[test]
    fn retry_and_receipts_preserve_fifo_with_new_arrivals() {
        let mut store = HotStore::new(StoragePolicy {
            metadata_count: 8,
            archive_batch_count: 2,
            ..policy()
        })
        .unwrap();
        let c = ConnectionId::new();
        let entries: Vec<_> = (0..4).map(|_| meta(c, TopicId(1), 1)).collect();
        for entry in &entries[..3] {
            store
                .insert(entry.clone(), Bytes::from_static(b"x"))
                .unwrap();
        }
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(ids(&batch), vec![entries[0].id, entries[1].id]);
        assert_eq!(store.unarchived_count(), 3);
        store
            .insert(entries[3].clone(), Bytes::from_static(b"x"))
            .unwrap();
        assert!(matches!(
            store.prepare_archive(),
            Err(StoreError::BatchInFlight)
        ));
        assert_eq!(
            store.commit_archive(batch.token, &[entries[1].id, entries[0].id]),
            Err(StoreError::InvalidReceipt)
        );
        assert_eq!(store.unarchived_count(), 4);
        store.fail_archive(batch.token, &ids(&batch)).unwrap();
        let retry = store.prepare_archive().unwrap().unwrap();
        assert_eq!(ids(&retry), ids(&batch));
        assert_ne!(retry.token, batch.token);
        assert_eq!(
            store.commit_archive(batch.token, &ids(&retry)),
            Err(StoreError::InvalidReceipt)
        );
        store.commit_archive(retry.token, &ids(&retry)).unwrap();
        assert_eq!(store.unarchived_count(), 2);
        let next = store.prepare_archive().unwrap().unwrap();
        assert_eq!(ids(&next), vec![entries[2].id, entries[3].id]);
        store.commit_archive(next.token, &ids(&next)).unwrap();
        assert!(store.prepare_archive().unwrap().is_none());
    }

    #[test]
    fn clear_and_metadata_eviction_keep_candidates_consistent() {
        let mut store = HotStore::new(StoragePolicy {
            metadata_count: 3,
            archive_batch_count: 1,
            ..policy()
        })
        .unwrap();
        let a = ConnectionId::new();
        let b = ConnectionId::new();
        let archived = meta(a, TopicId(1), 1);
        let cleared = meta(a, TopicId(1), 1);
        let retained = meta(b, TopicId(1), 1);
        for entry in [&archived, &cleared, &retained] {
            store
                .insert(entry.clone(), Bytes::from_static(b"x"))
                .unwrap();
        }
        let batch = store.prepare_archive().unwrap().unwrap();
        store.commit_archive(batch.token, &ids(&batch)).unwrap();
        let newest = meta(b, TopicId(1), 1);
        store
            .insert(newest.clone(), Bytes::from_static(b"x"))
            .unwrap();
        assert!(store.metadata(archived.id).is_none());
        assert_eq!(store.clear_connection(a).unwrap(), 1);
        assert_eq!(store.unarchived_count(), 2);
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(ids(&batch), vec![retained.id]);
        store.commit_archive(batch.token, &ids(&batch)).unwrap();
        assert_eq!(store.forget_archived(1), 1);
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(ids(&batch), vec![newest.id]);
    }

    #[test]
    fn prepare_indexes_only_unarchived_entries_after_large_history() {
        const HISTORY: usize = 10_000;
        let mut store = HotStore::new(StoragePolicy {
            metadata_count: HISTORY + 2,
            archive_batch_count: 1,
            ..policy()
        })
        .unwrap();
        let c = ConnectionId::new();
        for _ in 0..HISTORY {
            store.insert(meta(c, TopicId(1), 0), Bytes::new()).unwrap();
            let batch = store.prepare_archive().unwrap().unwrap();
            store.commit_archive(batch.token, &ids(&batch)).unwrap();
        }
        assert_eq!(store.metadata_len(), HISTORY);
        assert!(store.unarchived.is_empty());
        assert!(store.prepare_archive().unwrap().is_none());
        let next = meta(c, TopicId(1), 1);
        store
            .insert(next.clone(), Bytes::from_static(b"x"))
            .unwrap();
        assert_eq!(store.unarchived.len(), 1);
        let batch = store.prepare_archive().unwrap().unwrap();
        assert_eq!(ids(&batch), vec![next.id]);
        assert_eq!(store.unarchived_count(), 1);
        let mut visited = Vec::new();
        store.visit_unarchived_metadata(|meta| visited.push((meta.id, meta.payload_state.clone())));
        assert_eq!(visited, [(next.id, PayloadState::PendingArchive)]);
        store.commit_archive(batch.token, &ids(&batch)).unwrap();
        assert!(store.unarchived.is_empty());
        store.visit_unarchived_metadata(|_| panic!("committed metadata must not be visited"));
    }
}

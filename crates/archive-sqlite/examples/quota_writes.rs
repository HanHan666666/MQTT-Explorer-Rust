//! Compare quota maintenance on disposable Linux storage using the real archive.
use archive_sqlite::repository::{ArchiveRecord, PayloadLookup, Repository, RetentionPolicy};
use bytes::Bytes;
use domain::{ConnectionId, MessageId, MessageMeta, PayloadState, QoS, TopicId, TopicName};
use std::{
    error::Error,
    fs,
    num::NonZeroU16,
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};
use uuid::Uuid;

const SEED: usize = 12_000;
const PRUNE: usize = 4_000;
const CACHE_MIB: NonZeroU16 = NonZeroU16::new(8).expect("fixture uses a nonzero page cache");

fn record(sequence: usize) -> Result<ArchiveRecord, Box<dyn Error>> {
    let mut payload = vec![0x5a; 1024];
    payload[..8].copy_from_slice(&(sequence as u64).to_le_bytes());
    // Spread otherwise reproducible IDs across the UUID index, as on live intake.
    let id = Uuid::from_u64_pair(
        (sequence as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15),
        sequence as u64 + 1,
    );
    let topic = sequence % 64;
    Ok(ArchiveRecord {
        topic: TopicName::new(format!("probe/sensor/{topic}"))?,
        meta: MessageMeta {
            id: MessageId(id),
            connection_id: ConnectionId(Uuid::from_u128(1)),
            topic_id: TopicId(topic as u64),
            received_at: UNIX_EPOCH + Duration::from_nanos(sequence as u64),
            qos: QoS::AtMostOnce,
            retain: false,
            duplicate: false,
            payload_len: payload.len() as u64,
            properties: None,
            payload_state: PayloadState::Hot,
        },
        payload: Bytes::from(payload),
    })
}

fn append(repo: &mut Repository, start: usize, end: usize) -> Result<(), Box<dyn Error>> {
    for first in (start..end).step_by(500) {
        let batch = (first..end.min(first + 500))
            .map(record)
            .collect::<Result<Vec<_>, _>>()?;
        repo.append_batch(&batch)?;
    }
    Ok(())
}

fn counter(path: &str, key: &str) -> Result<u64, Box<dyn Error>> {
    let file = fs::read_to_string(path)?;
    let value = file
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .and_then(|text| text.split_whitespace().next())
        .ok_or("missing Linux process counter")?;
    Ok(value.parse()?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 2 || !matches!(args[0].as_str(), "always-vacuum" | "reuse") {
        return Err("usage: quota_writes <always-vacuum|reuse> <new-directory> (Linux)".into());
    }
    let dir = PathBuf::from(&args[1]);
    fs::create_dir(&dir)?;
    let path = dir.join("history.sqlite");
    let mut repo = Repository::open_with_cache_mib(&path, CACHE_MIB)?;
    append(&mut repo, 0, SEED)?;
    repo.checkpoint()?;
    let seeded_bytes = repo.file_sizes()?.total();
    let before = counter("/proc/self/io", "write_bytes:")?;
    let removed = repo.prune(RetentionPolicy {
        max_messages: Some((SEED - PRUNE) as u64),
        max_logical_bytes: None,
        before: None,
        max_tombstones: 10_000,
    })?;
    if removed.messages != PRUNE as u64 {
        return Err("unexpected number of evictions".into());
    }
    // Isolate the post-prune decision: both modes evict the same rows. The WAL
    // counts toward this budget until the checkpoint copies back its dirty pages.
    let budget = seeded_bytes + seeded_bytes / 5;
    let before_checkpoint = repo.file_sizes()?.total();
    if before_checkpoint <= budget {
        return Err("fixture did not generate quota pressure".into());
    }
    if args[0] == "always-vacuum" {
        repo.checkpoint()?;
        repo.vacuum()?;
        repo.checkpoint()?;
    } else {
        repo.reclaim_after_prune(budget)?;
    }
    let after_maintenance = counter("/proc/self/io", "write_bytes:")?;
    let kept_bytes = repo.file_sizes()?.total();
    if kept_bytes > budget {
        return Err("file budget exceeded after maintenance".into());
    }
    append(&mut repo, SEED, SEED + PRUNE)?;
    repo.checkpoint()?;
    drop(repo);
    let after_refill = counter("/proc/self/io", "write_bytes:")?;
    let peak_rss_kib = counter("/proc/self/status", "VmHWM:")?;

    let repo = Repository::open_with_cache_mib(&path, CACHE_MIB)?;
    for sequence in 0..SEED + PRUNE {
        let expected = record(sequence)?;
        let lookup = repo.payload(expected.meta.id)?;
        if sequence < PRUNE {
            if lookup != PayloadLookup::Expired {
                return Err("missing eviction tombstone".into());
            }
        } else if lookup != PayloadLookup::Present(expected.payload) {
            return Err("readback did not match the source payload".into());
        }
    }
    println!(
        "{}",
        serde_json::json!({"mode": args[0], "seed_files_bytes": seeded_bytes, "budget_bytes": budget,
        "files_before_checkpoint": before_checkpoint, "files_after_maintenance": kept_bytes, "final_database_bytes": fs::metadata(path)?.len(),
        "maintenance_write_bytes": after_maintenance - before, "maintenance_and_refill_write_bytes": after_refill - before,
        "peak_rss_kib": peak_rss_kib, "verified_retained": SEED, "verified_expired": PRUNE})
    );
    Ok(())
}

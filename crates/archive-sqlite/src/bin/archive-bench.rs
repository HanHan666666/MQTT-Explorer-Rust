use archive_sqlite::{Archive, Record};
use bytes::Bytes;
use serde::Serialize;
use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

const MAX_BATCH_BYTES: usize = 4 * 1024 * 1024;

#[derive(Serialize)]
struct FileSizes {
    database_bytes: u64,
    wal_bytes: u64,
}
#[derive(Serialize)]
struct Report {
    rows: usize,
    payload_bytes_per_row: usize,
    payload_bytes_total: u64,
    batch_row_limit: usize,
    batch_byte_limit: usize,
    effective_batch_row_limit: usize,
    batches: usize,
    elapsed_seconds: f64,
    rows_per_second: f64,
    payload_bytes_per_second: f64,
    before_checkpoint: FileSizes,
    after_checkpoint: FileSizes,
    checkpoint_busy: i64,
    checkpoint_log_pages: i64,
    checkpointed_pages: i64,
}

fn sizes(path: &Path) -> Result<FileSizes, Box<dyn Error>> {
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let wal_bytes = match fs::metadata(wal) {
        Ok(meta) => meta.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error.into()),
    };
    Ok(FileSizes {
        database_bytes: fs::metadata(path)?.len(),
        wal_bytes,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 5 {
        return Err(
            "usage: archive-bench <new-db-path> <rows> <payload-bytes> <batch-rows:100-500>".into(),
        );
    }
    let path = PathBuf::from(&args[1]);
    let parse = |index: usize| -> Result<usize, Box<dyn Error>> {
        Ok(args[index].to_string_lossy().parse()?)
    };
    let rows = parse(2)?;
    let payload_bytes = parse(3)?;
    let batch_limit = parse(4)?;
    if rows == 0
        || payload_bytes == 0
        || payload_bytes > MAX_BATCH_BYTES
        || !(100..=500).contains(&batch_limit)
    {
        return Err(
            "rows and payload bytes must be positive, payload <= 4 MiB, and batch rows 100..=500"
                .into(),
        );
    }
    let total_bytes = (rows as u64)
        .checked_mul(payload_bytes as u64)
        .ok_or("payload total overflow")?;
    // Create exclusively to avoid accidentally modifying an existing archive.
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let mut archive = Archive::open(&path)?;
    // One shared buffer bounds workload memory; the byte limit below counts logical
    // payload per row, not resident memory or physical writes made by SQLite.
    let payload = Bytes::from(vec![0x5a; payload_bytes]);
    let actual_limit = batch_limit.min(MAX_BATCH_BYTES / payload_bytes);
    // Throughput includes UUID generation and batch construction, but excludes open,
    // explicit checkpoint and JSON output. Automatic checkpoints may occur in the loop.
    let start = Instant::now();
    let mut completed = 0;
    let mut batches = 0;
    while completed < rows {
        let count = actual_limit.min(rows - completed);
        let records: Vec<_> = (0..count)
            .map(|_| Record {
                id: Uuid::new_v4().to_string(),
                payload: payload.clone(),
            })
            .collect();
        archive.append_batch(&records)?;
        completed += count;
        batches += 1;
    }
    let elapsed_seconds = start.elapsed().as_secs_f64();
    // These are snapshots of actual file sizes, not peak sizes or total bytes written.
    let before_checkpoint = sizes(&path)?;
    let (checkpoint_busy, checkpoint_log_pages, checkpointed_pages) = archive.checkpoint()?;
    let after_checkpoint = sizes(&path)?;
    let report = Report {
        rows,
        payload_bytes_per_row: payload_bytes,
        payload_bytes_total: total_bytes,
        batch_row_limit: batch_limit,
        batch_byte_limit: MAX_BATCH_BYTES,
        effective_batch_row_limit: actual_limit,
        batches,
        elapsed_seconds,
        rows_per_second: rows as f64 / elapsed_seconds,
        payload_bytes_per_second: total_bytes as f64 / elapsed_seconds,
        before_checkpoint,
        after_checkpoint,
        checkpoint_busy,
        checkpoint_log_pages,
        checkpointed_pages,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

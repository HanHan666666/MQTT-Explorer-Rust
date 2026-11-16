# SQLite WAL and BLOB spike

Status: implementation for measurement; no throughput target or three-platform gate is claimed as passed. The proposed storage decision remains [ADR-0003](../ADR/ADR-0003-message-storage.md).

This isolated spike writes opaque payloads in SQLite transactions with WAL and synchronous=NORMAL, reads them by ID, and offers an explicit TRUNCATE checkpoint. Tests exercise exact binary and empty BLOB round trips across reopen, and verify a duplicate ID rolls back the entire batch while preserving existing rows across reopen. Tests also cover query-only write failure with caller payload retention, malformed database rejection and WAL checkpoint/reopen. This is not the Phase 4 archive: it does not implement asynchronous workers, backpressure, retention, quota, metadata, migrations, recovery from disk failures or production durability guarantees.

Run from the repository root with an unused database path on the intended test volume:

```text
cargo test -p archive-sqlite
cargo run --release -p archive-sqlite --bin archive-bench -- <new-db-path> 100000 1024 500
```

The benchmark creates the database exclusively, never overwrites an existing file, and leaves the database for inspection. Arguments specify row count, payload bytes per row (1 to 4 MiB), and a batch row limit (100–500). Each transaction is bounded by both the requested row count and 4 MiB of logical payload; a large payload or final batch can therefore contain fewer than 100 rows. The generated payload uses shared bytes to bound memory rather than allocating the entire workload. Timing includes ID generation and batch preparation as well as transactions, and excludes database creation and the explicit checkpoint. JSON output reports payload throughput, rows/s, elapsed time, logical bytes, effective batch size, actual database/WAL file sizes before and after checkpoint, and SQLite's checkpoint result. SQLite's automatic checkpoints can already move WAL pages before the explicit measurement. This does not measure peak WAL size, free space, write amplification, commit latency distribution, mixed reads, crash behavior, or QoS backpressure.

The benchmark uses a simplified ID-and-BLOB table. It omits the planned production topic deduplication, profile and message metadata, foreign-key checks, topic/time indexes, and retention work. Its throughput and file-size snapshots therefore do not predict production archive performance or write amplification.

For a reproducible comparison, record hardware, OS, filesystem and disk, Rust/SQLite versions, command, workload and raw JSON. Run on Windows, macOS and Linux and compare the required payload/rate matrix with the baseline. Instrument peak DB/WAL sizes, free space, physical bytes written and latency distributions separately. Measure under slow disk and injected full/permission/corruption failures before concluding the Phase 0 gate. Do not treat one benchmark result as a performance promise.

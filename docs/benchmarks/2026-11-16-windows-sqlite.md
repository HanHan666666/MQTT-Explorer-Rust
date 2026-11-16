# SQLite WAL feasibility measurements — 2026-11-16

These measurements exercise the Phase 0 ID/BLOB spike, not the production message repository. No comparison against the original MQTT Explorer has been performed.

## Environment

- Windows 11 Pro, build 26300, x86_64 MSVC.
- AMD Ryzen 7 7840HS, 8 cores / 16 logical processors; approximately 59.7 GiB visible RAM.
- Rust 1.98.1; rusqlite 0.43.0; bundled SQLite; release profile with thin LTO.
- Database on the local D: volume. Storage model, filesystem cache state and antivirus influence were not controlled.
- Each run used a newly created database. Batches are limited to 250 records and 4 MiB of logical payload. Larger records reduce the effective row limit.
- WAL, `synchronous=NORMAL`, default automatic checkpointing. Timing includes UUID generation, batch construction and commits; schema creation and the final explicit TRUNCATE checkpoint are excluded.
- Every row contains a UUID primary key and a BLOB. Topics, properties, metadata indexes, retention and the production queue pipeline are absent.

## Observations

| Payload | Rows | Effective rows/batch | Time (s) | Rows/s | Payload MiB/s | DB after checkpoint | WAL before final checkpoint |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 100 B | 100,000 | 250 | 2.523 | 39,643 | 3.78 | 20,140,032 B | 5,112,952 B |
| 1 KiB | 100,000 | 250 | 3.618 | 27,643 | 27.00 | 141,844,480 B | 5,508,472 B |
| 100 KiB | 10,000 | 40 | 6.772 | 1,477 | 144.20 | 1,029,652,480 B | 4,354,872 B |

The 100 B and 100 KiB exploratory runs initially overlapped. The 100 B row above is a subsequent isolated run; the 100 KiB row includes that contention and must not be treated as an isolated disk result. Other host workloads and Docker compilation were present during parts of this session. These are single samples, not a latency distribution or sustained-throughput guarantee.

All final checkpoints returned busy=0 and reduced the WAL to zero bytes. Before-to-after sizes are snapshots; they are not a measurement of cumulative device writes or write amplification. The DB-to-logical-payload ratios after checkpoint were approximately 2.01, 1.39 and 1.01 respectively, reflecting the simplified schema and page allocation.

## Reproduction

Use a new destination filename on every run; the benchmark refuses to overwrite an existing file.

```text
cargo run --release --locked -p archive-sqlite --bin archive-bench -- fresh-100b.db 100000 100 250
cargo run --release --locked -p archive-sqlite --bin archive-bench -- fresh-1k.db 100000 1024 250
cargo run --release --locked -p archive-sqlite --bin archive-bench -- fresh-100k.db 10000 102400 250
```

The benchmark prints JSON with exact elapsed time, batch limits and DB/WAL sizes. For release decisions, use the production schema, run sequential repeated samples on an otherwise idle machine, record physical storage and device I/O, and add bounded-queue latency and a long-running workload. The application's 10,000 messages/s target remains unverified.

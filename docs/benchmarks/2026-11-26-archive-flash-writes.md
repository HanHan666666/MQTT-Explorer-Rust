# Flash writes during archive quota maintenance

When a quota prune frees enough room, SQLite can reuse the freed pages on subsequent inserts. The archive now checkpoints the write-ahead log after pruning and checks the combined size of the database, WAL and shared-memory file. If at least one eighth of the remaining budget is available, it keeps the pages. Closer to the limit it runs `VACUUM`, checkpoints and rechecks the size. The pre-append check reserves space for the incoming batch. Both paths use the existing retention transaction and cache settings.

## Measured cost

The Linux release probe seeded a fresh archive with 12,000 numbered 1 KiB messages across 64 topics, pruned the oldest 4,000, then inserted 4,000 new messages. It used the same 8 MiB SQLite page cache, 500-row transactions and deterministic records for both strategies. Each process reopened its database and verified the exact payload of all 12,000 retained messages and all 4,000 expiration markers. The benchmark exercises the repository directly and isolates the case with room to reuse pages.

| Metric | Always vacuum after pruning | Reuse pages with headroom |
| --- | ---: | ---: |
| Writes during prune and maintenance | 47.16 MiB | 9.43 MiB |
| Writes including refill, final checkpoint and close | 74.96 MiB | 36.64 MiB |
| Database, WAL and shared-memory file just after maintenance | 12.58 MiB | 18.24 MiB |
| Database after refill and close | 18.82 MiB | 18.85 MiB |
| Median peak process RSS through close | 21.03 MiB | 13.35 MiB |

The three runs per strategy produced the same byte counts. Reuse reduced writes by 51.1% over the measured prune/refill cycle and occupied an extra 5.66 MiB immediately after pruning, within the 21.89 MiB file budget. Initial seeding is excluded from the write deltas. `/proc/self/io` supplied `write_bytes`, the bytes Linux attributed to storage writes by the process. The measurements cover Docker Linux x86-64 on WSL2. Device-level NAND writes, wear levelling and eMMC lifetime require measurements on the target hardware. The observed savings depend on how often a workload reaches quota and has space to reuse pages. Normal intake before quota pressure follows the existing write path.

## Reproduce

Run on Linux from the repository root with two **new** directories on the same test filesystem. The probe refuses existing directories. Each command prints its write counts, file sizes, process peak RSS and readback counts as JSON. The measurements used Rust 1.98.1, bundled SQLite and three fresh pairs in alternating order.

```sh
cargo build --locked --release -p archive-sqlite --example quota_writes
target/release/examples/quota_writes always-vacuum ./quota-baseline
target/release/examples/quota_writes reuse ./quota-reuse
```

The repository regression tests cover both headroom decisions, a refused deletion, rollback, reopening and byte-exact payloads for the affected and unrelated profiles. Formatting, the locked workspace check, all 189 tests and strict all-target Clippy passed on Windows and Docker Linux. The initial full runs each saw an intermittent failure in a consecutive-export test. Both affected tests passed individually and the complete suites passed on rerun.

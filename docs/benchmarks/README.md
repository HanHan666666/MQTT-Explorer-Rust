# Benchmark methodology

The targets in [SPEC](../SPEC.md#validation-and-benchmarks) are unverified engineering goals. Keep raw results and a reproducible report here, clearly distinguishing observations from targets and unsupported extrapolations. Do not infer full application performance from an isolated spike.

For each run record date, commit and lockfile, machine/CPU/RAM, operating system and version, filesystem and storage device, Rust and SQLite versions, build profile, broker and configuration, exact commands, workload, duration, repetitions, and raw output. Document concurrent load, warm-up, cache and checkpoint conditions, failures, drops and any deviations. Preserve actual database and WAL measurements and distinguish logical payload bytes from physical writes.

Use the SPEC matrix of topic counts, message rates, payload sizes, broker counts, history sizes, UI states, storage policies and durations. Measure RSS, hot and metadata bytes, queue count and bytes, rates, archive batching and latency, DB/WAL and available disk, receive-to-visible and hot/cold read latency percentiles, frame-time percentiles, failures, drops and quota evictions. Compare the original and new clients under the same machine, broker and workload; separate idle baseline, steady state, peaks and archiving. Record one-hour stability and 24-hour resource curves where required.

The [SQLite spike](../spikes/sqlite.md) has a simplified schema and measures only isolated batch throughput and file snapshots. Its output is useful for feasibility but cannot establish production performance, peak WAL usage or physical write amplification. Reports must identify such limitations and avoid treating a single measurement as a release guarantee.

The [integrated app-core loopback probe](core-probe.md) exercises ingestion and archive writes with a bounded local fixture. It documents the counters it can and cannot observe.

The [compact memory study](2026-11-26-compact-memory.md) compares peak receiver RSS and byte-exact archive readback under constrained Linux memory, and measures an idle GPUI window separately.

The [flash-write study](2026-11-26-archive-flash-writes.md) measures storage writes, file sizes and process RSS when reusing freed SQLite pages after a quota prune.

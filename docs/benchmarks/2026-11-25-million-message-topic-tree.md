# Topic Tree with one million archived messages and live traffic

## What classic MQTT Explorer supports

The supplied Electron source does not specify a global message limit or publish a sustained rate benchmark. Each topic starts with `RingBuffer<Message>(20000, 100)` in `backend/src/Model/TreeNode.ts`: up to 100 history entries, subject to a nominal 20,000-unit buffer budget based on Base64 string length (`TreeNodeFactory.ts`). This is not a raw-byte or process-memory budget. The buffer can keep a single oversized latest value; the topic's cumulative `messages` counter increments even when earlier entries have been discarded. A tree total of one million messages therefore does not establish that a million messages can be read back.

`ChangeBuffer.ts` stops accepting additions when its estimated pending size reaches 100 million units (24 per message plus Base64 string length). `Tree.ts` batches changes on a 300 ms timer and uses an idle callback where available. The renderer adapts the refresh interval to `max(300 ms, 7 × estimated render time)`. Branch expansion changes local React state, mounts ten children first, then mounts more in idle callbacks. These techniques bound or defer work; none demonstrates an Electron throughput or retention guarantee. The Rust client already virtualizes painting and maintains a bounded working window of 500 rows.

## Method

Each run used a fresh copy of a real SQLite archive containing exactly **1,000,000 messages** in one profile, across 628 topics with 128-byte payloads (509 MiB database, 2 GiB configured archive target). The app connected to a disposable Mosquitto 2.0.22 broker on loopback. A paced MQTT 3.1.1 QoS 0 publisher updated existing topics and added 100 new paths per second. Tests used the default topic order and disabled activity animations to keep pixel detection stable. Each run alternated 30 measured expansions and 30 collapses of the `qa` branch, after a warm-up pair. XTest sent clicks; X11 pixel reads detected the first child appearing or disappearing. The same Docker Linux debug build settings, Xvfb/Openbox, fixed 1200 × 780 client area, and software OpenGL were used throughout. P95 is the nearest-rank sample percentile; these are single-run observations per variant, not production targets.

| Workload | Offered rate × duration | Payload | Hot budget | Start of interaction |
| --- | ---: | ---: | ---: | ---: |
| Default | 4,000/s × 45 s | 128 B | 256 MiB | 25 s |
| Write pressure | 1,600/s × 26 s | 512 B | 1 MiB | 6 s |
| Long session | 8,000/s × 122 s | 64 B | 256 MiB | 102 s |

The timing probe logs queue wait, index work, page preparation, history SQL and merge, and archive append/maintenance time without logging topic names or payloads. To enable it on current source, set `MQTT_EXPLORER_RUST_TOPIC_TIMING=1`. A follow-up measurement also logged the time from UI reply to render and from render entry to the deferred frame callback. The latter includes GPUI layout/draw and software rendering overhead; it does not isolate GPU or compositor time. The baseline includes the preceding indexed SQLite history query fix.

## Results

Click to first visible change, in milliseconds:

| Workload | Expand median / p95, before → after | Collapse median / p95, before → after |
| --- | ---: | ---: |
| Default | 79.0 / 137.7 → 82.3 / 151.1 | 65.0 / 134.1 → 60.1 / 118.7 |
| Write pressure | 105.3 / 154.6 → 84.0 / 154.7 | 63.1 / 170.3 → 58.5 / 129.9 |
| Long session | 119.5 / 288.7 → 96.5 / 153.7 | 91.6 / 312.6 → 62.7 / 121.1 |

- In the long session the old right-pane history merge scanned roughly 800,000–855,000 pending messages, even for the clicked parent with no direct messages. Median merge time was **276 ms**; exact-topic SQL took **0.13 ms**. With the pending index, that parent merge took **0.002 ms median**, despite up to roughly 960,000 pending records in the after run. Worker queue p95 for both toggle directions dropped **248.0 → 0.20 ms**. Index work remained about 3 ms median and page preparation below 2.4 ms p95.
- Under write pressure, old 500-row SQLite appends took **70.4 ms median / 94.3 ms p95**. The 128-row live appends took **9.7 ms median / 40.4 ms p95**; the worker queue p95 dropped **75.8 → 3.1 ms** in that comparison. The after run used 313 live appends; reducing the time per transaction increases the number of transactions. Full-size explicit and shutdown flushes remain available.
- In the instrumented long-session after run, render-entry-to-deferred-callback time was **58.5 ms median / 67.2 ms p95** across all transitions (62 including warm-up). The smaller default workload showed no consistent click-to-paint improvement, even when worker waits dropped. Native Windows interaction latency was not measured.

All runs retained the original million seeded rows; none triggered quota eviction. Both 4,000/s runs reported receiving all 180,000 offered messages. Both 1,600/s runs reported receiving all 41,600; after normal window close, independent database reads found 41,500 additional records before and 41,600 after. At 8,000/s the same publisher offered 976,000 in each run; the app reported accepting 854,807 before and 959,969 after. App counters reported 11 and 2 QoS 0 drops, respectively, with no unacknowledged rejections. The rest of the publisher/receiver gap was not attributed; the app counters alone do not account for it. At that rate, the seeded records plus live arrivals were available to browse, but the test did not persist the entire live tail. The known GPUI shutdown deadline was hit in both long-session runs, and only 500 and 2,000 new rows respectively were observed after exit. Acknowledged reception, sustainable ingestion, and archive durability are separate measurements.

## Changes and remaining limits

The message store indexes pending metadata by connection, topic, receive timestamp and message ID. History seeks directly to the selected topic and cursor and merges at most one bounded page from each source. FIFO archive order is separate. A write refusal preserves the pending index and original bytes, commit removes the entries from the pending index, and clearing one connection preserves the others. This adds a bounded metadata index, no second payload copy and no database migration. Interactive soft-pressure appends use 128 rows or 1 MiB, with a single larger message allowed. Hard-capacity, explicit flush and shutdown may still need larger transactions.

A prototype that also wrote continuously on the core worker under default budgets made normal traffic slower (default-load expand median 143 ms versus 79 ms baseline) and was not shipped. Sustained write isolation and the close-before-quit durability issue need separate work; quota pruning, checkpoint/VACUUM, long endurance runs and the 100,000-topic limit are not covered by these measurements. The current change removes the measured growth in selected-topic history work without claiming a lossless 8,000/s operating point.

Windows and Docker Linux passed formatting, the locked workspace check, all **161 tests**, strict all-target Clippy and desktop startup smoke tests. A controlled SQLite write refusal exercised the live flush path, read the original pending bytes via topic history, retried, and reopened both profiles to verify the exact bytes. Linux Xvfb covered mouse expansions and collapses in all three workloads. Wayland, macOS and native Windows pointer timings were not measured.

- Windows release executable, SHA-256 `CC2816176782AB185E5F3B29F671473EC6767EC496A6AE3A354B2645790285A6`. A fresh-data startup and exit passed.
- Raw click and worker timing logs: [baseline long session](../../dist/windows-million-topic-tree/evidence/baseline-long-session/app.log), [optimized long session](../../dist/windows-million-topic-tree/evidence/indexed-long-session/app.log), [baseline write pressure](../../dist/windows-million-topic-tree/evidence/baseline-write-pressure/click.log), [optimized write pressure](../../dist/windows-million-topic-tree/evidence/indexed-write-pressure/click.log).
- [Local harness](../../dist/windows-million-topic-tree/evidence/harness/run.sh): place the accompanying files in `/tmp/mqtt-million-live`; initialize a fresh `seed` with `desktop --smoke-test --data-dir seed` and `python3 seed.py seed`. Start the loopback broker on port 18884 in the benchmark environment. Run `sh run.sh ./desktop label default`, `flush`, or `deep` with the saved binary in that directory. Each invocation creates a fresh copy of the seed. The files under `dist/` are local artifacts.

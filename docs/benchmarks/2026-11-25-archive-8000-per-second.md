# Archive validation at 8,000 MQTT messages per second

The optimized release core archived all **1,440,000** messages in each of two 180-second Docker Linux runs, one for MQTT 3.1.1 QoS 0 and one for QoS 1. The receiver reported no drops, unacknowledged rejections, reconnects, archive failures or evictions. After an explicit flush and clean core shutdown, an independent SQLite connection reopened each database and checked every expected sequence number, exact payload bytes, topic and QoS. Neither archive had missing, duplicate or invalid records.

Each run used a fresh database, one local Mosquitto 2.0.22 broker connection, 128 repeatedly updated topics and 64-byte payloads. The controlled 1 MiB hot payload budget forced writes throughout each run; the archive target was 4 GiB. The Rust 1.98.1 release core sampled a workspace snapshot once a second. Docker ran on an AMD Ryzen 7 7840HS. The test publisher paced 16 messages every 2 ms and processed QoS 1 PUBACKs concurrently, with at most 4,096 outstanding. Publisher PUBACKs count acceptance by the broker; the independent readback establishes what reached the archive.

| Run | Offered | Reopened rows | Missing | App drops / reconnects | Receive queue peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original 128-row batches, QoS 0, 35 s | 280,000 | 151,748 | 128,252 | 8 / 8 | 1,024 |
| 500-row batches alone, QoS 1, 180 s | 1,440,000 | 1,393,136 | 46,864 | 0 / 0 | 255 |
| Reclaim first + 64 MiB SQLite page cache + 500-row batches, 1,024 slots, QoS 0, 180 s | 1,440,000 | 1,375,828 | 64,172 | 6 / 6 | 1,024 |
| Final, 8,192 slots, QoS 0, 180 s | 1,440,000 | 1,440,000 | 0 | 0 / 0 | 2,883 |
| Final, 8,192 slots, QoS 1, 180 s | 1,440,000 | 1,440,000 | 0 | 0 / 0 | 255 |

The final runs measured 7,999.996 messages/s. The sample at the end of publishing showed about 1.427 million rows already committed for each QoS level. The largest sampled hot backlog was 13,105 messages (QoS 0) and 13,000 (QoS 1); the tail flushed in 1.11 s and 1.08 s, respectively. The final database was about 645 MiB per run. The earlier QoS 1 run with gaps did not show app drops or reconnects, so the publisher-to-receiver gap cannot be attributed to the application counters alone.

At the metadata limit, the core now reclaims already committed cache entries before asking SQLite to write. This prevents small transactions driven solely by cache capacity; a regression test crosses a three-entry metadata limit, checks that it does not add a transaction, then verifies the archived payloads after reopening. Live transactions allow up to 500 rows or 1 MiB (one larger payload may run alone). A 64 MiB target for the repository's SQLite page cache reduces index page churn, and 8,192 inbound slots absorb longer write stalls. The separate byte budget counts topic names along with payload and property bytes. The largest measured archive attempt was 359 ms in the final QoS 0 run, so this is not an interaction latency measurement.

This tests one operating point with a fresh archive growing beyond a million rows. It does not establish the same throughput for larger payloads, multiple brokers, the default hot budget, quota pruning, longer runs or a remote broker. The explicit flush bypasses the known desktop quit deadline; clean readback is not a power-loss durability test. Windows and Docker Linux each passed 162 workspace tests, formatting, locked checks and strict all-target Clippy. Desktop startup smoke passed on both platforms; the 8,000/s throughput measurements were Docker Linux only.

## Reproduce

Start a disposable broker bound to `127.0.0.1:18884`, with these settings. Run the benchmark in the same network namespace or publish the broker port only to local loopback. This test assumes it is the only publisher and subscriber on `archive-qa/#`.

```conf
listener 18884 127.0.0.1
allow_anonymous true
persistence false
max_queued_messages 32768
max_queued_bytes 33554432
max_inflight_messages 256
```

```sh
cargo build --release --locked -p app-core --example archive_endurance
python3 scripts/mqtt-fixture/archive-endurance.py target/release/examples/archive_endurance ./archive-qa-qos0 --seconds 180 --qos 0
python3 scripts/mqtt-fixture/archive-endurance.py target/release/examples/archive_endurance ./archive-qa-qos1 --seconds 180 --qos 1
```

Use a new output directory each time. Each run saves periodic counters in `core.jsonl` and the readback summary in `result.json`. Plan for at least 1 GiB of free disk per 180-second run.

- Results and raw samples: [QoS 0 result](../../dist/windows-archive-8k/evidence/final-qos0/result.json), [QoS 0 samples](../../dist/windows-archive-8k/evidence/final-qos0/core.jsonl), [QoS 1 result](../../dist/windows-archive-8k/evidence/final-qos1/result.json), [QoS 1 samples](../../dist/windows-archive-8k/evidence/final-qos1/core.jsonl).
- [Windows test executable](../../dist/windows-archive-8k/MQTT-Explorer-Next.exe), SHA-256 `438791441A1C6915F866307F7EAD346A28F08B2403BDC52C3C53C3BEC9274E43`. Release startup and exit passed with disposable data.

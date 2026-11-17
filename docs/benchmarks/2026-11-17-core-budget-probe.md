# Integrated core hot-budget comparison — 2026-11-17

These are short, exploratory runs of the production MQTT 3.1.1 adapter, session manager, app-core and SQLite archive behind an in-process loopback fixture. They do not establish sustained throughput, UI responsiveness or compatibility with a real broker.

## Environment and method

- Windows 11 Pro build 26300, AMD Ryzen 7 7840HS, 64,127,483,904 bytes of physical RAM, local D: ReFS volume. Windows process RSS is not exposed by this probe.
- Rust 1.98.1, release profile, lockfile hash `1bd55b1300c20ba823c4a29ce8f70a1f38ce1720`; metrics changes at commit `0d5a32c`, with the optional hot-budget probe argument added afterward. The desktop release build and Linux container checks were also running during parts of this session; storage/cache conditions and antivirus influence were uncontrolled.
- One topic, QoS 0, identical payload bytes, one connection, 10-second paced send period and two-second drain. Each run uses a new directory under ignored `local-data/benchmarks`; the raw JSON is preserved there, including every one-second sample. Each row below is a single run. A connection reset produces no valid offered-rate measurement.

| Requested rate | Payload | Hot budget | Sent / received after drain | Queue peak / 1,024 | Archive batches | Max measured archive time | Reported QoS 0 drops | Result |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| 10,000/s | 128 B | 64 KiB | 99,868 / 99,868 | 869 | 244 | 47.5 ms | 0 | Completed; actual offered rate 9,969/s |
| 5,000/s | 1 KiB | 64 KiB | 49,942 / 49,942 | 150 | 961 | 25.0 ms | 0 | Completed |
| 10,000/s | 1 KiB | 64 KiB | unknown / 65,816 | 1,024 | 1,266 | 30.1 ms | 1 | Socket reset; offered rate invalid |
| 10,000/s | 1 KiB | 1 MiB | 99,689 / 99,689 | 843 | 200 | 51.2 ms | 0 | Completed; actual offered rate 9,954/s |

The 64 KiB / 1 KiB run was repeated after the optional budget argument was added; the earlier default-budget run also reset after 61,396 received messages and a full queue. In the failed repeat, all 1,266 archive batches reported success and the remaining accepted messages flushed successfully. Queue saturation, not an observed SQLite write error, caused the session to enter backpressure and disconnect. Increasing the hot budget allowed larger, less frequent archive batches under the same 1 KiB workload, but the successful run still reached 843 queued slots. This is an explanation supported by these samples, not a proof of long-run capacity or a recommended universal default.

Reproduce with a fresh directory on every run:

```text
target/release/core-probe.exe local-data/benchmarks/new-64k-run 10 10000 1024 65536
target/release/core-probe.exe local-data/benchmarks/new-1m-run 10 10000 1024 1048576
```

Next measure repeated runs on an otherwise idle machine, 15-minute and one-hour curves, quota pruning, multiple topics and brokers, receive-to-visible latency, process RSS and real-broker flow control. The 10,000/s target across payloads and archive states remains open.

A separate 60-second lower-rate check requested 1,000/s at 128 B with the default 64 KiB hot budget. It sent and received 59,985 messages over 60.001 seconds, with zero reported drops, a queue high-water of 87/1,024, 147 successful archive batches, no failed batches and a successful flush. The archive maximum measured batch time was 78.4 ms; the final DB+WAL+SHM snapshot was 37,551,144 bytes. Raw samples are in ignored `local-data/benchmarks/core-observed-128b-1k-60s-20261117.json`. This check exercises longer operation at a lower load; it does not replace the 15-minute, one-hour or 24-hour endurance targets.

## Bounded archive-path optimizations

Commits `db80dab` and `485b35f` respectively cache prepared statements and topic IDs within each SQLite transaction (at most 500 rows), and index unarchived hot entries so batch preparation skips already archived metadata. The latter reduces a repeated scan that was excluded from the archive timing counter. Both preserve existing queue, byte and transaction limits; targeted rollback/FIFO tests and Windows/Linux workspace tests passed.

With the same 64 KiB hot budget and requested 10,000/s of 1 KiB messages, two subsequent 10-second release runs completed:

| Run | Sent / received after drain | Actual offered rate | Queue peak / 1,024 | Archive batches | Archive failures | Drops |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Optimized A | 99,923 / 99,923 | 9,969/s | 845 | 1,922 | 0 | 0 |
| Optimized B | 99,770 / 99,770 | 9,968/s | 712 | 1,919 | 0 | 0 |

The earlier 64 KiB runs reset at 61,396 and 65,816 received with queue peak 1,024 and one reported QoS 0 drop each. The changed path removes a growing metadata scan and repeated per-row topic lookup; this before/after pattern supports the optimization, but concurrent host conditions were not controlled and it does not isolate the contribution of each change. Raw JSON is preserved in ignored `local-data/benchmarks/core-optimized-1k-10k-64k-20261117-{a,b}.json`. Queue peaks remain high and no long-run, multi-topic, real-broker or UI acceptance is inferred.

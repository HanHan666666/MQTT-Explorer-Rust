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

# Runtime memory on small Linux devices

With a 512 MiB container limit and a publisher sending 1,000 messages/s for two minutes, the receiver's peak RSS fell from **155.2 MiB to 24.2 MiB** (84%) in Compact mode. Both databases contained all 120,000 messages after shutdown. A separate measurement of the idle GPUI desktop with software rendering was **225 MiB RSS**. The desktop already includes its core. On-device measurements are still needed for the Raspberry Pi GPU driver, desktop environment, SD card and USB storage.

## Where the memory goes

The [million-message tree investigation](2026-11-25-million-message-topic-tree.md) found a 276 ms median scan of pending message metadata when selecting a branch under load. Looking up the pending messages for just the selected topic fixed that cost. The [later archive throughput test](2026-11-25-archive-8000-per-second.md) benefited from a 64 MiB SQLite writer page cache, larger batches, reclamation of committed metadata and a larger receive queue. The cache target is per connection and SQLite allocates pages on demand.

Stored history lives on disk. In-flight messages also occupy RAM for their bytes, IDs, timestamps, MQTT properties and lookup indexes. With a 256 MiB hot **payload** budget, a million 64-byte messages total only 61 MiB of payload. In the standard baseline all one million still awaited their first commit at the end of publishing. RSS was already about 385 MiB at 520,000 messages, before the first archive batch. Shrinking only the SQLite cache cannot remove that backlog.

Compact bounds both the payload bytes and entry count and starts writing while the publisher is active. A smaller hot window trades RAM for earlier disk I/O and more archive reads when revisiting old messages. SQLite retains an 8 MiB page cache. Compact keeps the 8,192 receive slots and the configured per-message size to absorb bursts. An archive commit must succeed before the store releases pending payloads. The regression fixture sends a full-size message behind more small messages than one transaction can flush and verifies every payload after reopening. The existing write-refusal fixture checks both pending bytes and an unrelated profile.

## Measurements

One run per row. The matched pair used the same release binary, receiver container, broker, quota, publish sequence and small-message workload. Each run created an empty database. Peak pending is the largest sampled difference between received and committed counts. Peak RSS covers the receiver's entire lifetime, including its final flush. The harness reopened the database independently and verified sequence, topic, QoS and every payload byte.

| Receiver mode | Container | Offered rate × seconds | Peak RSS (MiB) | Peak pending | Valid rows / offered | Reconnects | Final flush |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Standard | 512 MiB | 1,000 × 120 | 155.2 | 120,000 | 120,000 / 120,000 | 0 | 8.56 s |
| Compact | 512 MiB | 1,000 × 120 | 24.2 | 2,000 | 120,000 / 120,000 | 0 | 0.31 s |
| Compact, automatic | 512 MiB | 2,000 × 500 | 28.3 | 2,019 | 997,988 / 1,000,000 | 1 | 0.38 s |
| Compact, automatic | 512 MiB | 8,000 × 125 | 29.8 | 2,036 | 427,036 / 1,000,000 | 49 | 0.54 s |
| Original standard baseline | 1.5 GiB | 8,000 × 125 | 798.4 | 1,000,000 | 1,000,000 / 1,000,000 | 0 | 166.99 s |

All received messages in these runs were present after a clean flush and reopen, with zero duplicate or invalid records and zero quota evictions. The last two Compact runs filled the receive queue and missed published messages across reconnects. At 2,000/s, one application drop counter increment corresponded to 2,012 missing sequence numbers end to end. The end-to-end count matters for QoS 0. Both standard runs exceeded the harness's two-second pending-record threshold even though their final readbacks were complete. The earlier 1,440,000-row runs at 8,000/s used a 1 MiB hot payload setting to force continuous writes, a different workload configuration.

Two exploratory runs in the 1.5 GiB container kept the metadata cap but lacked the final 2,048-message write trigger. At 8,000/s, raising SQLite's target from 8 to 32 MiB raised the receiver peak from 30.7 to 58.3 MiB. The valid row counts were 565,225 and 575,885 out of one million. Neither kept up. The measurements support keeping the smaller page cache for a memory-constrained telemetry viewer. They do not establish an optimal cache size for every disk or message rate.

## Desktop and device sizing

The separate 1280 × 800 Linux debug desktop ran under Xvfb/Openbox with software OpenGL, a fresh data directory, one window and Compact forced. `/proc/<pid>/smaps_rollup` reported 224.6 MiB RSS / 177.0 MiB PSS in the startup connection dialog and 224.9 MiB RSS / 177.3 MiB PSS with Settings → Storage expanded. PSS apportions shared pages. The compact limit was visible after opening the drawer, and normal window close succeeded. This was an idle measurement. Live UI memory also depends on distinct topic paths, windows, chart samples, large decoded values and graphics buffers. Filesystem cache can be charged to a container separately from process RSS.

For a Pi trial, start with one window, the topic filters actually needed and an archive on the target storage device. Monitor connection drops and reconnects as well as RSS. A USB SSD is worth testing for sustained writes. Restrict subscriptions before reducing the maximum payload or receive queue, since both can affect which messages reach the archive. The 2 GiB auto threshold selects a policy. It is not a hardware minimum or a measured throughput guarantee. Raspberry Pi hardware and native ARM graphics remain untested.

## Reproduction

The receiver ran on Debian 12 x86-64 on Docker Desktop / WSL2 with an AMD Ryzen 7 7840HS. The VM reported 30,660,468 KiB physical RAM. The receiver used a container writable layer with no swap allowance beyond the memory limit. The host also ran other development work. Page cache and storage latency were uncontrolled. Rust 1.98.1, bundled SQLite 3.54.1, `Cargo.lock` Git blob `55fa22b69ae8c18c62d93055b3252f27d7ea2d15`. The publisher and Python SQLite 3.40.1 verifier ran separately from the Rust receiver. Mosquitto 2.0.22 ran in a separate disposable container sharing only its loopback network namespace.

Use the [loopback broker configuration](2026-11-25-archive-8000-per-second.md#reproduce). The probe used MQTT 3.1.1 QoS 0, one subscription, 128 repeated topics, numbered 64-byte payloads and a 4 GiB archive target. Use a fresh output directory per run. On Linux, `result.json` includes the child receiver's peak RSS in KiB and the readback totals. Per-second samples are in `core.jsonl`. The harness also checks live backlog and exits nonzero on a missed target, retaining the result for inspection.

```sh
cargo build --release --locked -p app-core --example archive_endurance
probe=target/release/examples/archive_endurance
MQTT_EXPLORER_RUST_MEMORY_MODE=standard python3 scripts/mqtt-fixture/archive-endurance.py "$probe" ./standard-1k --rate 1000 --seconds 120 --hot-mib 256
MQTT_EXPLORER_RUST_MEMORY_MODE=compact python3 scripts/mqtt-fixture/archive-endurance.py "$probe" ./compact-1k --rate 1000 --seconds 120 --hot-mib 256
# Run with a 512 MiB container memory limit and auto detection.
python3 scripts/mqtt-fixture/archive-endurance.py "$probe" ./compact-million --rate 2000 --seconds 500 --hot-mib 256
```

Windows and Docker Linux each passed the locked workspace check, all 187 tests, strict all-target Clippy, formatting and desktop startup smoke. Linux exercised Compact across the suite and the settings drawer via pointer input. The archive runs measure normal shutdown, one broker and small QoS 0 payloads. Hardware ARM, high-cardinality topic trees, overnight memory growth, power loss and SD-card wear require separate measurements.

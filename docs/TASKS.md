# Phased task checklist

Items were initially unchecked and are updated only with recorded evidence. A gate is met only with recorded evidence; proposed technology choices are not validated merely by writing them down. Implement and commit one phase or independently acceptable subtask at a time. See [SPEC](SPEC.md) and [ADRs](ADR/).

## Phase -1 — Repository and documentation bootstrap

- [x] Confirm target repository and working directory; initialize Git if necessary.
- [x] Use the supplied source specification as the baseline; do not invent missing source material.
- [x] Create SPEC covering goals, architecture, interfaces, storage, performance, testing and acceptance.
- [x] Create this initial, entirely unchecked Phase -1 through Phase 7 checklist.
- [x] Create seven Proposed ADRs covering the decisions, alternatives and validation.
- [x] Create the documentation index and maintenance rules.
- [x] Check links, terminology, dependency versions and phase numbering across the documents.
- [x] Commit the documentation bootstrap independently before Phase 0 implementation.

Gate: all documents exist locally, derive from the baseline and are committed. Do not start Phase 0 code before this gate.

## Phase 0 — Technical and legal validation

- [ ] Investigate the original project's license conflict; obtain the necessary maintainer or legal determination before reuse.
- [ ] Build a minimal GPUI Kit desktop spike and build/start it on Windows, macOS and Linux.
- [ ] Verify windowing, input methods, clipboard, file selection, accessibility, virtual list and data table on all three platforms.
- [ ] Build both MQTT client candidates together and validate APIs, MQTT 3.1.1 and 5.0, TLS, WebSocket and proxy.
- [ ] Validate QoS, manual ACK, ACK timing and event-loop backpressure semantics.
- [ ] Establish a reproducible original-client performance baseline.
- [ ] Benchmark SQLite WAL+BLOB batching, throughput, write amplification and disk usage.
- [ ] Record evidence, risks and selected versions in ADRs; revise choices if a gate fails.

Completed independently verifiable Phase 0 subtasks (2026-11-16):

- [x] Inspect upstream license declarations and record the conflict; reuse remains prohibited pending clarification.
- [x] Build, link, start and exit the native desktop on Windows with GPUI Kit 0.10.0.
- [x] Check and link the Linux desktop and pass a headless X11/Mesa startup/exit probe in Docker.
- [x] Observe Windows virtual topic/message scrolling, text input and visible table accessibility rows for 100K synthetic positions.
- [x] Compile both MQTT 0.34.0 packages in the same workspace and pass nine local adapter tests, including delayed QoS 2 PUBREC.
- [x] Run both protocols over TCP/TLS/WS/WSS against the public Mosquitto broker at low volume.
- [x] Run the controlled Mosquitto matrix, including private CA, client certificates, HTTP CONNECT, certificate rejection, QoS 0/1/2 and retained resubscription.
- [x] Verify a complete 16 MiB binary QoS 1 round trip against the local broker with both protocols.
- [x] Pass six SQLite integrity, large-payload, failure, rollback, reopen and WAL checkpoint tests.
- [x] Record release SQLite throughput and DB/WAL snapshots in [the benchmark report](benchmarks/2026-11-16-windows-sqlite.md).
- [x] Provide locked dependency/toolchain versions and a three-platform CI workflow for these probes.

Still open: macOS build/start; physical Linux X11/Wayland and cross-platform input/clipboard/file-picker/accessibility validation; Windows file-picker interaction (automation encountered access denial); HTTPS proxy; sustained slow-consumer/keepalive and byte-bounded ingestion design; production-schema SQLite write-amplification/long-run measurements; original-client baseline and license clarification. The local repository has no Git remote, so hosted CI has not been dispatched. See [spike records](spikes/).

Gate: critical technology works on all three desktop platforms and risks/versions are recorded. Do not scale development on an unverified choice.

## Phase 1 — Workspace and CI

- [ ] Establish the Cargo workspace and crate dependency direction.
- [ ] Pin the validated Rust toolchain and commit Cargo.lock.
- [ ] Configure fmt, clippy and tests in CI on Windows, macOS and Linux.
- [ ] Establish common error and tracing conventions.
- [ ] Confirm Phase -1 was committed; update SPEC/ADRs only when validation changes architecture.

Gate: shell application builds, starts and passes tests on all three platforms.

## Phase 2 — Domain and topic engine

- [ ] Define ConnectionId, TopicId, MessageId, QoS, Publish, Properties and errors.
- [ ] Implement segment interning and topic trie.
- [ ] Implement MQTT topic filter matching, queries, filtering and visible-row indexing.
- [ ] Add property tests and large-scale benchmarks, including 100K topics.

Gate: 100K topic tests pass and core operations do not depend on GPUI.

## Phase 3 — MQTT adapters and sessions

- [ ] Implement MQTT 3.1.1 and 5.0 adapters and unified internal transport/publish types.
- [ ] Implement session actor, state machine, cancellation and reconnect backoff.
- [ ] Implement subscribe, unsubscribe and publish.
- [ ] Implement TLS, client certificate, WebSocket, proxy and multiple broker management.
- [ ] Integrate tests for QoS, retained messages, Will and MQTT 5 properties.

Gate: automated tests connect, exchange messages and recover without UI.

## Phase 4 — Message store and archive

- [ ] Implement MessageMeta, PayloadState, hot store and global memory budget.
- [ ] Implement archive queue bounded by count and bytes, SQLite schema/migrations and single batched writer.
- [ ] Release hot bytes only after archive commit and implement cold paged reads.
- [ ] Implement quota, retention, disk failure handling, retry and visible status.
- [ ] Test storage pressure, lossless round trips, crash recovery and failure cases.

Gate: old messages archive and reload intact under memory pressure; memory and disk do not grow without bound.

## Phase 5 — Decoder and application core

- [ ] Implement on-demand Raw, UTF-8, JSON, Hex and Base64 with bounded decoder workers.
- [ ] Implement commands, queries, events, MessageRepository and TopicRepository.
- [ ] Implement UI delta coalescing, message search and paged history interfaces.
- [ ] Implement connection configuration and credential references.

Gate: core operates independently through mock UI and integration tests.

## Phase 6 — GPUI interface

- [ ] Implement main window/layout, connection sidebar and editor.
- [ ] Implement virtual topic tree and message table.
- [ ] Implement payload inspector, publish composer and subscription manager.
- [ ] Implement statistics, settings and themes.
- [ ] Verify keyboard, focus, clipboard and accessibility.

Gate: input, scrolling, switching and history remain usable during high-frequency reception.

## Phase 7 — Stability and release

- [ ] Run a 24-hour endurance test and investigate memory growth and resource leaks.
- [ ] Stress SQLite quota, WAL and checkpoint behavior.
- [ ] Test packaging and upgrades on all three platforms.
- [ ] Review licenses and third-party dependencies.
- [ ] Write release notes, user documentation and diagnostic guidance.
- [ ] Run and save the final same-load comparison with the original.

Gate: all P0 acceptance cases pass, performance report is reproducible and known limitations are public. See [final acceptance](SPEC.md#phases-and-final-acceptance).

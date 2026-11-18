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
- [x] Check and link the earlier Phase 0 Linux desktop spike and pass its headless X11/Mesa startup/exit probe in Docker.
- [x] Observe Windows virtual topic/message scrolling, text input and visible table accessibility rows for 100K synthetic positions.
- [x] Compile both MQTT 0.34.0 packages in the same workspace and pass nine local adapter tests, including delayed QoS 2 PUBREC.
- [x] Run both protocols over TCP/TLS/WS/WSS against the public Mosquitto broker at low volume.
- [x] Run the controlled Mosquitto matrix, including private CA, client certificates, HTTP CONNECT, certificate rejection, QoS 0/1/2 and retained resubscription.
- [x] Verify a complete 16 MiB binary QoS 1 round trip against the local broker with both protocols.
- [x] Pass six SQLite integrity, large-payload, failure, rollback, reopen and WAL checkpoint tests.
- [x] Record release SQLite throughput and DB/WAL snapshots in [the benchmark report](benchmarks/2026-11-16-windows-sqlite.md).
- [x] Provide locked dependency/toolchain versions and a three-platform CI workflow for these probes.

Still open: macOS build/start; physical Linux X11/Wayland and cross-platform input/clipboard/file-picker/accessibility validation; Windows file-picker interaction; HTTPS proxy; sustained slow-consumer/keepalive and byte-bounded ingestion design; production-schema SQLite write-amplification/long-run measurements; original-client baseline and license clarification. The local repository has no Git remote, so hosted CI has not been dispatched. See [spike records](spikes/).

Gate: critical technology works on all three desktop platforms and risks/versions are recorded. Do not scale development on an unverified choice.

## Phase 1 — Workspace and CI

- [ ] Establish the Cargo workspace and crate dependency direction.
- [ ] Pin the validated Rust toolchain and commit Cargo.lock.
- [ ] Configure fmt, clippy and tests in CI on Windows, macOS and Linux.
- [ ] Establish common error and tracing conventions.
- [ ] Confirm Phase -1 was committed; update SPEC/ADRs only when validation changes architecture.

Completed subtasks:

- [x] Establish the current Cargo workspace and pinned toolchain and dependency lockfile.
- [x] Configure a three-platform CI workflow for fmt, clippy and tests; hosted execution remains unverified.
- [x] Run Linux workspace tests and check desktop targets, pass workspace Clippy, link the desktop and complete a headless X11/Mesa/D-Bus startup smoke test on 2026-11-16. These checks preceded the Will, properties and binary-input changes.
- [x] Pass Windows workspace tests (65) and Clippy on the feature snapshot; formatting and native startup passed on an earlier snapshot.

Gate: shell application builds, starts and passes tests on all three platforms.

## Phase 2 — Domain and topic engine

- [ ] Define ConnectionId, TopicId, MessageId, QoS, Publish, Properties and errors.
- [ ] Implement segment interning and topic trie.
- [ ] Implement MQTT topic filter matching, queries, filtering and visible-row indexing.
- [ ] Add property tests and large-scale benchmarks, including 100K topics.

Completed subtasks:

- [x] Implement protocol-independent domain values, a bounded topic trie and segment interning, MQTT filter matching and visible-row indexing.
- [x] Exercise topic behavior in unit tests and provide a synthetic 100K-topic benchmark; this is not a platform UI performance result.

Gate: 100K topic tests pass and core operations do not depend on GPUI.

## Phase 3 — MQTT adapters and sessions

- [ ] Implement MQTT 3.1.1 and 5.0 adapters and unified internal transport/publish types.
- [ ] Implement session actor, state machine, cancellation and reconnect backoff.
- [ ] Implement subscribe, unsubscribe and publish.
- [ ] Implement TLS, client certificate, WebSocket, proxy and multiple broker management.
- [ ] Integrate tests for QoS, retained messages, Will and MQTT 5 properties.

Completed subtasks:

- [x] Implement both protocol adapters, bounded per-profile session actors, reconnect behavior, subscribe, unsubscribe and publish commands.
- [x] Pass controlled broker and transport probes, and application-core MQTT 3.1.1/5.0 TCP ingest, archive and reopen workflows. See [validation](VALIDATION.md).
- [x] Deliver a configured Last Will after transport closure against the controlled local broker using both MQTT 3.1.1 and 5.0.
- [x] Increase the bounded inbound queue and archive batch within existing byte and repository limits; complete one short local 10,000/s, 128-byte release probe. The 1 KiB run failed, and sustained multi-scenario performance remains open.
- [x] Expose bounded queue and archive batch metrics. A 1 KiB short run at a 64 KiB hot budget saturated the queue and reset; a separate 1 MiB hot-budget run completed at about 9,954/s actual offered rate with a queue peak of 843/1,024. See [the budget comparison](benchmarks/2026-11-17-core-budget-probe.md); endurance remains open.
- [x] Avoid scanning archived metadata during each hot-store batch preparation and reuse per-transaction SQLite statements/topic IDs. Two subsequent same-budget 1 KiB, approximately 10,000/s, 10-second local runs completed without reported drops; the queue still peaked at 845 and 712/1,024. The sustained gate remains open.

MQTT 5 Will properties, durable MQTT recovery and comprehensive broker interoperability and overload recovery remain open.

Gate: automated tests connect, exchange messages and recover without UI.

## Phase 4 — Message store and archive

- [ ] Implement MessageMeta, PayloadState, hot store and global memory budget.
- [ ] Implement archive queue bounded by count and bytes, SQLite schema/migrations and single batched writer.
- [ ] Release hot bytes only after archive commit and implement cold paged reads.
- [ ] Implement quota, retention, disk failure handling, retry and visible status.
- [ ] Test storage pressure, lossless round trips, crash recovery and failure cases.

Completed subtasks:

- [x] Implement bounded hot storage, a SQLite archive, post-commit release, cold reads and history paging through the application core.
- [x] Exercise archive round trips, quota eviction and visible storage degradation in tests.
- [x] Verify failed-batch rollback after reopen, future-schema preservation, and deletion of one profile's committed archive without affecting another profile.
- [x] Check six local databases after the 2026-11-16 host power loss: integrity checks returned `ok` and foreign-key checks reported no errors. This observation does not replace systematic crash recovery tests.

Physical DB/WAL quota is a soft target and can be exceeded transiently; exhaustive fault, recovery and sustained-load tests remain open. See [validation](VALIDATION.md).

Gate: old messages archive and reload intact under memory pressure; memory and disk do not grow without bound.

## Phase 5 — Decoder and application core

- [ ] Implement on-demand Raw, UTF-8, JSON, Hex and Base64 with bounded decoder workers.
- [ ] Implement commands, queries, events, MessageRepository and TopicRepository.
- [ ] Implement UI delta coalescing, message search and paged history interfaces.
- [ ] Implement connection configuration and credential references.

Completed subtasks:

- [x] Integrate on-demand bounded payload decoding, profiles, settings, session commands, topic snapshots, history, search, archive and export through the application core.
- [x] Test core workflows without a caller-owned Tokio runtime, with new arrivals during hot/cold paging, and binary payload export to JSONL and CSV without overwrite.
- [x] Store credential references through a vault abstraction; configuration tests use a fake vault and native keychain behavior remains unverified.
- [x] Expose a bounded query for persisted subscription filters and QoS while disconnected; test updates, removal, unknown IDs and worker reopen.

Gate: core operates independently through mock UI and integration tests.

## Phase 6 — GPUI interface

2026-11-17 reference-layout iteration:

- [x] Rebuild Basic/Advanced connection setup and the persistent Settings drawer using the user screenshots and source measurements; keep English UI text and independently implemented GPUI controls.
- [x] Persist tree expansion, sorting, activity, quick preview, theme and time preferences without stopping sessions for visual-only changes.
- [x] Stage editor subscriptions until Save/Connect; keep Save open and wait for confirmed Connected before closing the editor. Exercise failed connection and cancellation against a disposable local broker.
- [x] Restore archived subtree counts, latest timestamps and message ordering with paged materialized topic aggregates and migration/retention regression coverage.
- [x] Add application menus, a draggable pane divider, raw/xml/json composer text modes, explicit bounded JSON formatting and separate binary encodings. Exercise selected interactions in Linux Xvfb/software OpenGL.
- [x] Pass 89 workspace tests and strict workspace Clippy on Windows and Linux; build and smoke the updated Windows release and Linux desktop; assemble the reference UI alpha portable package for local evaluation.
- [x] Add bounded inline direct-payload previews, restored preview metadata, JSON-default composer radios, ancestor breadcrumb selection and confirmed single-topic retained clearing. Exercise the clear action against the local broker and preserve local history.
- [x] Add bounded background payload file reads and composer import controls, with text/binary/empty/oversize tests. Exercise Ctrl+Enter publish/echo; native picker interaction still requires a desktop portal or Windows verification.

- [x] Add bounded JSON/XML highlighting in the composer and structured previews, with Unicode, malformed draft and size-limit tests.
- [x] Add inline numeric history plots, JSON field discovery and multiple saved charts per connection, with independent pause/reset, ordering, color, interpolation, Y bounds and grid widths.
- [x] Match Application/Edit/View command lists and zoom shortcuts; add F10, Alt+A/E/V, arrow, Enter and Escape menu access with edit-focus restoration.
- [x] Serialize/coalesce preference saves, roll back failed chart changes, and remove a deleted profile's chart definitions transactionally. Reject stale saves referencing deleted profiles.
- [x] Pass 111 workspace tests and strict all-target Clippy on Windows and Linux; exercise charts, restart restoration, live pause, structured highlighting and keyboard menus in the Linux software-OpenGL desktop.

Precise pixel matching, native file picker verification and complete physical-platform menu/input/accessibility acceptance remain open. Dev Tools uses native diagnostics rather than the Electron browser inspector. See [reference comparison](design/reference-layout.md).

- [ ] Implement main window/layout, connection sidebar and editor.
- [ ] Implement virtual topic tree and message table.
- [ ] Implement payload inspector, publish composer and subscription manager.
- [ ] Implement statistics, settings and themes.
- [ ] Verify keyboard, focus, clipboard and accessibility.

Completed subtasks:

- [x] Implement the live-data GPUI workspace, connection editor, virtual topic list, message table, inspector, text publish, basic subscription controls, settings and export.
- [x] Implement a text Will editor, MQTT 5 publish properties editor and separate property inspector, and UTF-8, Hex and Base64 publish input. Parser tests pass; interactive verification of the new controls remains pending.
- [x] Start and interact with the UI on Windows: select a stored profile, view three archived rows with their topic column after the host power loss, load a QoS 2 JSON payload with live updates paused, clear selection and preview, and expand an accessible named topic button. An earlier binary was also used to format JSON, open and cancel settings, and exit with Alt+F4. These checks preceded the Will, properties and binary-input changes; a complete interaction and visual review remain pending.
- [x] Build and visually review the dense 60/40 GPUI layout on Windows; verify persisted topic selection, latest archived Value, history selection/pause, and loopback MQTT 5 connect, subscribe, text and binary publish/echo. The binary default preview uses a labeled Hex fallback.
- [x] Add a searchable compact list of saved subscriptions for the selected profile, including offline filters and QoS; choosing a filter fills the editor. Live GUI review of this addition remains pending.
- [x] Replace the Publish history placeholder with a bounded in-session list of successfully queued publishes, including metadata and reuse of small composer inputs. Broker confirmation, persistence and GUI review remain open.

Topic browsing uses bounded viewport reads with no 500-row display cap. Explicit searches still show at most 500 matches, and the UI displays at most 500 history rows. Some MQTT 5 property fields, proxy credential editing and complete subscription management remain open. See [desktop guide](UI.md).

Gate: input, scrolling, switching and history remain usable during high-frequency reception.

## Phase 7 — Stability and release

- [ ] Run a 24-hour endurance test and investigate memory growth and resource leaks.
- [ ] Stress SQLite quota, WAL and checkpoint behavior.
- [ ] Test packaging and upgrades on all three platforms.
- [ ] Review licenses and third-party dependencies.
- [ ] Write release notes, user documentation and diagnostic guidance.
- [ ] Run and save the final same-load comparison with the original.

On 2026-11-17 the updated Windows release binary, including saved subscriptions and ingestion-budget changes, passed startup smoke and was assembled into an experimental portable archive for local evaluation. A bounded integrated app-core loopback probe completed short 100/s and 1,000/s smoke runs, but sustained throughput, memory growth and the original-client comparison remain unmeasured. Installer and upgrade testing remain open; the original project's license conflict remains unresolved pending maintainer or legal clarification, and this project's license has not been selected. Current functional-alpha evidence and limitations are recorded in [validation](VALIDATION.md). No full release gate is claimed.

The later telemetry-alpha Windows release archive includes profile deletion and compact UI state fixes and passed startup smoke; Linux source also passed workspace checks and headless desktop smoke. The newly measured queue pressure and hot-budget comparison are in [validation](VALIDATION.md). GUI input automation was blocked by a Windows access-denied error, so saved subscriptions, Publish history and the latest state transitions still need an interactive check. Full v1 gates above remain open.

The compact Publish composer now leads the right column, with MQTT 5 properties and Saved subscriptions folded by default. A Linux software-OpenGL Xvfb capture visually confirmed the toolbar, 60/40 split and stacked panels; the container Vulkan path remains black even for a minimal render probe and is recorded as an environment limitation.

The final alpha package was rebuilt after these UI and recovery changes and passed Windows startup smoke. The project remains a functional alpha: cross-platform installation, physical Linux GPU/Wayland, macOS, full accessibility/input, endurance, licensing and installer gates are still open.

Gate: all P0 acceptance cases pass, performance report is reproducible and known limitations are public. See [final acceptance](SPEC.md#phases-and-final-acceptance).

Interaction polish and accessibility follow-up:

- [x] Make desktop Topic row hover, pointer affordance and row click expansion match the reference; keep triangle and row toggles single and consistent.
- [x] Add clearable search/topic fields, visible selected/toggled states, compact dialog wrapping and accessible names/status summaries.
- [x] Expose the AccessKit tree, connection dialog focus trap, tree keyboard navigation, region shortcuts, chart summaries and keyboard resizers. Exercise the emitted Windows accessibility tree and Linux software-OpenGL keyboard flow.
- [x] Re-run workspace tests, strict Clippy, Windows release and Linux desktop build after the interaction pass.

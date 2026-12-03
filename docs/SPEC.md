# MQTT Explorer Rust specification

Status: architecture baseline; proposed technologies and versions require Phase 0 validation. Derived from the Chinese source specification in the repository. After the Phase -1 documentation commit, this file, [TASKS.md](TASKS.md), and the [ADRs](ADR/) are the direct implementation authority. Update the original design record when architecture changes to avoid divergence.

## Scope and goals

Build a desktop-only MQTT client for Windows, macOS, and Linux with a modern interface, higher throughput and lower, controlled memory use compared with the original MQTT Explorer. Manage multiple broker profiles and sessions; support MQTT 3.1.1 and 5.0, TCP/TLS and WebSocket/Secure WebSocket, username/password, client certificates and private CAs. Provide reconnect, multiple subscriptions with QoS and wildcards, unsubscribe, publishing with QoS/retain and MQTT 5 properties, retained messages, topic browsing/search/filter/statistics, message history/sort/filter/copy/export, and Raw, UTF-8, JSON, Hex and Base64 payload views. Expose rates, drops, queue backlog, memory and disk use.

The first release excludes browser/web/server or multi-user deployment, cloud accounts/sync, remote message proxying, broker functionality, a time-series or long-term business data platform, and arbitrary protocol auto-deserialization. Network, disk and large-payload decoding must never run on the UI thread.

## Architecture and execution

Presentation → Application → Domain / Infrastructure. The UI accesses core data only through application commands, queries and events; it holds neither MQTT clients nor storage connections. Rust is the shared language, Tokio handles background async work, and tracing supplies structured diagnostics. GPUI and Longbridge GPUI Kit are proposed for desktop UI; select exact compatible published versions and a stable Rust toolchain after platform validation and lock them. Never track Git main or commit a placeholder version. The proposed MQTT clients are rumqttc-v4-next (3.1.1) and rumqttc-next (5.0), originally illustrated at 0.34.0, behind adapters and dependency aliases; versions and coexistence require validation.

The GPUI thread owns windows, input, drawing and UI state. Each broker has an independent session actor, lifecycle, bounded command channel and cancellation token. Tokio handles sessions, network I/O, routing and async tasks. A dedicated blocking SQLite writer batches transactions; limited blocking readers or a read-only pool handle reads. A bounded worker pool decodes payloads. Never spawn one task per received message. All channels and caches are bounded; account for count and bytes where payloads accumulate.

The pipeline is MQTT event loop → bounded ingestion → processor → topic index and message repository → coalesced lightweight UI deltas → GPUI. Preserve order within a session; no global ordering across brokers is required. UI deltas contain stable IDs, counts and metadata, not payloads; initial refresh window is 16–33 ms, subject to measurement. Decouple reception from repaint, preserve selected rows and scroll anchors during arrivals, and allow auto-scroll to pause.

The current core includes a bounded session actor and protocol-neutral domain types; see [session behavior and limits](core/sessions.md). Manual acknowledgements occur only after the application accepts an envelope. Overload can require a driver rebuild, which does not provide restart-safe MQTT protocol state or guarantee broker redelivery. These partial implementations do not satisfy the later integration and release gates.

### Module boundaries

| Component | Responsibility | Boundary |
| --- | --- | --- |
| domain | IDs, topics, messages, QoS, business errors | No GPUI, SQLite or MQTT client |
| mqtt-adapter | Protocol, client and TLS adaptation | No GPUI; client types do not leak |
| session-manager | Broker actors, reconnect, state | No UI components |
| topic-engine | Trie, interner, filters and visible row index | No GPUI or SQLite |
| message-store | Hot payloads, indexes, budget and eviction | No GPUI |
| archive-sqlite | Schema, migrations, batch archive, paged reads | No GPUI |
| decoder | On-demand UTF-8, JSON, Hex and Base64; bounded Value decompression | No GPUI |
| app-core | Facade, commands, queries, events | No GPUI components |
| ui-gpui | Views, layout, themes and UI state | No concrete MQTT client types |
| testkit | Mock broker, generators and fixtures | No production UI |

Recommended workspace: apps/desktop; crates/domain, mqtt-adapter, session-manager, topic-engine, message-store, archive-sqlite, decoder, app-core, ui-gpui and testkit; benches; assets; packaging/windows, macos and linux; and docs/benchmarks. Commit Cargo.lock and a validated pinned toolchain; establish crate dependency directions and CI before substantive implementation.

The current Phase 0 workspace contains only the desktop, UI, protocol and archive probes. Its provisional, compiled dependency set is Rust 1.98.1, GPUI Kit 0.10.0 with exact GPUI pre snapshots 0.3.12, the two MQTT clients at 0.34.0 and rusqlite 0.43.0. These versions are locked; they are not a declaration that all platform gates are met. The source's illustrative rusqlite `0.3` is superseded by the verified API used in the spike. See the [spike records](spikes/) and ADRs for evidence and unresolved gates.

## Application interfaces

Commands: create/update/delete connection, connect/disconnect, subscribe/unsubscribe, publish, clear connection history, update storage policy, retry archive, and export messages by query and format. Queries: list connections, get connection state, query topics by connection/filter/page, get topic detail, query message pages by topic/cursor/limit, get message metadata, load payload by message ID, and get runtime/storage statistics. Events: connection state changes, topic additions/updates, message batches, archive success/failure, degraded storage, ingestion backpressure, drops and runtime statistics.

A MessageRepository provides asynchronous paged message queries, payload loading and per-connection history clearing. A PayloadArchive provides asynchronous batch append yielding commit receipts and payload reads. Define concrete error types, Send/Sync boundaries and async trait mechanisms during implementation; these contracts are architecture, not compile-ready APIs. Session commands cover connect, disconnect, subscribe, unsubscribe and publish; events cover state changes, received publishes, acknowledgements, errors and statistics. Adapter types convert client-specific types to domain types.

## Message storage and resource limits

Use complete raw bytes (proposed bytes::Bytes) in a hot cache and SQLite WAL BLOB cold archive. The configurable hot payload budget defaults to 256 MiB. The hot budget is not a process RSS limit: metadata, queues, runtime, UI and read caches also require independent control. Metadata includes unique MessageId, connection and topic IDs, receive time, QoS, retain, dup, payload length, optional MQTT 5 properties and payload state (Hot, PendingArchive, Archived or Unavailable with reason). Use restart-unique IDs such as UUID/ULID; use stable generation-aware runtime topic IDs and persistent database topic IDs.

On publish, assign metadata and register payload, update the topic index, then check the global budget. At the soft threshold mark oldest unpinned payloads pending, enqueue them in an archive queue bounded by count and bytes, and write metadata and raw BLOB in batched transactions. **Only release original hot bytes after successful commit.** On demand, load archived payload by ID asynchronously into a bounded LRU read cache. Failure retains pending data and exposes failure; it must never claim durability before commit.

Recommend initial writer thresholds of 100–500 records, 50 ms, or 4 MiB, whichever occurs first; single writer, limited readers, WAL with synchronous=NORMAL by default, evaluate FULL for stronger power-loss durability, periodic checkpoint and idle cleanup. Monitor actual DB and WAL sizes and available disk, not just logical payload bytes. If measured throughput is inadequate, evaluate append-only segments plus SQLite metadata behind PayloadArchive; do not implement both archive systems in v1.

Suggest a configurable 16 MiB maximum inbound payload. Messages above the hot single-item threshold go directly to the bounded archive path. Never silently truncate stored payloads; reject messages exceeding the configured hard limit visibly with topic, length and reason. Previews may be partial only if labeled truncated and the complete original length is shown. Keep original bytes; derive views on demand.

The application does not cap the disk archive or automatically prune old messages. Report archive disk usage and allow explicit per-broker and global history clearing. Default to no compression. Full queues must apply consumption/network backpressure rather than grow indefinitely; verify manual ACK, ACK timing and event-loop pause semantics for QoS 1/2. QoS 0 cannot guarantee retransmission: expose overload/disconnect losses with counters and status. Disk full, permissions and corruption cause visible Storage Degraded state, bounded pending storage and retry/recovery/cleanup actions. On normal shutdown, stop ingestion and keep saving accepted messages in bounded batches until complete or an error occurs. A write failure leaves the application open so the user can retry.

SQLite should deduplicate topic strings in a topics table keyed by profile and topic; archived messages reference topic IDs and store metadata and BLOB, indexed by profile, topic, descending time and ID. Profiles store non-sensitive metadata. Migrations must establish schema version, foreign-key policy, retention metadata, indexes and transaction boundaries. Test actual schema and query plans.

## Topic engine

Use a trie with interned segment strings. Nodes keep stable ID, parent, segment, children, latest message ID, count and last update; history resides in the repository, not nodes. Names are case-sensitive and preserve empty levels, leading/trailing slashes and Unicode without trim, case conversion or path normalization. Distinguish publish topic names from subscription filters; interpret + and # according to MQTT filter rules, including special wildcard matching for $SYS and other $ topics. Clean empty nodes lazily while respecting expansion state and history references.

Keep expansion state separate from the trie. Build a visible-row index from trie and expanded IDs, and update that index on expansion/collapse instead of rebuilding the trie. Virtual lists render viewport rows plus bounded overscan, including at 100,000 topics. Stable IDs anchor selection and scroll; large searches, sorts and filters run off the UI thread. Discard stale asynchronous payload results after selection changes.

## UI, configuration and privacy

The user-supplied screenshot is the layout baseline for the next desktop UI iteration: use a dense two-pane tree and detail layout, a top toolbar and stacked panels on the right. An independent visual style is allowed, and functional buttons must be preserved. Target roughly 60% of the main width for the tree and 40% for the detail panels. Topic rows should be compact enough to show many levels and dozens of rows at once. This is a design target, not a description of the current implementation. The screenshot is a conversation reference, not a repository asset; do not reuse original-project code or assets. The conceptual arrangement is:

```text
+-------------------------------------------------------------------+
| Profiles, search, pause and connection status                     |
+---------------------------------------+---------------------------+
| Connections and compact topic tree    | Topic                     |
|                                       +---------------------------+
|                                       | Value and message history |
|                                       +---------------------------+
|                                       | Publish                   |
|                                       +---------------------------+
|                                       | Stats                     |
+---------------------------------------+---------------------------+
```

Provide a compact, adjustable desktop window with connection access and a virtual topic tree on the left and collapsible Topic, Value, Publish and Stats panels on the right. Keep the message table available within Value history instead of giving it the central workspace. Selecting a topic drives its path, payload, message history and editable publish topic; expanding a branch is a separate action. Include connection editing (protocol, address, authentication, TLS, proxy), subscriptions, publishing, statistics, settings, themes and shortcuts. Show cold-load progress. Support keyboard, focus, clipboard, input methods, file selection and basic accessibility across platforms.

Keep profile metadata, non-secret connection options, subscriptions, layout/theme/shortcuts, archive policy and schema version in SQLite. Store passwords, tokens and private-key passphrases in OS credential storage (Windows Credential Manager, macOS Keychain, Linux Secret Service); SQLite stores references only. Keep user-selected certificate paths separate from credentials and do not copy certificates without consent. Do not log credentials, private keys or complete payloads. The v1 local history database is plaintext: explain this in settings and user documentation. Use standard OS data directories; manage configuration and history separately, allow viewing, clearing and changing archive location, and clearly communicate whether uninstall retains user data.

The desktop checks the project's public GitHub Releases on launch, off the UI thread, without sharing MQTT settings, credentials or history. Only a newer stable release prompts. On Windows and macOS, require separate user actions to download and install; verify the exact platform package against that release's SHA-256 manifest. Wait for successful normal shutdown before the installer takes over. On Linux, open the release page without replacing files. Keep update networking and process handoff in the desktop and display state and actions in the UI crate.

The optional [local agent interface](agent-integration.md) is off by default. It exposes a bounded, redacted query surface over authenticated loopback IPC, uses read-only archive access while the desktop is closed, and never changes the view for a query. Desktop approval gates Broker control. The standalone CLI and stdio MCP server share the same command contract. The desktop owns the service lifecycle; app-core owns queries and revalidates an approved profile and session before broker control.

## Validation and benchmarks

Phase 0 must validate GPUI Kit build/window/input method/clipboard/file picker/accessibility on all three platforms; virtual list and data table; both MQTT clients in one workspace, protocol APIs, QoS/manual ACK, event-loop backpressure, TLS, WebSocket and proxy; SQLite WAL+BLOB batch throughput/write amplification/disk usage; and the original project's license conflict. Record versions, results and risks in ADRs. Adjust choices if the gate fails; do not proceed to large-scale development on assumptions. Establish an original-client baseline before comparison.

Use a reproducible same-machine, same-broker and same-load harness. Matrix: 1K/10K/30K/100K topics; 1K/10K/50K messages/s in tiers; 100 B/1 KiB/10 KiB/100 KiB/1 MiB/16 MiB payloads; 1/5/10 brokers; 10K/100K/1M history records; collapsed/single branch/all expanded/search/rapid switching UI; and 15-minute/1-hour/24-hour runs. Record RSS/working set, hot and metadata bytes, DB+WAL, queue count/bytes, message and byte rates, archive throughput/batches/commit latency, receive-to-visible and hot/cold load P50/P95, UI frame P50/P95/P99, drops and archive failures.

Initial targets are engineering test targets, not proven promises: hot budget 256 MiB; 100K topics load/search with only visible UI rows; sustained 10K messages/s across payload and archive scenarios; 50K/s only a short peak exploration; responsive input/scroll with a 16.7 ms frame budget at 60 FPS; immediate hot and visibly asynchronous cold loading; stable memory over one hour rather than linear growth with message count; and 24-hour resource/queue/drop curves. Compare original and new clients for idle memory, loaded RSS, history memory/disk, tree interactions, P95 visibility and long-run memory slope, separating baseline, stable load, peak and archive states.

Unit and property tests cover exact topic semantics, interning, stable IDs and lazy cleanup. Storage tests cover arbitrary binary bytes, large and over-limit payloads, post-commit release, length/hash round trips, restart paging, queue bounds, pruning, DB/WAL checkpointing, failure injection (disk full, permission, corruption, interrupted write), failure counts and consistent clearing. Integration tests use Mosquitto and compatibility tests with EMQX: both protocol versions, QoS 0/1/2, retain, Will, clean start/session expiry, multiple filters, TLS/custom CA/client certificate, WS/WSS, reconnect, bursts, slow disk and multiple brokers. UI tests cover virtualization, stable scrolling/selection, stale reads, layout recovery and accessibility. Release checks include three-platform builds, Windows install/uninstall/upgrade, macOS signing/notarization and Intel/Apple Silicon if supported, Linux X11/Wayland, secret-free logs, shutdown flush and crash recovery of committed history.

## Phases and final acceptance

Use [TASKS.md](TASKS.md) for complete phase checklists and gates. Phase -1 bootstraps and separately commits documentation before Phase 0 code. Phase 0 validates technologies and license; Phase 1 establishes workspace/CI; Phase 2 domain/topic engine; Phase 3 MQTT/session; Phase 4 bounded store/archive; Phase 5 decoder/app core; Phase 6 UI; Phase 7 stability/release. Implement one phase or independently acceptable subtask at a time, with tests and separate commits. Read this specification, tasks and all ADRs before each task. Describe crates/interfaces/tests before coding; update ADR and specification for architecture changes; justify new dependencies; run fmt, clippy and relevant unit/integration tests and report failures. Report changes, interfaces, tests/commands, measurements, unresolved issues and documentation changes. Do not claim unmeasured performance.

V1 is complete only when all three platforms install, start, connect and exit; core 3.1.1/5.0 tests pass; topic and message views virtualize; high-frequency reception preserves UI responsiveness; old payloads archive and reload intact under memory pressure; failure/backpressure/drop states are visible; large payloads are not silently truncated; in-memory resources stay within configurable budgets; and a reproducible same-environment comparison with the original is saved. All P0 acceptance cases must pass and known limitations be published.

## Legal and references

The original [MQTT Explorer repository](https://github.com/thomasnordquist/MQTT-Explorer) has conflicting license declarations on `master`, recorded in the [license investigation](spikes/license.md). The unchanged classic v0.3.5 [application icon](../apps/desktop/resources/ICON-NOTICE.txt) is attributed under the license of that tagged release. Other upstream code and assets require separate authorization. This project's independent implementation is licensed under [CC BY-ND 4.0](../LICENSE). Third-party components retain their own licenses. Original issues [#103](https://github.com/thomasnordquist/MQTT-Explorer/issues/103), [#612](https://github.com/thomasnordquist/MQTT-Explorer/issues/612), and [#836](https://github.com/thomasnordquist/MQTT-Explorer/issues/836) motivate topic scale, stable GUI and payload handling; they are not benchmark evidence.

References: [GPUI Kit](https://github.com/longbridge/gpui-kit), [documentation](https://gpui-kit.com/), [MQTT 5 client](https://docs.rs/rumqttc-next/latest/rumqttc/), [MQTT 3.1.1 client](https://docs.rs/rumqttc-v4-next/latest/rumqttc/), [Tokio](https://docs.rs/tokio/latest/tokio/), [bytes](https://docs.rs/bytes/latest/bytes/), [rusqlite](https://docs.rs/rusqlite/latest/rusqlite/), [SQLite WAL](https://www.sqlite.org/wal.html), [keyring](https://docs.rs/keyring/latest/keyring/), [cargo-dist](https://axodotdev.github.io/cargo-dist/). Consult current pinned GPUI Kit docs/examples and its official AI coding skill before UI implementation.

# Application core facade

CoreHandle::open opens configuration and history databases on a dedicated blocking worker; open_default resolves the OS application data directory. Invoke startup off the UI thread. The handle is cloneable and async calls communicate through bounded channels and oneshot replies; the service owns its Tokio runtime, so callers do not need a Tokio context. Busy reports admission pressure. MQTT sessions and per-session inbound relays run independently; archive writes and configuration I/O run on the blocking worker. Incoming envelopes retain their session byte permits until stored and acknowledged or rejected.

The facade provides profiles, settings, connect/disconnect, subscriptions, publish, bounded snapshots, topic expansion, history pages, payload access, decoding, history clearing, flush and shutdown. A snapshot returns at most 500 topic rows and 200 messages, with the total visible row count and the start offset of its topic window. The desktop can request another window or apply an expansion and read the resulting window without requesting message history. Search includes up to 500 matching topics plus their shared ancestors. The truncation flag counts matches, not rows. Filtered expansion is independent of the ordinary tree. History is newest-first using receive time and UUID; runtime topic IDs are reassigned after reopening or when an idle connection's topic index is evicted and restored. Callers should obtain fresh IDs from a new snapshot after changing connections.

A raw payload result holds a shared read-budget permit until the last returned Bytes clone is dropped. Decoding admits at most two jobs, reserves input/result budget and produces an explicitly truncated preview capped at 1 MiB. Caller-held previews and other returned values are outside the worker's accounting. Per-session and storage budgets constrain logical bytes, not total process RSS. Topic searches run on the worker. Path matches take priority; latest UTF-8 values are checked one message at a time across successive reads. The active query caches match decisions, not payloads. Search latency under sustained large workloads has not been established.

Settings validation and persistence run on the worker. Visual preferences preserve the hot store and active sessions. Changing a storage budget or payload limit stops sessions, flushes pending records and replaces the store; reconnect to use the new limits. Credential references use the OS vault; this module does not log secrets. OS keychain operations and database updates cannot form one atomic transaction.

Deleting a profile also removes its saved subscriptions, chart preferences and local history. The worker attaches the opened history database to the configuration connection so that a rejected delete in either database rolls back both sets of changes. The existing stop and pre-delete flush still occur before this transaction. Because the archive uses WAL, this does not guarantee cross-file atomicity if the host crashes during commit.

`clear_all_history` clears archived messages, topics and tombstones in one SQLite transaction and discards already processed hot messages only after commit. It leaves configuration and sessions untouched. The worker replies with a new history generation, which other windows see in their next snapshot. Callers must discard selections and cached results that use older topic IDs. Requests processed after the clear, including queued inbound messages, can populate the new history. This is a logical clear within the current data directory, not an operation on the broker or existing export files.

Export is a single background job per core. It writes complete payloads to a new destination and returns message and byte counts. Existing files are never overwritten. An error or cancellation may leave a partial output file. Retention, history clearing and profile deletion are blocked during export. If archiving reaches quota during export, it reports storage degradation instead of pruning. Export uses a receive-time/UUID cutoff and paginated reads. Clock rollback and concurrent arrivals can affect inclusion. Payloads that become unavailable cause an error. The selected export destination is outside the archive quota.

Physical DB/WAL/SHM quota checks use snapshots and an estimated incoming batch size. SQLite metadata, WAL and VACUUM can temporarily use additional disk; these checks are not a strict filesystem quota. Retention and maintenance can be slow. Shutdown attempts to flush for up to five seconds between SQLite operations; a single blocking operation cannot be preempted and an error indicates incomplete persistence. Full production backpressure, fault recovery, accessibility and cross-platform performance remain under validation.

## JSONL payloads

Each JSON object has one of two payload representations. `payload_len` always counts original bytes.

| `payload_encoding` | Field | Recovering the original bytes |
| --- | --- | --- |
| `utf8` | `payload` | Parse the JSONL row, then encode the string as UTF-8. |
| `base64` | `payload_base64` | Decode the string as standard Base64. |

Valid UTF-8 without control characters other than tab, carriage return and line feed is stored as text. Empty payloads are empty strings. Text that contains JSON keeps its original whitespace and number spelling. JSON string escaping keeps each record on one physical line.

Older JSONL files have only `payload_base64` and omit `payload_encoding`. Readers that previously assumed every row contains `payload_base64` should branch on `payload_encoding` and treat a missing tag as Base64. CSV uses `payload_base64` for every row.

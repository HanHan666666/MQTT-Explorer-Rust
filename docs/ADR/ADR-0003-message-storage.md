# ADR-0003: Message storage

Status: **Proposed**

## Context

Complete payloads and large histories must remain available under bounded memory use, including storage failures. An application-imposed disk quota could prune history and still reject a pending write, preventing normal shutdown.

## Options

Memory-only history, a custom append-only segment store with SQLite metadata, or another embedded database.

## Proposed decision

Use bounded hot memory and SQLite WAL+BLOB cold archive, with a dedicated batched writer and limited readers. Report archive disk usage without enforcing a quota. Retain history unless the user explicitly clears it or deletes its profile. Release original bytes only after commit; retain visible failure and backpressure states.

## Validation

Phase 0: measure batch throughput, write amplification and actual DB/WAL disk use. Stress failure, bounded queues, retention, recovery and byte-exact reads. Consider segment storage only if measurements justify it.

On Windows, the Phase 0 SQLite spike passed six archive tests covering binary and 16 MiB round trips after reopen, atomic duplicate-key rollback, query-only write refusal with caller bytes retained, malformed database rejection, and WAL checkpoint/reopen. This validates those isolated behaviors, not the production design. The benchmark uses a simplified ID/BLOB table, without planned topic metadata, foreign keys, indexes, retention or asynchronous bounded queues; see [the spike](../spikes/sqlite.md). Throughput, write amplification, disk pressure, failure recovery and three-platform evidence remain incomplete. The decision remains Proposed. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

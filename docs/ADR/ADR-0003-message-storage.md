# ADR-0003: Message storage

Status: **Proposed**

## Context

Complete payloads and large histories must remain available under bounded memory and disk use, including storage failures.

## Options

Memory-only history, a custom append-only segment store with SQLite metadata, or another embedded database.

## Proposed decision

Use bounded hot memory and SQLite WAL+BLOB cold archive, with a dedicated batched writer and limited readers. Release original bytes only after commit; retain visible failure and backpressure states.

## Validation

Phase 0: measure batch throughput, write amplification and actual DB/WAL disk use. Stress failure, bounded queues, retention, recovery and byte-exact reads. Consider segment storage only if measurements justify it.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

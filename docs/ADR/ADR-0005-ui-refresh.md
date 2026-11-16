# ADR-0005: UI refresh

Status: **Proposed**

## Context

High-frequency reception must preserve interactive scrolling and stable selections without coupling storage to repaint.

## Options

Redraw on every message, rebuild the full tree, or use a slower fixed polling interface.

## Proposed decision

Use lightweight ID/metadata deltas, coalescing initially at 16–33 ms, and virtualized rows with bounded overscan.

## Validation

Measure frame and receive-to-visible latency, verify viewport-bounded nodes and stable selection/scroll under load, and reject stale payload results. Tune timing from evidence.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

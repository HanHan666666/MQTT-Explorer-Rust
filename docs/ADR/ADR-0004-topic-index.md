# ADR-0004: Topic index

Status: **Proposed**

## Context

Hierarchical, case-sensitive MQTT topics must scale to 100K entries without allocating a UI node per topic.

## Options

Flat maps with repeated full topic strings, a database-only index, or directly rendering the complete tree.

## Proposed decision

Use a trie and segment interner with stable IDs, an independent expansion set and a visible-row index.

## Validation

Verify MQTT wildcard and $ topic semantics, empty levels, Unicode, stable IDs and interner reuse with unit/property tests; benchmark 100K topics and visible rows.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

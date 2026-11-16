# ADR-0001: UI framework

Status: **Proposed**

## Context

A single native desktop interface must work on Windows, macOS and Linux while supporting large virtualized data sets.

## Options

Other native Rust UI frameworks, web-based desktop shells, or a custom component layer.

## Proposed decision

GPUI with Longbridge GPUI Kit is proposed; use published compatible versions and a pinned stable toolchain, rather than tracking Git main.

## Validation

Phase 0: build and launch on all three platforms; test windowing, input methods, clipboard, file picker, accessibility, virtual list and data table. Record exact versions and results before accepting.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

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

On Windows, the GPUI Kit 0.10.0 / gpui-pre 0.3.12 spike built, launched and shut down; manual inspection confirmed text entry and independently scrolling synthetic topic and message views, with a constrained DataTable accessibility tree. Details and limits are recorded in [the GPUI spike](../spikes/gpui.md). IME, clipboard, file selection and accessibility need further verification. A Debian Bookworm Docker container using Rust 1.98.1 passed `cargo check --locked -p desktop --all-targets -j 4`, linked the desktop binary, and completed a native startup/shutdown smoke run under Xvfb, Mesa and D-Bus with exit 0. [The container record](../spikes/linux-container.md) includes the environment and limitations. Linux physical-desktop visual and interaction checks, Wayland, and macOS build and interaction checks remain outstanding, so this decision stays Proposed. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

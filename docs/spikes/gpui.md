# GPUI native desktop spike

Status: **in progress**. Phase 0 and ADR-0001 remain open pending platform evidence.

The spike uses the published `gpui-kit = 0.10.0`, which pins the upstream `gpui-pre` and `gpui-pre-platform` snapshots to `=0.3.12`. The facade supplies the native GPUI backend, the component layer and assets; the application does not embed a browser. The crate versions and exact transitive dependencies are recorded in Cargo.lock.

To reproduce the original spike, use source commit `bf9c3631aebe2de2abb7ef530b73a5bbd1611632` and run `cargo run -p desktop` from a graphical session. The spike is explicitly offline and its topic and table rows are synthetic. The list and table expose 100,000 synthetic positions, with topic list size metadata created on a worker before application startup and cell strings produced only when requested. Their visible rows are rendered by GPUI Kit's virtual list and DataTable respectively; this demonstrates API usage, not a measured performance guarantee. The input field exercises text entry, focus and standard clipboard commands; it does not filter data. `cargo run -p desktop -- --smoke-test` requests normal GPUI shutdown after two seconds, allowing a bounded native startup check; it does not verify visual correctness or interactive behavior. See the [desktop guide](../UI.md) for the current application command.

A Windows diagnostic build initially failed to execute the locally compiled `rustversion 1.0.23` build script with access denied / missing executable. The precise cause is unconfirmed. Resolving `rustversion` to 1.0.22 in Cargo.lock progressed past that script; `cargo check -p desktop` then passed on Windows; a later native build and smoke launch succeeded. Similar reports have implicated antivirus in other Rust builds, but this observation alone does not identify antivirus as the cause.

## Required evidence

- Windows: `cargo check -p desktop`, build/link and timed native smoke startup/shutdown passed with the locked 1.0.22 diagnostic dependency. A 1280 × 800 dark window rendered. Text entry of `MQTT input test123` worked; scrolling changed the visible topic range from 00000 to 00013 and the message range from 99985 to 99973 independently. At one observed position, the DataTable accessibility tree contained 15 rows plus its header, out of 100,000 synthetic rows. This is evidence of a constrained visible viewport, not a benchmark or accessibility audit. IME composition, clipboard, file picker, complete keyboard/focus navigation and assistive technology behavior remain **pending**.
- macOS: build/start and the same interactive checks: **pending**.
- Linux: a Debian Bookworm container passed `cargo build --locked -p desktop -j 4` and a bounded native startup/shutdown smoke run under Xvfb, Mesa and D-Bus (exit 0). See [the container record](linux-container.md). A physical graphical desktop, visual rendering, Wayland, input method, clipboard, file picker, keyboard/focus, accessibility and interactive scrolling remain **pending**.
- The native file picker probe is implemented after the initial Windows observation; selection and cancellation remain unverified. It does not read selected files.
- No benchmark or accessibility conformance claim is made.

## Sources and prerequisites

- [Official installation guide](https://gpui-kit.com/docs/installation.md): Windows 10+, MSVC Rust target, VS 2022 Desktop development with C++ including Windows SDK, and CMake on PATH. The guide specifies Rust 1.92 or later for the upstream repository lockfile; the actual resolved graph may require newer.
- [Official getting started](https://gpui-kit.com/docs/getting-started.md): initializes Kit once and opens a native window with a root.
- [DataTable](https://gpui-kit.com/component/data-table.md), [VirtualList](https://gpui-kit.com/component/virtual-list.md): virtualized rendering and state APIs.
- [GPUI Kit coding skill](https://github.com/longbridge/gpui-kit/blob/main/skills/gpui-kit/SKILL.md) and [design skill](https://github.com/longbridge/gpui-kit/blob/main/skills/gpui-kit-design-guides/SKILL.md).

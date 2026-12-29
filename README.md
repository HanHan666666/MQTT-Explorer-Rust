# MQTT Explorer Rust

English | [简体中文](README.zh-CN.md)

[![Latest Release](https://img.shields.io/github/v/release/HanHan666666/MQTT-Explorer-Rust?include_prereleases&label=release)](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest)
[![License: CC BY-ND 4.0](https://img.shields.io/badge/License-CC%20BY--ND%204.0-lightgrey.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-blue.svg)](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest)

[View on Trendshift](https://trendshift.io/repositories/437082)

[Download for Windows, macOS, or Linux](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest) · [Packaging and Linux compatibility](packaging/README.md)

**A 1:1 native Rust remake of the original Electron [MQTT Explorer](https://github.com/thomasnordquist/MQTT-Explorer), striving to faithfully restore a 1:1 user experience—without Electron or Chromium overhead.**

Built from scratch in Rust with [GPUI](https://gpui-kit.com/), this independent cross-platform desktop **MQTT 3.1.1 & 5.0 client** (and lightweight Electron alternative) for Windows, macOS, and Linux recreates MQTT Explorer's classic two-pane layout, stacked sidebar panels, connection manager, live charting, and diff view, while adding under-the-hood improvements such as an async Rust core, bounded memory caches, and SQLite WAL persistence. The unchanged classic application icon is [attributed separately](apps/desktop/resources/ICON-NOTICE.txt); no upstream application code is included.

Beyond reproducing the classic feature set, this implementation also introduces new capabilities:
- **Persistent Message History & Workspace State:** Archives message history in a local SQLite WAL database so you can reopen and browse offline history across restarts, while persisting connection profiles, subscription filters, pinned chart definitions/settings, and UI preferences.
- **Compressed Payload Decompression (`LZ4`, `Gzip`, `Zstd`):** Automatically detects or lets you manually select **LZ4** (Frame & Block), **Gzip**, and **Zstandard (`zstd`)** decompression via `Value → … → Decode as…`, integrated across Value previews and diffs, Topic Tree and History summaries, live charts, and CSV / JSONL exports while keeping original wire bytes intact on disk.
- **Open and Compare Payloads Externally:** Use `↗` in the Value panel to inspect a full payload in your default app or compare two messages in a tool such as VS Code, IntelliJ IDEA, Zed, WinMerge, or Beyond Compare.
- **Edit and republish:** Click the pencil in Value to load the selected full message into Publish. The draft inherits the topic, received QoS and detected compression, with Retain off. JSON indentation preserves number spelling and duplicate keys. Change compression or the trailing NUL in the compression menu, then click Publish to send. Opening a single value externally does not reformat it.
- **Message History Export (`CSV` & `JSONL`):** Export topic message history to **CSV** or **JSONL** with one click, automatically applying your active decompression mode (`LZ4`, `Gzip`, `Zstd`).
- **Low-Memory Compact Mode for Embedded Linux:** Automatically engages on `<= 2 GiB` Linux systems (such as Raspberry Pi), scaling the hot payload cache down to 16 MiB so the client stays responsive on resource-constrained devices.
- **Local Agent Integration:** Use `mqtt-explorer-cli` or its stdio MCP server to inspect the selected topic and query live and archived messages together. The interface is off by default; broker control requires separate desktop authorization. See the [agent guide](docs/agent-integration.md).

> [!NOTE]
> **Development status: functional alpha.** Core broker connections, topic browsing, payload inspection/decompression, live charting, publishing, and history export are implemented and exercised on Windows and headless Linux, while full cross-platform v1 acceptance gates remain open. See [validation status](docs/VALIDATION.md) and [reference layout differences](docs/design/reference-layout.md) for verified behavior and known limits.

---

## Screenshots

Captured directly from the running native desktop application using sample telemetry and local test data. Click any screenshot to view it at full resolution.

### Light & Dark Workspaces

![Topic tree, pinned sensor charts, and a color-coded diff of a Gzip-compressed JSON payload](docs/design/images/readme-workspace.png)
*Light mode workspace: virtual topic tree with inline previews, Gzip-decompressed JSON diff, and pinned real-time charts.*

![Dark mode workspace with multi-topic charts and JSON syntax highlighting in Publish](docs/design/images/charts-and-json-dark.png)
*Dark mode workspace: pinned multi-topic charts, topic breadcrumbs, Value format switcher, and JSON syntax-highlighted Publish editor.*

### Feature Showcase

| Connection Manager | Classic Stacked Sidebar |
| :---: | :---: |
| ![Broker profile editor with protocol, TLS, and authentication settings](docs/design/images/readme-connection.png) | ![Stacked Topic, Value, Publish, and Stats panels with Retained badge](docs/design/images/classic-sidebar.png) |
| Profile list, `mqtt` / `ws` protocols, independent TLS encryption & certificate validation toggles, and credentials. | `Topic` breadcrumbs & retained clear, `Value` with `RETAINED` badge, `Publish` composer, and `Stats` diagnostics. |

| Message History & Diff | Inline JSON Field Chart Preview |
| :---: | :---: |
| ![Expanded message history with diff between historical and latest messages](docs/design/images/sidebar-history-diff.png) | ![Inline JSON field hover sparkline preview and pin action](docs/design/images/chart-field-hover.png) |
| Inspect historical messages while pausing live updates, compare latest vs. selected payload, and export CSV / JSONL. | Hover any numeric JSON field in `Value` for a 48-sample preview tooltip, then pin it directly to the chart panel. |

| Chart Card Settings | Native Application Menus |
| :---: | :---: |
| ![Chart settings menu for Y/X axes, curve interpolation, size, and color](docs/design/images/chart-settings-menu.png) | ![Native Application, Edit, and View desktop menu bar with shortcuts](docs/design/images/edit-menu.png) |
| Customize Y-axis bounds, X-axis time windows, curve interpolation, card size, trace color, and card order. | Native desktop `Application`, `Edit`, and `View` menus with platform shortcuts and 50%–200% interface zoom. |

---

## Why Rust + GPUI?

- **Faithful UX without Electron:** Recreates MQTT Explorer's 64 px toolbar, 60/40 resizable topic-tree/detail split, 20 px virtualized tree rows, centered connection dialog, persistent 300 px Settings drawer, and stacked `Topic` / `Value` / `Publish` / `Stats` panels in native GPU-accelerated GPUI.
- **Off-UI-thread architecture:** Networking (`tokio`), topic indexing, SQLite WAL archiving (`rusqlite`), and payload decoding/decompression run on dedicated background workers so high-frequency bursts do not block UI input.
- **Bounded live memory:** Configurable hot payload cache (256 MiB default, or 16 MiB in Linux Compact mode on `<= 2 GiB` systems) and windowed 500-row virtual topic/history views. The local history archive has no application-imposed size cap and can grow with traffic. Linux Compact mode is specifically optimized for low-memory devices like Raspberry Pi, though it has not yet been tested on real Raspberry Pi hardware as I do not own one—community testing and feedback are very welcome!
- **Safety & separation:** Written in safe Rust with clean crate boundaries separating pure domain logic, MQTT adapters, storage, decoding, and GPUI presentation.

---

## Implemented Features

- **Connections & Security**
  - MQTT **3.1.1** and **5.0** over **TCP**, **TLS**, **WebSocket (`ws`)**, and **Secure WebSocket (`wss`)**.
  - Multiple saved broker profiles and simultaneous active broker sessions; multi-window views (`Ctrl+N` / `Cmd+N`) sharing live sessions and history.
  - Custom server CA, mutual TLS client certificates and keys, independent TLS encryption & certificate validation toggles, HTTP `CONNECT` proxy, Last Will (UTF-8 text up to 16 KiB), and saved Topic/QoS subscription filters with MQTT 3.1.1 reconciliation.
  - Broker passwords stored via the OS credential service (`keyring`: Windows Credential Manager, macOS Keychain, Linux Secret Service).
- **Topic Tree & Search**
  - Virtualized topic trie preserving case, empty levels, and Unicode segments, with inline latest-value previews, topic/message subtree counts, and brief activity highlights.
  - Instant case-insensitive substring search across topic paths and latest UTF-8 payloads (up to 500 matches, preserving ancestor paths) plus pause/resume live updates.
- **Payload Inspection, Decompression & Diff**
  - Views for `Text (UTF-8)`, `Formatted JSON`, `Hex`, and `Base64`, with JSON and XML syntax coloring (up to 256 KiB) and automatic Hex fallback for binary payloads.
  - Automatic detection or explicit `Decode as...` selection for **Gzip**, **Zstandard (`zstd`)**, **LZ4 Frame**, and **LZ4 Block**, applied across Value previews, inline Tree/History summaries, charts, and exports.
  - Color-coded side-by-side line diff (`<>`) between the previous and latest message or any selected historical message, plus copy and single-topic retained-message clearing.
  - In single-value mode or when there is only one message, `↗` opens the full payload using the system's file association. In diff mode with two messages, it sends the same pair to your chosen tool, older on the left and newer on the right. The app remembers both the display mode and comparison tool; use the adjacent arrow to switch tools, choose a launcher manually, or export both files. See [supported tools and setup](docs/external-comparison.md).
- **Charts**
  - Automatic discovery of numeric JSON fields (including numeric strings, booleans, `on`/`off`, and comma decimals) and scalar numeric topics.
  - Hover sparkline preview (up to 48 samples) and persistent per-connection pinned chart cards (up to 64 saved definitions, up to 12 displayed cards, 500-sample history) with configurable axes, interpolation, size, and color.
- **Publishing & History Export**
  - `raw`, `xml`, and `json` composer modes (with on-demand JSON formatting), `UTF-8` / `Hex` / `Base64` byte encoding, native file import (up to 16 MiB), QoS 0/1/2, `retain`, `Ctrl+Enter` / `Cmd+Enter` publish shortcut, MQTT 5 publish properties editor, and in-session Publish history (up to 20 entries).
  - Paginated message **History** with live-pause inspection and **Export CSV** / **Export JSONL** (preserving active decompression mode and never overwriting existing files).
- **Accessibility & Ergonomics**
  - Light & Dark modes, configurable time locales (`System default`, `ISO 8601 (UTC)`, `UTC epoch`, etc.), 50%–200% view zoom, keyboard shortcuts (`Ctrl+L`, `Ctrl+F`, `Ctrl+Shift+P`, `Ctrl+O`, `F6`/`Shift+F6`, `F10`), and AccessKit semantic nodes.

---

## Performance Observations

The repository records controlled single-machine measurements in [`docs/benchmarks/`](docs/benchmarks/README.md) and [`local-verification-plan.md`](docs/validation/local-verification-plan.md) (not cross-platform guarantees; side-by-side same-load comparison with the original Electron client and 24-hour endurance runs remain open):

| Area | Workload & Environment | Measured Result | Report |
| --- | --- | --- | --- |
| **Topic Engine** | 100,000 synthetic topics (`devices/00000`–`99999`), Windows release `topic-bench` | Insert `0.051 s`, scan `devices/+` `0.012 s`, expand `0.0025 s` | [Windows topics](docs/benchmarks/2026-11-16-windows-topics.md) |
| **SQLite Archive** | 180 s × 8,000 msg/s (128 topics, 64 B, 1 MiB hot cap), Docker Linux release core | **1,440,000 / 1,440,000** rows archived (`7,999.996 msg/s`, QoS 0 & QoS 1), 0 drops/missing | [8,000/s archive](docs/benchmarks/2026-11-25-archive-8000-per-second.md) |
| **Compact Memory** | 512 MiB Linux container, 1,000 msg/s × 120 s (64 B, release core) | Peak receiver RSS **155.2 → 24.2 MiB** (`-84%`), 120,000 rows intact (idle Xvfb GUI ~`225 MiB` RSS) | [Compact memory](docs/benchmarks/2026-11-26-compact-memory.md) |
| **1M-Row Tree UI** | 1,000,000-row archive + live 8,000 msg/s traffic, Docker Linux Xvfb | Expand P95 **288.7 → 153.7 ms**, collapse P95 **312.6 → 121.1 ms** | [Million-message tree](docs/benchmarks/2026-11-25-million-message-topic-tree.md) |
| **Topic → Value Diff** | 24 topics × 240 archived UTF-8 messages (36 samples), Docker Linux Xvfb | Median **274.3 → 79.9 ms**, P95 **565.3 → 128.6 ms** | [Topic-value latency](docs/benchmarks/2026-11-25-topic-value-latency.md) |
| **Windows Desktop** | Native release build (local Mosquitto, 600 QoS 1 messages; warm startup) | Working set **115.8–117.6 MB** (`0.53` visible / `0.04` minimized cores); window ready **361 ms** median (`592 ms` w/ 100K archive) | [Local verification](docs/validation/local-verification-plan.md) |

---

## Workspace Architecture

| Crate / App | Responsibility |
| --- | --- |
| `apps/desktop` | Desktop binary entry point, CLI flags (`--data-dir`, `--smoke-test`, `--version`, `--help`), multi-window management, graceful shutdown flush |
| `crates/ui-gpui` | GPUI Kit interface, virtual topic tree, stacked inspector panels, charts, diff viewer, syntax coloring, settings drawer, AccessKit semantics |
| `crates/app-core` | Application facade (commands, queries, events), Tokio runtime owner, search, export, storage budget coordination, OS keyring integration |
| `crates/session-manager` | Per-profile broker session actors, bounded ingestion queues/byte permits, reconnect backoff, tracked publish receipts, subscription journal |
| `crates/mqtt-adapter` | Unified MQTT 3.1.1 (`rumqttc-v4-next`) and 5.0 (`rumqttc-next`) transport, TLS, WebSocket, proxy, and Will adapter |
| `crates/topic-engine` | Bounded topic trie, interned segment strings, MQTT wildcard matching (`+`, `#`, `$SYS`), visible-row indexing |
| `crates/message-store` | In-memory hot payload cache, byte/metadata limits, pending-archive tracking, eviction |
| `crates/archive-sqlite` | SQLite WAL + BLOB batch archive, schema v2 per-topic aggregates, paged history queries |
| `crates/decoder` | Bounded worker-pool decoder (`UTF-8`, `JSON` streaming via `serde-transcode`, `Hex`, `Base64`) and decompression (`Gzip`, `Zstd`, `LZ4`) |
| `crates/domain` | Protocol-neutral domain types, IDs, QoS, MQTT 5 properties, and errors (no GPUI or I/O dependencies) |

---

## Prerequisites

- **Rust `1.98.1`** (pinned in [`rust-toolchain.toml`](rust-toolchain.toml) with `rustfmt` and `clippy`).
- **Windows:** Visual Studio 2022 C++ Build Tools, Windows SDK, and CMake.
- **macOS:** Xcode Command Line Tools.
- **Linux:** GPUI X11/Wayland, font, Vulkan/OpenGL, and D-Bus development libraries (see [`.github/workflows/ci.yml`](.github/workflows/ci.yml) for the Ubuntu 24.04 package list).

---

## Quick Start & Development

Run in a graphical desktop session. Dependency versions are pinned via [`Cargo.lock`](Cargo.lock).

```bash
# Run the desktop application
cargo run --locked -p mqtt-explorer-rust

# Run with an isolated configuration and history directory
cargo run --locked -p mqtt-explorer-rust -- --data-dir ./local-data/dev

# Run a short native startup & exit smoke check
cargo run --locked -p mqtt-explorer-rust -- --smoke-test --data-dir ./local-data/smoke
```

### Verification Commands

The default Cargo workspace member is `app-core` only; always pass `--workspace` when checking or testing the full repository:

```bash
cargo fmt --all -- --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

### Notes on Builds, Icons, and Local Fixtures

- **Windows console vs. GUI subsystem:** Standard Windows release builds launch without a terminal console. Development builds keep the console, and `cargo run --locked -p mqtt-explorer-rust --release --features console` keeps terminal diagnostics in an optimized build. See the [Windows packaging guide](packaging/windows/README.md) to build a local portable ZIP archive.
- **Windows application icon:** Builds embed the checked-in `apps/desktop/resources/app.ico`. Release packaging checks the portable executable and installer against the same source file.
- **Local MQTT test fixture:** The [controlled MQTT fixture](scripts/mqtt-fixture/README.md) spins up a loopback-only Mosquitto container with TCP, mutual TLS, WebSocket, WSS, and HTTP `CONNECT` proxy endpoints. Keep generated test keys in local ignored directories outside version control.
- **Storage & privacy notes:** Local message history, Will text, configuration, and exports are stored unencrypted on disk; broker passwords use the OS credential vault (native keychain behavior still requires full cross-platform validation). Inspect archive size in Stats and use the history-clearing actions in Settings when needed. Configured hot budgets do not cap total process RSS. See [application core](docs/core/app-core.md) and [configuration](docs/core/config.md).

---

## Documentation & Validation

- [Desktop User Guide](docs/UI.md) — detailed UI controls, shortcuts, decompression, charts, and exports
- [Specification](docs/SPEC.md) & [Phased Tasks](docs/TASKS.md) — target architecture and acceptance gates
- [Architecture Decision Records](docs/ADR/) — key design choices and trade-offs
- [Validation Status](docs/VALIDATION.md) & [Local Verification Plan](docs/validation/local-verification-plan.md) — observed test results (Windows, Docker Linux Xvfb, EMQX 6.2.0, Mosquitto 2.0.22, ActiveMQ Classic 6.1.7) and remaining open gates (macOS, physical Linux GPU/Wayland, native file picker / screen-reader checks, 24-hour endurance)
- [Reference Layout & Differences](docs/design/reference-layout.md) — comparison with classic MQTT Explorer
- [Core Module Notes](docs/core/app-core.md) & [Benchmarks](docs/benchmarks/README.md) — subsystem contracts and benchmark observations

---

## Licensing

This repository is an independent implementation and does not reuse source code from the original [MQTT Explorer](https://github.com/thomasnordquist/MQTT-Explorer). The [application icon notice](apps/desktop/resources/ICON-NOTICE.txt) identifies the original, unmodified image from the classic v0.3.5 Windows release. The [license investigation](docs/spikes/license.md) covers separate, conflicting license statements on the upstream `master` branch.

This project's original implementation is licensed under **[CC BY-ND 4.0](LICENSE)** (also declared in [`Cargo.toml`](Cargo.toml)). Third-party crates in [`Cargo.toml`](Cargo.toml) and [`Cargo.lock`](Cargo.lock) retain their respective licenses; see [third-party license notices](packaging/licenses/README.md) for distribution details.

# MQTT Explorer Next

A native desktop MQTT explorer for Windows, macOS and Linux, built in Rust. This repository is an independent implementation; no source code or artwork from the original MQTT Explorer is included.

**Development status: functional alpha.** The desktop connects to brokers through the application core, browses topics and message history, inspects payloads and properties, publishes UTF-8, Hex or Base64 input, configures text Last Wills and exports history. The implementation and its platform validation are incomplete; it has not met the full v1 acceptance gates. See the [desktop guide](docs/UI.md) and [validation status](docs/VALIDATION.md) for capabilities, evidence and known limits.

On 2026-11-16, the Windows workspace passed 65 tests and Clippy on the feature snapshot. Formatting and native startup checks, a Windows release build and Linux checks, linking and headless startup passed on earlier snapshots. An experimental [Windows portable archive](dist/mqtt-explorer-next-0.1.0-windows-portable.zip) was assembled for local evaluation; it predates Will, publish properties and binary input support. An updated release build and archive, installer and upgrade tests, and full platform acceptance remain open.

## Screenshots

[![Topic tree, pinned sensor charts, and a color-coded diff of a Gzip-compressed JSON payload](docs/design/images/readme-workspace.png)](docs/design/images/readme-workspace.png)

| Connection setup | Message history |
| :---: | :---: |
| <a href="docs/design/images/readme-connection.png"><img src="docs/design/images/readme-connection.png" width="360" alt="Broker profile editor with protocol, TLS, and authentication settings"></a> | <a href="docs/design/images/readme-history.png"><img src="docs/design/images/readme-history.png" width="260" alt="Decoded message history with an older message selected and CSV and JSONL export buttons"></a> |

Captured in the desktop app with sample telemetry. Select any screenshot to view it at full size.

## Prerequisites

- Rust 1.98.1, pinned in `rust-toolchain.toml`.
- Windows: Visual Studio 2022 C++ Build Tools, Windows SDK and CMake.
- macOS: Xcode command-line tools.
- Linux: GPUI's X11/Wayland, graphics and font development libraries (see the CI workflow).

## Development

Run in a graphical desktop session. The optional data directory keeps configuration and local history in the supplied location:

```text
cargo run -p desktop
cargo run -p desktop -- --data-dir PATH
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Dependency versions are pinned through `Cargo.lock`. History is stored locally in plaintext. Credentials use the operating system credential service; native keychain behavior still needs platform validation. Archive quota is a soft physical-disk target, and the configured memory budgets do not limit total process RSS. See [application core](docs/core/app-core.md) and [configuration](docs/core/config.md) for details.

On Windows, standard release builds launch without a console. Development builds keep the console, and `cargo run --locked -p desktop --release --features console` keeps it in an optimized build for troubleshooting. See the [Windows packaging guide](packaging/windows/README.md) for release verification.

To customize the executable and window icon for a local Windows build, place an authorized `.ico` at `apps/desktop/resources/app.ico` before building. This file is ignored by Git. Without it the build uses the Windows default icon. The Windows SDK resource compiler embeds the file; `embed-resource`, already pinned for GPUI, runs it during the build. No runtime files or dependencies are added.

The [controlled MQTT fixture](scripts/mqtt-fixture/README.md) provides local broker and proxy endpoints for opt-in transport and application-core probes. See the [MQTT spike report](docs/spikes/mqtt.md) and [session notes](docs/core/sessions.md) for commands, observed results and limitations. Keep generated private keys in local data, outside version control.

## Project documentation

Start with the [desktop guide](docs/UI.md), [validation status](docs/VALIDATION.md), [specification](docs/SPEC.md), [phased tasks](docs/TASKS.md) and [architecture decisions](docs/ADR/). The specification is the target architecture; the validation and implementation notes describe the current state. Technical reports live under [spikes](docs/spikes/); measured benchmark reports live under [benchmarks](docs/benchmarks/). Measurements are observations on the recorded machine, not product performance guarantees.

The original Chinese source specification is retained as design input. New project documentation, source comments and application text use English.

## Licensing

The original project's conflicting license declarations remain unresolved pending maintainer or legal clarification. This project does not reuse its code, images or branding. A license for this project's original implementation has not yet been selected; do not assume a license grant from the repository name or redistribute the experimental archive. Third-party dependencies retain their respective licenses.

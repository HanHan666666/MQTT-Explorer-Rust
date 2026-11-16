# MQTT Explorer Next

A native desktop MQTT explorer for Windows, macOS and Linux, built in Rust. This repository is an independent implementation; no source code or artwork from the original MQTT Explorer is included.

**Development status: Phase 0 technical validation.** The full application is being developed in stages. The desktop currently exercises native windowing and virtualized sample data; the protocol and storage probes validate the dependencies before production features are built. Generated data must not be mistaken for a live broker connection.

## Prerequisites

- Rust 1.98.1, pinned in `rust-toolchain.toml`.
- Windows: Visual Studio 2022 C++ Build Tools, Windows SDK and CMake.
- macOS: Xcode command-line tools.
- Linux: GPUI's X11/Wayland, graphics and font development libraries (see the CI workflow).

## Development

```text
cargo run -p desktop
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Dependency versions are pinned through `Cargo.lock`. The initial dependency candidates are GPUI Kit 0.10.0 (GPUI pre-release snapshot 0.3.12), rumqttc-next and rumqttc-v4-next 0.34.0, and rusqlite 0.43.0 with bundled SQLite. Their platform and behavior checks are tracked in the architecture decision records.

The [controlled MQTT fixture](scripts/mqtt-fixture/README.md) provides local broker and proxy endpoints for the opt-in transport probe. For example, with the fixture running and its generated certificates copied into `local-data/mqtt-fixture`, run:

```text
cargo run -p mqtt-adapter --example transport_probe -- 5 tcp localhost 28883 - - - - - -
cargo run -p mqtt-adapter --example transport_probe -- 311 tls localhost 28884 local-data/mqtt-fixture/ca.crt local-data/mqtt-fixture/client.crt local-data/mqtt-fixture/client.key - - -
cargo run -p mqtt-adapter --example transport_probe -- 5 tcp localhost 28883 - - - localhost 28888 proxy-http
```

The arguments are protocol, transport, broker host and port, CA path, client certificate path, private key path, proxy host and port, and proxy kind. Use `-` for each unused field. TLS certificate verification uses the broker host, which must match the certificate. The probe sends a few fixed sample messages on a unique topic and attempts to clear its retained message; see the [MQTT spike report](docs/spikes/mqtt.md) for observed results and limitations. Keep generated private keys in local data, outside version control.

## Project documentation

Start with [the specification](docs/SPEC.md), [phased tasks](docs/TASKS.md) and [architecture decisions](docs/ADR/). Technical validation reports live under `docs/spikes/`; measured benchmark reports live under `docs/benchmarks/`. Measurements are observations on the recorded machine, not product performance guarantees.

The original source specification is retained as the design input. All new project documentation, source comments and application text use English.

## Licensing

The original project's conflicting license declarations are under review. This project does not reuse its code, images or branding. A license for this project's original implementation has not yet been selected; do not assume a license grant from the repository name. Third-party dependencies retain their respective licenses.

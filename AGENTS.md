# MQTT Explorer Rust: repository instructions

These instructions apply to the whole Rust workspace. Start with the [development setup](README.md) and [documentation map](docs/README.md). Use [SPEC](docs/SPEC.md) for product contracts and [VALIDATION](docs/VALIDATION.md) for what has actually been demonstrated. A proposed ADR is not an accepted guarantee. Keep repository documentation in English.

## Working agreements

- Fix one observable problem at a time. For a bug, add a test that fails on the old behavior when practical. Avoid unrelated renames, formatting churn, and abstractions with no concrete caller.
- After verifying a completed change, make a focused local Git commit before moving on or handing off. Keep unrelated work out of the commit.
- Keep changes with their owner: `apps/desktop` handles process and window lifetime; `ui-gpui` presents state; `app-core` coordinates storage and sessions. Keep SQL in the persistence layer, wire-version differences in `mqtt-adapter`, and connection state transitions in `session-manager`. Keep `domain` independent of GPUI and I/O.
- Before adding a feature, identify its owning module using the [source map](docs/source-map.md). Extend that module or create a focused one if no existing module owns the behavior. Keep feature logic out of `lib.rs` and `worker.rs`; limit changes there to public interfaces, shared state, and wiring. Update the source map when ownership changes.
- Preserve public APIs, stored profiles and history, MQTT behavior, and user interactions unless the task explicitly changes them. Before making a breaking change, describe who is affected and agree on a migration or compatibility plan. For a new production dependency or an upgrade to GPUI, explain why the existing code and pinned dependencies are insufficient.
- Use the toolchain in `rust-toolchain.toml` and APIs from the versions in `Cargo.lock`. Prefer a borrowed slice or shared `Bytes` over copying payloads on hot paths; keep a clone when it makes ownership clearer and its cost is small. Do not introduce first-party `unsafe` code.

## Code Review Rules

- **Storage:** Flag a success response or cache update that precedes the database commit. For changes to deletion, retention, or migration, test a write refusal and reopen a real temporary database. Check the affected profile, its payload bytes, and an unrelated profile. A successful reopen after normal shutdown is not evidence of power-loss durability.
- **MQTT:** Queue admission is not broker acknowledgement; acknowledging receipt is not archive durability. Report the event actually observed. Keep queues and payload bytes bounded, and make drops, rejections, and reconnects observable rather than silently treating them as success.
- **GPUI:** Do not read files, query SQLite, or decode large payloads in `Render` or on the UI executor. Use the existing worker or background executor, then apply results only if the entity and selection are still current. Render the visible rows or samples, not a clone of the full history on every repaint.
- **Rust errors:** Return actionable errors for invalid input, I/O failure, and capacity limits; do not use `unwrap`, `expect`, or an empty fallback for these paths. An `expect` for an internal invariant should say why it holds. Ignoring a reply to a dropped receiver can be correct; ignoring a failed write or broker rejection is not. Never log credentials, private keys, or raw message payloads for diagnostics.
- **Evidence:** Do not silence a lint, weaken an assertion, or increase a timeout just to get green CI. Test the behavior at the layer that owns it. For a performance claim, give the workload and comparable before/after measurements; a startup smoke test proves neither responsiveness nor throughput.

## Verification

Start with the affected crate (for example, `cargo test --locked -p session-manager`). For Rust changes, run the following from the repository root before handoff. Plain `cargo test` is not sufficient: the default workspace member is only `app-core`.

```sh
cargo fmt --all -- --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

For desktop lifecycle or GPUI changes, also run `cargo run --locked -p mqtt-explorer-rust -- --smoke-test --data-dir <fresh-temp-dir>`, substituting a disposable directory. Exercise the changed interaction separately. See the [CI workflow](.github/workflows/ci.yml) for native dependencies and the Linux Xvfb invocation. Never test deletion, retention, or publishing against a user's real data or broker.

For documentation-only edits, verify referenced paths and commands instead of rebuilding Rust. In the handoff, list what ran, on which platform, and what was skipped or blocked. Do not report an untested platform as passing.

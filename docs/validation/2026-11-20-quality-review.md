# Workspace quality review — 2026-11-20

Baseline: `92d75a3`, Rust 1.98.1, ten workspace members. The findings below concern the source tree, not the previously distributed alpha ZIPs.

## Scope and findings

The desktop owns window and app lifetime. `ui-gpui` owns selection, viewport and task generations; `app-core` serializes configuration and archive I/O on its blocking worker. `session-manager` separates MQTT polling from command admission; `mqtt-adapter` maps both wire versions to domain types. The topic trie, hot store and decoder already have bounded operations and independent tests. Keep these boundaries. In particular, a failed update of a dropped weak UI entity is not the same as an ignored storage or broker error.

The manifests and lockfile pin `gpui-kit` 0.10.0 over `gpui-pre` 0.3.12, the MQTT clients at 0.34.0 and `rusqlite` at 0.43.0. The locked GPUI source documents that `Context::spawn_in` polls on the main thread with a weak entity and that `uniform_list` lazily renders the visible subset. The existing tree/history viewport design uses these facilities; replacing it or the state model was not warranted. Virtualization does not eliminate other work performed on every render.

| Priority | Location | Finding, action and compatibility |
| --- | --- | --- |
| P0, fixed | `crates/app-core/src/worker.rs`, `Request::Delete`; `config.rs`, `delete_profile` | The history commit preceded the config delete. A config write refusal left the profile present but its archived payload gone after reopen. Use one transaction over the attached databases and do not clear in-memory history until commit. Successful deletion, file layout and schema versions stay the same. The UI confirmation now names the data removed. |
| P1, fixed | `crates/session-manager/src/lib.rs`, `drive` / `run` | Negative SUBACKs were forwarded with an unchecked `try_send` on a bounded control queue; negative MQTT 5 UNSUBACKs fell through entirely. Count both at the point the poller observes them. Rejections no longer compete with connection notifications. Only diagnostics change; request admission is still not broker acknowledgement. |
| P1, open | `apps/desktop/src/main.rs`, `on_app_quit`; `crates/app-core/src/worker.rs`, `shutdown` / `flush_bounded` | The locked GPUI `app.rs` sets `SHUTDOWN_TIMEOUT` to 200 ms; core allows five seconds between SQLite operations and a single operation may take longer. Ordinary smoke tests do not prove that slow shutdown persists pending messages. First exercise a delayed commit during real window close and reopen; then design a close-before-quit handshake with an explicit timeout/error UX. Blocking the UI indefinitely or silently changing close semantics is not a safe substitute. |
| P2, fixed | `crates/ui-gpui/src/sidebar_ui.rs`, `inline_chart`; `chart_workspace.rs`, `ChartCard::render`; `chart_ui.rs`, `render_chart` | Rendering cloned up to 500 points and their parsed-value cache per chart; the inline chart then copied the selected range again. Hover also normalized points a second time. Borrow the chronological slice, share the nearest-index rule with keyboard navigation and build cubic controls only for curve mode. No chart settings, time boundaries, tie-breaking or summary semantics change. No frame-rate gain is claimed. |
| P2, fixed | `crates/app-core/src/worker.rs`, `Worker::open` / `Request::SetSettings` | Two copies of storage-budget conversions and batch limits could make reconfiguration behave differently from restart. Both now construct the store with `Worker::hot_store`. No budget or batching value changed. |
| P3, fixed | `docs/core/app-core.md`, settings; `docs/core/archive.md`, schema | The notes implied visual changes stop sessions and described v1 as the current archive. Align the notes with the visual-only settings branch and v2 migration. Documentation only. |
| P3, open | Root `Cargo.toml`, `[workspace.lints.rust]`; member manifests | The root forbids unsafe code, but only `domain` and `session-manager` opt into workspace lints. No first-party unsafe block was found in this scan. Consider opting in the remaining crates in a separate build-policy change checked on all native targets; this is not a runtime defect. |

## Implementation and verification order

1. Establish the format, build, test and strict lint baseline. Keep existing green tests intact; introduce failure cases before changing deletion or MQTT handling.
2. **Deletion:** `crates/app-core/src/{config,worker}.rs` and `tests/topic_recovery.rs`. Inject a refusing trigger into each database in turn, delete through the facade, close, reopen, and check both the profile and byte-exact payload. Before the change the config-refusal case failed with `payload lost after config.sqlite refused deletion`; after the change both cases pass. Existing tests also cover successful deletion, saved charts, unrelated profiles and stale writes. `crates/ui-gpui/src/lib.rs` changes only the confirmation description.
3. **Session telemetry:** `crates/session-manager/src/lib.rs` and `tests/session.rs`. A loopback MQTT 5 peer returns one success and two subscription refusals in one write, then refuses an unsubscribe. The test timed out before the change; afterwards it observed exactly two, then three errors and a graceful disconnect. All seven session integration tests passed.
4. **Chart presentation:** `crates/ui-gpui/src/{chart_data,chart_ui,chart_workspace,sidebar_ui}.rs`. Keep the parsing cache with the loader rather than copying it into the renderer. Check inclusive time cutoffs with duplicate timestamps, all/empty ranges, skipped/truncated metadata, nearest-point ties, existing interpolation and latest-500 history behavior. All eight chart-filtered tests passed.
5. Consolidate hot-store construction, correct the two core notes, and rerun the workspace gates. No dependency, lockfile, public Rust signature, broker packet format or database migration changed. No release binary or ZIP was replaced.

## Results

| Command | Windows | Linux container |
| --- | --- | --- |
| `cargo fmt --all -- --check` | Pass | Pass |
| `cargo check --locked --workspace` | Pass | Pass |
| `cargo test --locked --workspace` | 120 passed, 0 failed | 120 passed, 0 failed |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | Pass | Pass |
| Native debug desktop, `--smoke-test --data-dir <fresh directory>` | Exit 0 | Exit 0 under Xvfb/D-Bus |

On Windows the first baseline build, tests and lint were blocked before compiling the project: `generic-array`'s build script could not start (OS error 5). The existing documented workaround, `CARGO_PROFILE_DEV_BUILD_OVERRIDE_DEBUG=line-tables-only` and `CARGO_PROFILE_TEST_BUILD_OVERRIDE_DEBUG=line-tables-only`, passed the baseline and final gates without changing source or downgrading lints. Incremental-cache and MSVC linker diagnostics remained. The Windows smoke logged unavailable DXGI debugging and cursor access; the Linux smoke logged missing desktop services/fonts. Neither is an interactive or accessibility acceptance test. The Linux container used a read-only bind of the same workspace and its own build directory.

## Limits and next steps

- The attached transaction covers statement refusals, not cross-file power-loss atomicity with a WAL archive. The pre-delete session stop and flush remain outside that transaction. Do not promise that failure keeps a session connected or reverses prior quota maintenance. A stronger recovery guarantee needs a crash-injection test and a storage-design decision, not a schema change slipped into this patch.
- Prioritize the slow-close/reopen test above before asserting desktop durability. Exercise both user close and application quit, and distinguish worker failure from the GPUI quit deadline.
- The chart change removes specific copies by construction. To quantify its effect, profile hover and refresh with several full 500-point cards. No sustained load, 24-hour soak, physical GPU/Wayland, screen-reader or macOS run was performed for this review. Use the existing three-OS CI matrix and validation checklist rather than adding another parallel pipeline.

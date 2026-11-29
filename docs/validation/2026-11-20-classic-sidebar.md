# Classic detail sidebar validation

Source: `4caf4e2`. The native desktop follows the classic reference's stacked Topic, Value, Publish, and Stats layout. The sidebar scrolls independently of the topic tree.

## Automated checks

Windows and Linux each passed 117 workspace tests and strict all-target Clippy. `cargo fmt --all -- --check` and `git diff --check` passed. Regressions cover comparison direction and empty payloads, breadcrumb resolution for leading empty MQTT levels, statistics outside the tree window, and ordered, bounded history previews for archived payloads.

```text
cargo test --locked --offline --workspace -j 4
cargo clippy --locked --offline --workspace --all-targets -j 4 -- -D warnings
cargo build --locked --offline --release -p desktop -j 4
```

The Windows release and Linux debug desktop both started and exited successfully with `--smoke-test` and separate data directories. Windows used process-local build overrides (`CARGO_PROFILE_DEV_BUILD_OVERRIDE_DEBUG`, `CARGO_PROFILE_TEST_BUILD_OVERRIDE_DEBUG`, and `CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG` set to `line-tables-only` for the relevant commands) after an existing build executable could not be accessed. The Windows smoke check reported cursor-position access denied. Linux used Xvfb and software OpenGL, with no desktop portal or screen reader attached.

## Interactive checks

| Area | Observed behavior |
| --- | --- |
| Topic and Stats | Clicking `lab` in a selected topic's breadcrumb while search showed only `lab/sensor/readings` selected the hidden parent. Dragging the sidebar thumb reached Stats, which showed zero direct messages, five topics with values, and ten messages in the subtree of that fixture. |
| Value and History | The JSON comparison showed older values as removed and newer values as added. Switching to the plain view kept the selected payload and its JSON colors. The format menu switched to Hex. A one-message history showed its full row without an internal scrollbar. |
| Older messages | A 206-message fixture initially showed the latest 200. Load older retrieved the final six. The history thumb and End reached sample 0, and the comparison showed sample 0 against sample 205. Resume returned the list to sample 205 and cleared the pause announcement. |
| Publish | In a narrow pane, controls wrapped without overlap. Ctrl+Shift+P opened the folded card and focused its editor. Ctrl+Enter published retained JSON to loopback Mosquitto; a fresh subscriber received it. The Value badge prompted for confirmation, and the clear produced a zero-byte history record and kept the previous record. A fresh subscriber no longer received a retained value. |
| Themes | The stacked layout and history rows were inspected in light and dark themes. |

[Classic stacked layout](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/classic-sidebar.png) and [paginated History with a comparison](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/sidebar-history-diff.png) show the running GPUI desktop. The interaction checks do not establish screen-reader behavior, high-DPI coverage, a complete platform input matrix, or pixel-for-pixel Material parity.

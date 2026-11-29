# Structured payloads, charts and keyboard menus

Source: `7aeab90`. This iteration independently implements interactions inspected in the upstream ZIP while retaining the user-requested stacked detail panels. It does not establish pixel-perfect equivalence.

Local evaluation artifact: Windows fidelity alpha, 13,285,015 bytes, SHA-256 `87A08E33D6778D42BFD36B428CDFEF7C17A11257F57AEFCA0D609F0C3785FA7C`. The ZIP contains the release executable and English README/user guide.

## Automated verification

Windows and Linux each passed 111 workspace tests, `cargo fmt --all -- --check` and strict all-target Clippy. The relevant commands were:

```text
cargo test --locked --offline --workspace -j 4
cargo clippy --locked --offline --workspace --all-targets -j 4 -- -D warnings
cargo build --locked --offline --release -p desktop -j 4
```

Windows used per-process build-override debug information settings recorded in the main validation page to avoid an inaccessible cached build executable. Linux used the existing Bookworm container, a separate target directory and a debug desktop build. Both platforms passed `desktop --smoke-test --data-dir PATH` with isolated data. The Windows smoke emitted existing cursor-position access-denied diagnostics. Linux required software OpenGL because this container's Vulkan presentation remains black.

New tests cover JSON/XML coloring with Unicode and malformed drafts, a 256 KiB coloring ceiling, chart scalar conversion, escaped paths and arrays, finite numeric normalization, monotone curve controls, latest-500 history pagination and cache invalidation, field discovery limits, persisted chart definitions, profile deletion and stale settings saves. Preference writes are serialized and coalesce later desired changes; a failed final save restores the last committed chart definitions.

## Interactive verification

An actual 1280 × 800 Linux Xvfb/Openbox session used the GPUI OpenGL renderer and disposable SQLite data. Interactions were sent to the rendered desktop; captures are not mockups.

| Area | Observed behavior |
| --- | --- |
| Payload editors | JSON keys, strings, numbers and booleans colored; XML tags, attributes and text displayed with coloring. Dark theme preserved readable colors. |
| Edit menu | Alt+E opened Edit. Select All selected composer text; replacement text appeared in that composer. Undo/redo were exercised during the earlier editor check. |
| Menu navigation | F10 worked immediately after startup after adding root focus. Right arrow switched Application to Edit. Escape dismissed the popup. |
| Zoom | 50%, 110% and 200% changed typography and fixed control dimensions; Ctrl+0 restored default size. At 200%, the dense toolbar could exceed available width. |
| Saved charts | A scalar temperature chart and JSON `sample` chart loaded archived history and survived normal exit/restart. |
| Live data | Local Mosquitto delivered a new temperature value; tree and chart advanced from 60 to 61 messages/points. With that card paused, another message advanced the tree to 62 while the chart remained at 61. Restart loaded 62. |
| Chart controls | Blue color, Big width, move-up, independent pause and horizontal panel resizing changed the rendered view. The Plot dropdown discovered `sample: 2`. |
| Connection editor | A saved local profile connected through the modal. An additional `#` filter was staged, saved by Connect and received local fixture messages. |

Captured evidence: [charts and JSON in dark mode](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/charts-and-json-dark.png), [restored charts](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/saved-charts-restored.png), [Edit menu](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/edit-menu.png).

## Limits

Highlighting supports JSON/XML within 256 KiB and leaves larger input uncolored. Charts inspect the latest 500 messages, skip payloads over 4 KiB and refresh visible saved cards approximately every two seconds. There are at most 64 definitions and 12 displayed cards for the active connection. Definitions persist; pause/reset state and pane sizes do not. Native Dev Tools shows service diagnostics rather than a browser DOM inspector. Automatic field discovery is limited to complete Text/JSON previews of payloads up to 4 KiB.

Physical Windows interaction remains affected by the current desktop access restriction; macOS, physical Linux X11/Wayland, IME, native file selection and complete accessibility checks remain open. The portable artifact is an alpha for local evaluation. Full v1 endurance, fault recovery, installer and licensing gates remain recorded in the main task list.

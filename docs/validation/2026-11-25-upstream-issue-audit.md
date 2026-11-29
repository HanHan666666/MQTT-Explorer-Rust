# Classic MQTT Explorer issue audit

This is the original baseline audit. See the [regression follow-up](2026-11-25-upstream-regression-followup.md) for subsequent fixes and fresh test results. Its table counts describe the original review, not the current matrix.

The workspace at this audit’s baseline did not pass the upstream defect gate. Two reported symptoms were reproduced with new tests, and a normal desktop close lost pending history when a separate connection held the database write lock. The baseline workspace tests pass; they do not include these cases.

## Scope

The review uses the supplied `MQTT_Explorer_GitHub_Issues_Analysis.xlsx` dated 2026-11-25 (SHA-256 `468E21B0FE59FD740A49D8C0537B0A16F54AB5E8C1114A4C6C9664A3DCB29000`). Its 568 unique IDs match the original GitHub issue pages: 349 were open and 219 closed in the workbook snapshot. The workbook flags 95 as defect reports, but that label is not exhaustive. For example, the saved-credential and search reports also describe product behavior that needs attention. This audit uses the issue titles and available bodies (535 nonempty), with selected comments checked where they clarified the report. It does not include all comments, screenshot-only details or attachments. Pull requests and issues outside the supplied snapshot are out of scope.

The subject is the Rust 1.98.1 working tree based on `6f3118c`, including pre-existing uncommitted changes. Production code and the original workbook were not changed. Audit-only tests ran in an isolated source copy in Docker Linux, with disposable databases and loopback connections. No public broker or real credential store was used for the new tests.

## Confirmed defects and release checks

| Case | Observed behavior in the Rust client | Required regression |
| --- | --- | --- |
| [#229: Remove saved broker credentials](https://github.com/thomasnordquist/MQTT-Explorer/issues/229) | Seeded a temporary profile with a username and a dummy password reference. Saving an edit with both fields unset succeeded. The username was removed, but SQLite still contained the old password reference after shutdown and reopening. The [editor](../../crates/ui-gpui/src/lib.rs) passes the previous reference, and the [core save handler](../../crates/app-core/src/worker.rs) also restores it if the edit omits it. A stale reference prevents anonymous connection: an unavailable secret fails in the core; a present secret with no username is refused by the session layer. | Preserve a blank password on unrelated edits. Provide a clear way to remove both credentials from the same profile. After saving and restarting, verify an actual CONNECT has neither credential flag; verify unrelated profiles are unchanged. |
| [#705: Value preview drops duplicate JSON keys](https://github.com/thomasnordquist/MQTT-Explorer/issues/705) | The [Value Diff](../../crates/ui-gpui/src/value_diff.rs) compared `{"x":1,"x":2}` with `{"x":3,"x":2}` and returned `Equal`. The UI builds JSON maps to format the diff and discover chart fields, which discards earlier occurrences. The [decoder](../../crates/decoder/src/lib.rs) uses streaming formatting and the archive preserves original bytes. | Show both occurrences in Value and detect the changed first occurrence in Diff. Do not add an ambiguous chart pin for a key that occurs more than once in its object. Verify nested duplicate keys and ordinary chartable JSON. |
| Desktop close with a pending archive; related to [#8: exit errors](https://github.com/thomasnordquist/MQTT-Explorer/issues/8) and the missing-history reports | Current Linux desktop: 32 of 32 acknowledged messages survived a normal close with a writable archive, but 0 of 32 survived when a separate connection held the write lock through close. Both processes exited with code 0. The [desktop](../../apps/desktop/src/main.rs) starts flushing in a GPUI quit observer with a 200 ms deadline. This is a different failure from the upstream Electron IPC error. The [million-message desktop benchmark](../benchmarks/2026-11-25-million-message-topic-tree.md) also found a missing tail after close. The later [8,000/s test](../benchmarks/2026-11-25-archive-8000-per-second.md) used an explicit `flush()`. | Exercise both last-window close and Application → Quit with a backlog and delayed writes. Reopen and check exact sequences and payloads. If saving cannot finish, present a clear outcome before closing. |

Two source-review items also need attention. Clearing Search resets the tree scroll handle and reloads from row zero ([#676](https://github.com/thomasnordquist/MQTT-Explorer/issues/676)); the handler does not explicitly clear the selected topic in the detail pane. Add a desktop test for clearing Search after selecting a deep result. About currently matches version 0.1.0, but it uses a literal version string ([#869](https://github.com/thomasnordquist/MQTT-Explorer/issues/869)); derive it from package metadata and check a bumped build.

## Evidence gathered in this audit

| Check | Result and boundary |
| --- | --- |
| Baseline workspace | Windows and Docker Linux each passed formatting, locked workspace check, all 162 existing tests and strict all-target Clippy. The fresh-data debug desktop smoke exited successfully on both. Linux used Xvfb with software OpenGL. Windows logged an unavailable DXGI debug interface; container font and desktop-service diagnostics remain. Startup does not test native interaction. |
| Desktop close under write contention | On Xvfb/Openbox, a loopback MQTT 3.1.1 peer delivered 32 distinct QoS 1 messages and received a PUBACK for each. An independent SQLite connection confirmed that no rows had committed yet. The window received the normal X11 `WM_DELETE_WINDOW` request. A writable run exited in 33 ms and all 32 payloads matched after reopen. With `BEGIN IMMEDIATE` held on the archive until the process exited, the process exited in 266 ms and no rows remained. These are single runs; they show an acknowledgement can precede durable storage and an ordinary close can lose the pending tail. Application → Quit was not exercised in this probe. |
| [#724](https://github.com/thomasnordquist/MQTT-Explorer/issues/724), [#894](https://github.com/thomasnordquist/MQTT-Explorer/issues/894): trailing data in large JSON | A temporary SQLite archive held three synthetic JSON messages with text bodies of 30,000, 65,591 and 1,048,676 bytes, each followed by a checksum field. Core Value loading returned the first two messages byte for byte, marked the third preview truncated, and exported all three original messages in full to JSONL. This check bypasses the native save dialog. The existing archive tests and [transport probe](../spikes/mqtt.md) separately cover byte-exact 16 MiB storage and MQTT transfer. |
| [#193](https://github.com/thomasnordquist/MQTT-Explorer/issues/193), [#1097](https://github.com/thomasnordquist/MQTT-Explorer/issues/1097): IPv6 and keep-alive | For each of MQTT 3.1.1 and 5.0, a disposable TCP peer on `::1` saw an anonymous CONNECT with a one-second keep-alive, three PINGREQ/PINGRESP cycles, and a graceful DISCONNECT. This checks the idle session path. It does not cover DNS fallback, NAT, load, or sleep and resume. The #1097 reporter also describes a router hairpin problem. |
| Retained and local history clear | Earlier [wire and desktop validation](2026-11-24-retained-clear-feedback.md) checked exact-topic broker clear, acknowledgement/refusal and fresh-subscription replay. Local history clear is separate and sends no MQTT publish. The Rust client displays the received retain flag; an existing subscription can receive a live publication with that flag clear under the protocol. This is not evidence that the broker forgot a retained value. |
| Connection dialog, TLS and charts | See the [connection dialog validation](2026-11-23-connection-dialog.md) and [chart interaction validation](2026-11-20-chart-fidelity.md) for specific earlier fixtures. Direct TLS/WSS and test CA/client identity passed; HTTPS CONNECT plus WSS, native credential changes, display scaling extremes and the full physical desktop matrix remain open. |

## How to use the issue matrix

The [568-row matrix](2026-11-25-upstream-issue-matrix.md) tracks one disposition per workbook ID. **Tested case** means the cited behavior was covered in a stated fixture or test, not that all environments or related issues passed. **Partial** means only part of the reported workflow was checked or supported. A **Source finding** records a code observation that is not an interaction test. **Different behavior**, **Feature gap** and **Out of scope** describe product differences deliberately kept separate from pass/fail. **Platform pending**, **Needs reproduction**, **Scope review** and **Triage pending** are open evidence items.

| Disposition | Count |
| --- | ---: |
| Reproduced | 2 |
| Source finding | 4 |
| Tested case | 73 |
| Partial | 140 |
| Different behavior | 28 |
| Feature gap | 78 |
| Out of scope | 118 |
| Platform pending | 51 |
| Needs reproduction | 56 |
| Scope review | 10 |
| Triage pending | 8 |
| **Total** | **568** |

Keep the core classic workflows compact and predictable. Treat capabilities such as Sparkplug B, recursive broker-retained deletion and profile import as parity decisions. The Rust client cannot inherit Sparkplug B's automatic misclassification because it has no Sparkplug B decoder; it also cannot display that format natively. Recursive broker deletion and local archive clearing need separate controls, with the effects explicit before any publish. Do not count omitted workflows as successful regressions.

Close the desktop exit, credential and duplicate-key cases first. Then test the common desktop pain points together: Publish after long one-line input, chart tooltips and axis labels at narrow widths, save-dialog export, copy from Value and Diff, search anchors and repeated broker switching. Add a broker matrix for IPv6/DNS, TLS roots and client certificates, HTTP/HTTPS proxies, session expiry, and automatic subscription after reconnect. Finally test Windows at high DPI, native macOS on supported signed builds, and physical Linux X11/Wayland, including suspend/resume and background CPU. A release should require reproducible evidence for each applicable blocker and an explicit disposition for unsupported features and channels.

# Complete review of the classic MQTT Explorer issue inventory

All 568 workbook entries have a disposition in the [issue matrix](2026-11-25-upstream-issue-matrix.md). The November 25 pass reviewed the 188 entries previously labeled for more evidence or scope work, using captured issue descriptions, source and prior tests. The [local Windows and Docker verification](local-verification-plan.md) then moved seven entries to **Tested case** and one to **Fixed**. The remaining external entries include partly tested, deferred and excluded environments; the count is not the number of known Next bugs.

| Disposition | November 25 review | After local verification |
| --- | ---: | ---: |
| Fixed | 16 | 17 |
| Tested case | 116 | 123 |
| Source finding | 35 | 35 |
| External verification | 116 | 108 |
| Feature gap | 104 | 104 |
| Different behavior | 47 | 47 |
| Out of scope | 134 | 134 |
| Total | 568 | 568 |

## Persistent subscriptions and chart parsing

- **#228, MQTT 3.1.1:** a reopened profile reconciles previously recorded subscriptions with saved edits. The loopback test established the old filter, waited for its committed SUBACK record, edited filters offline, reopened the core, and observed UNSUBSCRIBE for the old filter followed by SUBSCRIBE for the new one. Both operations received broker acknowledgements. A second test started from a resumed session with no ownership record. It observed only the desired SUBSCRIBE, and publishing still progressed while its SUBACK was withheld. A competing filter change reported that it could not be sent to the current session. A refused SQLite write, reopening the database, identity changes, profile deletion and unrelated profile data are covered by a configuration test. These checks do not establish crash or power-loss recovery of MQTT packet state.
- **MQTT 5:** when the broker offers a previous session without matching local state, the client stops retrying and explains the available recovery choices. Linux Xvfb/Openbox showed the message in the connection dialog; the peer saw no automatic retry during 1.2 seconds, and the next manual Connect succeeded when the peer returned a fresh session. Automatic persistent-session restoration across application restart remains unsupported for MQTT 5.
- **#684:** a chart regression test covers numeric strings in nested JSON fields whose literal names contain dots. It checks that field discovery and sample lookup agree on the same escaped paths.

Windows and Docker Linux each passed formatting, locked workspace check, 184 tests, strict all-target Clippy, and desktop startup and shutdown. The [Windows portable build](../../dist/windows-upstream-complete-review/MQTT-Explorer-Next.exe) passed a separate release smoke run using a disposable data directory (SHA-256 `E400B7C7B8E0F17F22C800D5F2AB6AAB23404E3FA8EC9ACEAC52776F1CF61FD9`). The Linux desktop interaction used Xvfb, a loopback peer and disposable data. Native Windows pointer input, macOS and physical Linux/Wayland were not exercised in this pass.

Earlier evidence is in the [light review](2026-11-25-upstream-light-review.md), [regression follow-up](2026-11-25-upstream-regression-followup.md), and [archive endurance benchmark](../benchmarks/2026-11-25-archive-8000-per-second.md). Features outside the current desktop scope and external verification cases are listed per issue in the matrix.

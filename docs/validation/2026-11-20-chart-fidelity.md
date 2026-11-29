# Chart layout and interaction validation

The chart pass follows the supplied desktop screenshot and the upstream `ChartPanel`, `ChartActions`, `ChartSettings`, `ChartPreview`, `MessageHistory` and `ContentView` components. The Rust UI uses its own icons, canvas rendering and native controls. Saved cards have a two-line field and topic header, three compact actions, and a 150 design-pixel plot with horizontal grid lines and an amber trace in light mode.

## Desktop checks

The checks used a 1010 × 700 Linux Xvfb/Openbox desktop window with software OpenGL and a loopback Mosquitto 2.0.22 instance. The messages, profile and database were created for this test.

| Interaction | Observation |
| --- | --- |
| JSON field preview and pin | The line icon appeared on current numeric rows, including added rows, and was absent on removed rows. Hovering an unchanged `packetCount` row opened a chart to its left. Clicking numeric markers saved separate `packetCount`, `seq` and `time` cards. A single-sample field did not open a plot on hover; Tab and Enter still pinned it. |
| Scalar topic | Expanding History drew the three temperature samples. The line button beside History pinned the topic without a JSON field path. Both lines of its numeric comparison were visible without a Git end-of-file hint. |
| Pause and resume | After sending a fourth `seq` sample, the paused card's plot region stayed pixel-identical in two captures. Resuming drew the new sample. |
| Sample inspection | Hover showed Time, Value and Raw in three rows. Moving away dismissed the tooltip. Home and End selected `11` and `14` on the focused chart. |
| Settings and restore | The gear exposed axis ranges, interpolation, size, color, Clear data and Move up. Reversed Y bounds stayed in the editor with an error. Bounds `10` to `16`, a custom `45m` range and the moved card order survived restart. Repeating the pin kept a single card and preserved the settings. |
| Clearing and removing | Clear data left the paused card empty. Dragging the chart scrollbar reached the lower card. Removing the last chart closed the panel; all four archived schedule messages were still present. |

Captures: [field preview and cards](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/chart-field-hover.png) and [chart settings menu](https://github.com/HanHan666666/MQTT-Explorer-Rust/blob/f271993a4863dfe421554edb420a92ff8732341b/docs/design/images/chart-settings-menu.png).

## Builds and checks

Windows and Linux each passed 125 workspace tests, formatting, locked offline workspace check, strict all-target Clippy, and native startup and shutdown with fresh data directories. Tests cover numeric chart scales and clipping coordinates, modified JSON field positions, the 48-message hover cap, and compatibility of older chart definitions with the new time setting. The visual and input checks above were on Linux; Windows interaction and screen-reader behavior were not validated in this pass.

The Windows debug preview is 21,937,489 bytes (SHA-256 `D5F398ACDAB5F95376A2DEDECE676386A240F3EB82D7D7844B68EF107AFABA5C`). All three members (`desktop.exe`, `README.md` and `UI.md`) matched their source files after extraction. The extracted desktop passed the Windows startup and shutdown smoke test. Windows debug checks used process-local build-script debug overrides. The optimized build still failed before linking because Windows denied access to `num-traits` build-script executables; the previous release package was not replaced.

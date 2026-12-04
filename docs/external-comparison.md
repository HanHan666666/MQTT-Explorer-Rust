# External Comparison

Use the external-open button (`↗`) next to the Value format menu. In single-value mode, or when there is no message pair to compare, it uses the operating system's file association to open the displayed message. In diff mode (`<>`) with two messages, it compares the same pair as the Value panel, older on the left and newer on the right. That also works when the pair is too large for the in-app preview. An expired payload cannot be recreated.

The first comparison opens a menu of detected tools. After a launch, `↗` reuses the selected tool and the adjacent chevron lets you change it. If a supported tool is not detected, use **Choose executable…** to select its launcher (`.exe` on Windows, executable CLI or script on Unix). **Export both files…** works without an installed tool and writes the pair to a new subdirectory of your chosen folder.

| Tools | Candidate platforms |
| --- | --- |
| VS Code, VS Code Insiders, VSCodium, Cursor, Zed | Windows, macOS, Linux |
| IntelliJ IDEA, PyCharm, WebStorm, GoLand, Rider, CLion, RustRover, DataGrip | Windows, macOS, Linux |
| Beyond Compare, Meld, KDiff3, P4Merge, DiffMerge | Windows, macOS, Linux |
| WinMerge | Windows |
| Kaleidoscope (`ksdiff`) | macOS |

Discovery looks on `PATH` and in common install locations at startup. Restart after installing a new tool. Alternate layouts, older releases without a comparison CLI, and editors outside a sandboxed build's allowed filesystem or process environment may require manual selection or export.

Each file uses the selected decompression mode, not the display encoding (`Hex`, `Base64`, etc.). Valid JSON and XML use `.json` and `.xml`; other UTF-8 text uses `.txt`; binary uses `.bin`. Comparison and export format JSON when it fits the formatting budget, without rewriting keys, numbers, or escapes. They never hand off truncated previews. Editing a copy does not change MQTT or the archive. The app keeps the 16 most recent temporary opens and removes those copies on normal exit. Save As or Export to keep a copy.

## Adding a Tool

Add a stable ID, display name, argument prefix and executable candidates to the [desktop catalog](../apps/desktop/src/external_values/tools.rs). List only platforms supported by the tool, use its documented two-file CLI, and verify that it opens `older` on the left and `newer` on the right with paths containing spaces. Keep the invocation as separate process arguments; do not add a shell command template. Include the CLI reference and the tool version and platform you tested in the pull request.

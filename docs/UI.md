# Desktop user guide

The native desktop connects through the application core and displays broker data. Run `cargo run -p desktop` in a graphical session, or add `-- --data-dir PATH` to use an isolated data directory. The default window is 1280 × 800 pixels, with a 780 × 520 minimum. See [validation status](VALIDATION.md) for observed interactions and remaining platform checks.

## Connections

Choose **Connections** in the toolbar to open the connection editor. Its centered modal is up to 850 × 440 pixels, with a 190-pixel profile list on the left. Select a profile or use **+** to create one. Enter a name, client ID, host and port, and select MQTT 3.1.1 or 5.0 and the transport. For WebSocket, enter the complete `ws://` or `wss://` URL, including port and path; the separate port field is hidden. TLS certificate verification is always enabled.

**Advanced** contains the subscription list, client ID, certificate paths, and session, proxy and Will options. Add or remove subscription filters and set their QoS in the editor; those changes are staged until **Save** or **Connect**. **Save** persists the profile and subscriptions and leaves the editor open. Saved subscription changes take effect on the broker after reconnecting. **Connect** saves the current draft and reconnects the profile using those settings. The editor remains open while connecting, shows a retry message after a failure, and offers **Cancel**; it closes when the connection reaches the connected state. **Delete** removes the selected profile after confirmation. The toolbar provides **Disconnect** for the selected profile.

The editor supports optional TLS certificate paths, proxy host and port, session expiry, clean start, and a Will topic, text payload, QoS and retain flag. A password is stored through the operating system credential service; leaving it blank while editing preserves the existing credential. Existing proxy credentials and private-key passphrase references are preserved, but cannot yet be edited here. Certificate files are referenced by path, not imported. Will text is stored as plaintext profile metadata; MQTT 5 Will properties are not supported.

## Topics and messages

The workspace has a compact topic tree on the left and stacked **Topic**, **Value**, **Publish** and **Stats** panels on the right. Drag the divider to resize the columns, or use **Settings → Reset pane sizes** to return to 60/40. **Settings → Auto Expand** defaults to **First level only**; click a branch to select it and open or close its children. Saved auto-expand preferences still apply. Branch clicks update the tree without waiting for the live-data refresh. Collapsed descendants are excluded from the virtual list.

When the tree is taller than its pane, use the mouse wheel or drag the scrollbar beside the divider. Ordinary browsing can reach every row in the tree; rows load as you scroll. Submit a topic search with Enter or the search control. The results show full topic paths. If more than 500 topics match, a note below the tree asks you to narrow the search. Clear the search to return to ordinary browsing.

Topic rows show a short latest direct value inline, including restored history. Only a bounded prefix is inspected: text is made single-line and truncated to at most 96 characters within the first 128 bytes; a binary prefix displays a size marker. This is a quick preview, not a full-payload type check. The parentheses on a collapsed branch count distinct topics whose latest payload is nonempty, including the branch itself if it has a value. The message number includes all locally available hot and archived messages in that branch, including empty messages and messages published directly to the branch. Selecting a visible ancestor breadcrumb returns to that topic. The trash button next to Topic clears only the selected broker topic's retained payload by sending an empty QoS 0 retained message after confirmation. It keeps local history and does not recursively clear descendants. Empty messages display **Empty payload (0 bytes)**.

The Value panel displays the latest message for the selected topic. Open **History** to see recent records and select one to inspect it; choose Raw, Text, JSON, Hex or Base64. Raw is displayed as hexadecimal bytes without syntax coloring. JSON and XML syntax highlighting is available in applicable previews up to 256 KiB; larger previews remain plain text. If the default UTF-8 preview cannot decode a binary payload, it displays a labeled Hex fallback. A preview can be shorter than the original and is labeled when truncated. **Copy** copies the displayed text, including its truncation notice. MQTT 5 properties appear in History as JSON, subject to a 64 KiB display limit.

Selecting a history message pauses live updates so the row and scroll position stay stable. **Load older** adds pages up to 500 displayed rows; **Resume** returns to recent messages. Changing the Value format preserves the live or paused mode. A topic search can hide the selected tree row while its Topic path and Value remain selected. At the final history page, **End of history** appears and **Load older** stops issuing queries until the selection or live view resets.

## Charts

The Value panel can show an inline chart of the selected topic. Enter a JSON path or use **Plot** to pin a discovered numeric field. Field discovery is available for complete Text or JSON previews of payloads up to 4 KiB. A chart reads up to the 500 most recent messages for that topic and skips payloads larger than 4 KiB, unavailable payloads and non-numeric values. It accepts numeric values and strings, booleans, on/off values and comma decimals. The plot shows time and value ranges; hover for the nearest sample.

Pin charts to the chart workspace and use the chart icon in the toolbar to show or hide the panel. Up to 64 definitions can be saved; up to 12 cards for the selected connection are displayed at once. Chart settings include curve, linear, cubic basis spline, step-before and step-after interpolation, color, optional Y bounds and width. Auto width uses the full row for one chart, halves for two to four, and thirds for five or more. Drag the horizontal divider to resize the chart workspace. Pinning the same topic and field again updates its existing definition.

Pause, reset, remove and move up operate on individual saved charts. Definitions and their display settings persist per connection; pause is a runtime state. Reset clears only the chart's displayed data, not archived message history. Hiding the workspace cancels its in-progress loads.

## Publish and subscriptions

Enter a topic and payload, set publish QoS and retain, then choose **Publish**. The `raw`, `xml` and `json` text modes publish the entered UTF-8 bytes as written. JSON and XML modes provide syntax coloring up to 256 KiB; raw mode is uncolored. Malformed JSON or XML drafts can still be published as entered. JSON formatting is an explicit action in JSON mode: it parses and pretty-prints input up to 1 MiB, and reports invalid JSON or oversized input. Publishing itself accepts decoded payloads up to 16 MiB. The byte-encoding control also offers UTF-8, Hex and Base64; Hex accepts pairs of hexadecimal digits and Base64 uses the standard alphabet and padding. Both accept ASCII whitespace.

**Ctrl+Enter** (Command+Enter on macOS) publishes from the composer. The paperclip opens a native file picker and loads one regular file up to 16 MiB. Reading and byte conversion run off the UI thread. Valid UTF-8 loads in raw mode; other bytes load as Hex. Import never publishes automatically. If the selected profile, payload text or encoding changes during import, the result is discarded instead of overwriting the newer draft. Platform file-picker integration remains unverified; the container displays a visible error when its desktop portal is unavailable.

**MQTT 5 properties** and **Saved subscriptions** are collapsed by default. The properties editor accepts supported JSON fields up to 16 KiB. Expand Saved subscriptions to subscribe or unsubscribe directly, using its separate subscription QoS control. The saved-filter search displays the first 20 matches; selecting a filter fills the subscription editor. Changes made in the connection editor are staged separately until saved.

**Publish history** holds up to 20 publishes queued successfully during the current application session for the selected profile. Entries with at most 64 KiB of composer input can refill the topic, payload format, QoS and retain controls; larger entries show metadata only. A queued entry does not prove broker acceptance, and the list is not persisted across app restarts. Reusing an entry with MQTT 5 properties opens that section.

## Settings and export

The toolbar menu opens a persistent 300-pixel Settings drawer that shifts the workspace. Auto Expand, Topic Order, Time Locale, Show Activity, Quick Preview and Dark Mode are saved as preferences. Time choices are English UTC, ISO 8601 and UTC epoch. Preference changes do not interrupt active sessions. Under **Storage**, the hot payload budget and archive quota are entered in bytes. Saving changed storage limits stops active sessions; reconnect them afterward. These limits do not guarantee a total process-memory bound.

Stats shows connection and received-message totals, bytes, drops, rejected and invalid messages, subscription and request errors, reconnects, archive usage and evictions. Received totals cover the current application-core lifetime, not a rolling rate. Archive quota warnings appear at 80% and 95%. If storage is degraded, **Retry archive** attempts to write pending payloads after the underlying condition is resolved. **Settings → Clear connection history** removes the selected profile's local messages after confirmation.

## Application menus

The menu bar provides **Application** (About Application, Dev Tools and Quit), **Edit** (Undo, Redo, Cut, Copy, Paste and Select All) and **View** (Default size, Increase size and Reduce size). View zoom changes in 10% steps from 50% to 200%; use Ctrl+0, Ctrl+Plus or Ctrl+Minus, or Command equivalents on macOS. On Windows and Linux, F10 opens the menu bar and Alt+A, Alt+E and Alt+V open the respective menus. Arrow keys, Enter and Escape navigate and close menus. Dev Tools displays native GPUI and service diagnostics; it is not Electron's browser developer tools.

CSV and JSONL export use a native save dialog and include complete payloads encoded as Base64 for the selected connection, or only the selected topic when one is selected. Export refuses to overwrite an existing file and fails visibly if required payloads are unavailable. An error or interruption can leave a partial file. Export uses a time cutoff rather than an atomic snapshot and can be affected by clock rollback.

Stored history, Will text and configuration are plaintext on disk. Base64 is an encoding, so exported payloads remain readable. Native credential-service behavior still needs platform validation.

## Validation status

Earlier Windows checks covered topic selection, archived history and loopback MQTT 5 text and Hex publish/echo. The current modal, drawer and composer were reviewed in Linux Xvfb/Openbox using software OpenGL: settings dropdowns, light/dark switching, staged subscriptions, Save remaining open, confirmed connection, failed connection cancellation, JSON formatting, local publish/echo, pane dragging and Edit Select All were exercised. Full keyboard, focus, IME, file-dialog and accessibility review remains pending, as do physical Linux GPU/Wayland and macOS checks. See [reference layout](design/reference-layout.md) for the source comparison and known differences.

## Interaction and accessibility details

Topic rows match the desktop reference interaction: moving over a row gives a compact hover surface, the row uses the default pointer, and a branch row click selects it and toggles its expanded state. The inline triangle remains a pointer target and shares the same single toggle action. The broker header can collapse the complete visible tree. The search and publish-topic fields have clear controls; panel, chart, format and pause buttons expose their current state to assistive technology.

The native GPUI surface exposes an AccessKit tree with named controls, a Topic tree with selected and expanded states, a modal connection dialog, live status text, chart summaries and keyboard separators. Use Ctrl+L for the topic tree, Ctrl+F for search, Ctrl+Shift+P for the payload editor and F6/Shift+F6 to cycle regions. Connection profiles and the editor stay inside a focus trap. These semantics are implemented in the desktop UI; physical screen-reader behavior still depends on the platform adapter.

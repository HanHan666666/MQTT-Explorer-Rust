# Desktop user guide

The desktop interface is under active development. It connects through the application core and shows real broker data; the earlier synthetic Phase 0 screen is no longer the main workspace. Run `cargo run -p desktop` in a graphical desktop session. To use an isolated data directory, run `cargo run -p desktop -- --data-dir PATH`. On Windows the native executable reserves an 8 MiB main-thread stack because the debug GPUI view exceeded the platform default during startup; the smoke test then completed.

## Connections

Choose **Add**, enter a name, client ID, host and port, select MQTT 3.1.1 or 5.0 and TCP, TLS, WebSocket or secure WebSocket, then save. WebSocket transports use the full URL in the host field. Optional TLS certificate paths, proxy host/port, session expiry, and a will topic, text payload, QoS and retain flag are provided in the editor. A password is stored through the operating system credential service rather than in the profile; leaving it blank when editing preserves the existing credential. The editor preserves existing proxy credentials and private-key passphrase references, but does not yet provide a way to change them. Certificate files are not imported by the editor.

Open the toolbar menu, select a profile and choose **Connect** or **Stop**. The toolbar also provides **Disconnect**. Connection state, received-message/byte totals, drops, rejected and invalid messages, subscription and request errors, and reconnect counts appear in the Stats panel. Received totals cover the current application-core lifetime, not a rolling rate. Archive quota warnings appear at 80% and 95%, alongside the number of evicted messages. **Delete** removes the selected profile after confirmation; **Clear history** removes that connection's stored messages after confirmation. Incoming messages may continue while a connection remains active.

## Topics and messages

Expand **Saved subscriptions** below the Publish composer, enter a subscription filter and choose **Subscribe** or **Unsubscribe**. The section lists saved filters and their QoS even while disconnected; use its saved-filter search to narrow the list, which displays the first 20 matches. Select a saved filter to populate the editor and then use **Unsubscribe** or change QoS and **Subscribe** again. Expand topic branches and select a topic to view its messages. Topic search is submitted explicitly; if results are capped, refine it. The topic list is virtualized, while the core currently returns at most 500 visible rows per query.

The Value panel displays the latest message for the selected topic. Open **History** to see recent records and select one to inspect it; choose Raw, Text, JSON, Hex or Base64. Raw is displayed as hexadecimal bytes. If the default UTF-8 preview cannot decode a binary payload, it displays a labeled Hex fallback. A preview can be shorter than the original and is labeled when truncated. **Copy** copies only the displayed text, including its truncation notice; it does not export the complete payload. MQTT 5 properties appear in History as JSON, subject to a 64 KiB display limit. Selecting a history message pauses live updates so its row and scroll position stay stable. **Load older** adds pages up to 500 displayed rows; **Resume** returns to recent messages.

Changing the Value format preserves the current live/pause mode. Topic search can hide the selected tree row while the Topic path, Value and Copy action remain selected. At the final history page, **End of history** appears and **Load older** stops issuing queries until the selection or live view resets.

For publishing, enter a topic and payload, select UTF-8, Hex or Base64 input, set publish QoS and retain, then choose **Publish**. Hex accepts pairs of hexadecimal digits, and Base64 uses the standard alphabet and padding; both accept ASCII whitespace. The decoded payload is limited to 16 MiB. The separate **Subscribe QoS** control sets the desired subscription level. **Publish history** shows up to 20 publishes queued successfully during this application session for the selected profile. Entries with at most 64 KiB of composer input can be selected to refill the topic, payload format, publish QoS and retain controls; larger entries show metadata only. A queued entry does not prove broker acceptance and is not persisted across app restarts. Complete subscription management is still in progress.

**MQTT 5 properties** and **Saved subscriptions** are collapsed by default to keep the composer compact. Reusing a history entry with MQTT 5 properties opens that section. An expired retained tombstone reports that its payload expired from archive retention rather than treating it as an unknown message.

## Export and settings

CSV and JSONL export use a native save dialog and include complete payloads encoded as Base64 for the selected connection, or only the selected topic when one is selected. The export refuses to overwrite an existing file. It fails visibly if required payloads are unavailable; an error or interruption can leave a partial file at the chosen destination. Export uses a time cutoff rather than an atomic snapshot and can be affected by clock rollback.

Will text, stored history, and configuration are plaintext on disk. Base64 in exports is an encoding, so exported payloads are readable as plaintext. Native credential-service behavior remains unverified on the target systems.

**Settings** edits the hot payload budget and archive quota in bytes and selects a theme. Saving settings stops active sessions; reconnect them afterward. The limits are not a total process-memory guarantee.

When Stats reports degraded storage, **Retry archive** attempts to write pending payloads again. Resolve the storage condition first; increasing the archive quota through Settings lets that recovery flush use the larger limit. A failed retry keeps pending bytes within the configured hot budget and reports an error.

## Validation status

The compact 60/40 layout and selected interactions were observed in a 1280 × 800 Windows window. A local MQTT 5 connection completed subscription, text and Hex publish/echo, and an archived topic restored its latest Value and history. A 1280 × 800 Linux Xvfb/Openbox capture with software OpenGL also showed the current toolbar and stacked layout; the container's Vulkan path produced a black client area even for a minimal red GPUI probe, so that result is recorded as an environment limitation. Full keyboard, focus, IME, file dialog and accessibility review remains pending. Physical Linux GPU/Wayland and macOS validation remain open. This guide documents the current implementation, not completion of the product acceptance gates.

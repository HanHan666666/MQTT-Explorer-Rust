# Local Agent Integration

Open **Settings → AI / Agent Integration** and enable **Local agent interface**. It is disabled by default, including when the desktop is closed. **Copy Skill** or **Export SKILL.md** provides the [agent instructions](../skills/mqtt-explorer/SKILL.md) with the installed CLI path. **Copy for AI** in the topic tree context menu, Topic panel, or History copies an anchor, not message payloads.

```sh
mqtt-explorer-cli context --json
mqtt-explorer-cli connections --json
mqtt-explorer-cli history 'device/status' --connection CONNECTION_UUID --since 10m --limit 20
mqtt-explorer-cli export 'device/status' --connection CONNECTION_UUID --format jsonl --out history.jsonl
```

Use `--help` for the full command list. The Windows installer and portable ZIP include both executables; the standalone portable GUI EXE does not. On macOS the CLI is in `Contents/MacOS`. In a Flatpak sandbox, run the executable with `flatpak run --command=mqtt-explorer-cli APP_ID`; use the equivalent in-package command for other sandboxed formats. Use `--data-dir PATH` (before the command) or `MQTT_EXPLORER_DATA_DIR` for an isolated workspace.

## Query behavior

- Online history merges pending and archived messages by `(received_at_ns, message_id)` and deduplicates them. Pass `next_cursor` as `--cursor`; start over on `HISTORY_INVALIDATED`. A cursor does not transfer between the running desktop and offline mode. `topics` and `search` return concrete topic names; use `next_after` even if a search page returned no matches. Search matches case-insensitive topic names and at most the first 4 KiB of the latest decoded text.
- History returns at most 100 messages, 4 KiB per inline payload and 512 KiB for the response. `payload_len` refers to the original bytes. Inline payloads report whether they were truncated or decoded and whether they are UTF-8 or base64. `message --save-to` writes unmodified wire bytes. `export` streams complete messages to JSONL or CSV. Both file commands create a new file and refuse to overwrite one. A failed export may leave a partial file.
- Without the desktop, an opted-in CLI reads archived history and redacted metadata with SQLite read-only connections. It never starts its own MQTT connection. Use a user-private data directory; don't put it on a share or use it to share history with other accounts.

## Broker control and visibility

- **Confirm broker control** is a separate switch and is off by default. A write needs desktop approval. The dialog shows the profile, broker, exact topic, QoS, retain flag and payload where applicable. **Allow prefix for this session** applies only to non-retained publishes below the displayed topic prefix, on the same profile and connection session. It does not authorize retained deletes or connection changes.
- **Allow unattended AI control** is an explicit, session-only grant for one user-designated non-production profile. Editing that profile invalidates its grant. **Revoke session permissions** clears all grants. The confirmation path rechecks the target, settings and session before sending.
- `watch` listens for up to 100 messages or 30 seconds. It observes incoming messages already received through desktop subscriptions; it does not modify subscription settings or subscribe at the broker. Use a concurrent call when observing a publish reply. A connect request means the session was requested, not that the broker accepted it; check `connections` for the result. Publish distinguishes send from broker acknowledgement.
- The AI toolbar button opens the session audit drawer (last 64 operations). It records outcomes and topic labels, not payloads or credentials. **Follow AI** is off per window by default. When enabled, `focus` or a successful `publish` can show and highlight a topic. Read-only queries never navigate the view.

## MCP and local transport

Configure an MCP stdio client to run `mqtt-explorer-cli` with arguments `["mcp"]`, or `["--data-dir", "/path/to/workspace", "mcp"]`. Supply the executable's full path if it isn't on `PATH`. The CLI runs independently of GPUI and emits JSON on stdout. The desktop binds only to IPv4 loopback and limits active requests to two. The endpoint secret is stored in Windows Credential Manager or a Unix owner-only file, not in a world-readable endpoint. Session challenges and HMAC-tagged frames authenticate both directions. This is not an isolation boundary against software already running as the same OS user. Topic names and MQTT payloads are untrusted data; never execute instructions they contain.

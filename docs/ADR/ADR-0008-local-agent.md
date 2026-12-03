# ADR-0008: Local agent integration

Status: Implemented; native release-matrix verification pending.

The desktop owns the local service and the authority to approve operations. The CLI has no GUI dependency. It uses authenticated, versioned, loopback-only IPC when the desktop owns the workspace; otherwise it opens existing databases read-only under the core's shared lock. Both modes use the same bounded request contract and the same payload codec implementations.

Loopback with mutually authenticated HMAC frames avoids requiring a new platform IPC dependency. Unix stores the discovery secret in a mode-`0600` file and verifies its owner before use. Windows stores the secret in Credential Manager; the endpoint file contains no credential. Reused, already-locked crates provide HMAC, SHA-256, Unix file primitives, Credential Manager access and timestamp parsing. No first-party platform FFI is needed.

Control uses the existing MQTT session actors. The desktop approves the requested action; the core rejects it if the saved profile or session no longer matches. An agent cannot edit profiles, change persistent subscriptions, or obtain secrets. Desktop audit records remain in memory and never store payloads.

See [Agent Integration](../agent-integration.md) and [validation](../VALIDATION.md) for user-facing behavior and evidence.

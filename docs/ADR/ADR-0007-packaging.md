# ADR-0007: Packaging

Status: **Proposed**

## Context

The desktop application needs reproducible distribution, installation and upgrades on three platforms.

## Options

Platform-specific manual packaging or other cross-platform packaging tools.

## Proposed decision

Evaluate Cargo with cargo-dist and/or cargo-packager after the platform spike. Pin and record the validated release tooling.

## In-app update path

Use the existing GitHub release artifacts rather than adding another feed or installer format. Check the fixed repository's public `releases/latest` redirect, which does not require an API token or consume the REST API quota. On Windows and macOS, fetch the exact tag's checksum manifest and selected package only after the user clicks **Download**. A second action, **Install and Quit**, requires successful application shutdown before the update can proceed. Linux's distribution packages and sandboxed formats keep their existing update mechanisms.

The desktop directly uses versions already in the lockfile: the GPUI dependency graph's HTTP client with native TLS roots, Tokio for bounded and cancellable requests, SemVer for version ordering, SHA-256 and tempfile for verified staging, and Windows registry and macOS filesystem APIs for platform checks. GPUI's HTTP abstraction does not provide control of redirects and deadlines needed here. Do not treat the release checksum or ad-hoc bundle signature as independent publisher authentication. See the [user guide](../UI.md#updates) for fallback behavior.

## Validation

Build and start on all three platforms; test Windows install/uninstall/upgrade, macOS signing and notarization (Intel/Apple Silicon if supported), and Linux X11/Wayland. Confirm user-data retention messaging.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

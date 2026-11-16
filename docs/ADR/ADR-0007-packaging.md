# ADR-0007: Packaging

Status: **Proposed**

## Context

The desktop application needs reproducible distribution, installation and upgrades on three platforms.

## Options

Platform-specific manual packaging or other cross-platform packaging tools.

## Proposed decision

Evaluate Cargo with cargo-dist and/or cargo-packager after the platform spike. Pin and record the validated release tooling.

## Validation

Build and start on all three platforms; test Windows install/uninstall/upgrade, macOS signing and notarization (Intel/Apple Silicon if supported), and Linux X11/Wayland. Confirm user-data retention messaging.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

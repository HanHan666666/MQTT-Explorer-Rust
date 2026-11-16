# ADR-0006: Credentials

Status: **Proposed**

## Context

Connection secrets require secure local storage across three desktop platforms; the history database can contain sensitive data.

## Options

Plaintext configuration, application-managed encrypted secrets, or no persisted credentials.

## Proposed decision

Use the OS credential store for passwords, tokens and key passphrases; SQLite holds references only. Document that v1 history is plaintext and redact secrets and complete payloads from logs.

## Validation

Verify credential backends on Windows, macOS and Linux, missing/unavailable keychain behavior, reference persistence and redacted logs.

No validation result is claimed by this record. Update this ADR and [SPEC](../SPEC.md) together when evidence changes the decision.

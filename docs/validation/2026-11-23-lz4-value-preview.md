# LZ4 Value preview validation

The Windows preview adds automatic detection of a standard LZ4 frame and a bounded raw-block probe. Value can also apply an explicit codec or show the original MQTT bytes. See the [desktop guide](../UI.md) for the modes and limits, and the [decoder notes](../core/decoder.md) for the supported formats.

## Evidence

- The production decoder read all 967 records in the supplied JSONL sample from a local file. It automatically detected each raw LZ4 block, expanded it to 88 bytes, and displayed a valid JSON object in Formatted JSON mode after omitting the terminating NUL in the text view. No message contents were copied into the test fixture or repository.
- Synthetic unit tests cover raw literal and overlapping match blocks, manual decoding of plain text, invalid input, incomplete frames, and the separate expansion and preview limits. A frame larger than the 4 MiB automatic limit succeeded when explicitly selected; the preview still truncated at 1 MiB. A block above the 16 MiB manual limit was rejected.
- A reopened temporary archive test checks that automatic decoding, the Original view, and JSONL export agree on the underlying compressed bytes. No test used a live broker or production data directory for this feature.
- Windows passed `cargo fmt --all -- --check`, `cargo check --locked --workspace`, `cargo test --locked --workspace` (137 tests), and `cargo clippy --locked --workspace --all-targets -- -D warnings` on Rust 1.98.1. Debug and release `--smoke-test` runs exited 0 with fresh data directories.
- The Windows accessibility tool could read the synthetic fixture window and topics, but failed on input with `GetCursorPos` access denied. Menu selection, History switching, and the visual appearance of this change remain unverified on the desktop. Linux and macOS were not tested on this change.

## Local build

[Windows release executable](../../dist/windows-lz4-preview/MQTT-Explorer-Next.exe), 35,526,656 bytes. SHA-256: `04F79622A1050012F4827474F4DC6295C7C2BEFEB34713723B070AAC8FF54B4B`.

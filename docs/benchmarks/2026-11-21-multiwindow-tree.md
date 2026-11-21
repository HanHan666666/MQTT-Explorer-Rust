# Multi-window Topic Tree expansion on Windows

The shared worker used to read and format archived previews for every topic page. Each window could repeat those reads for the same messages, and a row click waited behind any snapshots already queued. The worker now reuses up to 4,000 formatted archive previews keyed by connection and message ID. Window expansion and search state stay independent. Retention clears the cache after a committed prune, and clearing a connection's tree discards its previews.

`cargo run --locked -p app-core --example topic_expand_probe` seeds 2,000 synthetic archive messages of 16 KiB each in a fresh directory. The foreground window handle toggles a branch while three other handles request snapshots at offsets 0, 250 and 500. The probe also measures a toggle without pending snapshots. It discards ten warm-up iterations and records the next 100. Both builds use the same multi-window working tree, Rust 1.98.1 and debug profile on Windows build 26300 with a Ryzen 7 7840HS. Only the preview path differs. The runs below were interleaved without concurrent compilation.

| Build | Three queued snapshots p50 / p95 | Idle p50 / p95 |
| --- | --- | --- |
| Before, run 1 | 47.40 / 75.43 ms | 6.76 / 12.11 ms |
| After, run 1 | 13.48 / 21.95 ms | 0.51 / 1.10 ms |
| Before, run 2 | 46.99 / 73.36 ms | 7.55 / 14.46 ms |
| After, run 2 | 13.34 / 21.86 ms | 0.49 / 0.89 ms |

These timings cover the request and worker response with a warm cache. Display presentation, cold cache behavior and high-rate live traffic require separate measurements.

The native Windows debug desktop used a separate offline fixture with 2,000 archived messages. With two windows open, clicking the branch's row text in the second window revealed its child. The first window still showed the branch collapsed when brought forward. Left Arrow collapsed the branch in the second window. Windows also passed the affected core tests, workspace formatting, locked check, all 130 workspace tests, strict Clippy and an isolated startup smoke test.

The optimized Windows executable in `dist/windows-multiwindow-tree-responsive` passed startup and shutdown with its own disposable directory. The delivered copy matched the build output, with SHA-256 `75C0595E6E57DC8A3BFAC0A986DDF096726DBEE8FA0813DBCC9DC3EDCFC20708`.

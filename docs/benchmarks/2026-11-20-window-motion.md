# Window motion and topic wheel checks (Windows and Linux)

## Windows full redraw cost

The recent chart preview ZIP was a debug build. In the locked GPUI Windows backend, `WM_MOVE` invokes the moved callback; GPUI's `Window::bounds_changed` calls `refresh` even for a position-only change. The normal Windows frame source uses `DwmFlush`; its 16.666 ms fallback is not evidence of a universal 60 Hz cap. We did not change GPUI or force an idle animation loop.

`crates/ui-gpui/examples/redraw_probe.rs` creates a new temporary offline profile, seeds 1,250 topics, opens the real Explorer, dismisses its connection editor, and builds scenes in a 1010 × 700 window. It discards ten warm-up draws and times 100 `refresh` + `draw` + arena-clear operations. Two alternating runs per build on Windows, without concurrent compilation:

| Build, same source | CPU-side draw p50 (ms) | CPU-side draw p95 (ms) |
| --- | --- | --- |
| Debug | 13.68 / 14.23 | 20.16 / 23.84 |
| Release | 1.36 / 1.47 | 3.02 / 2.56 |

At 120 Hz the entire frame budget is 8.33 ms. Debug scene construction alone exceeded that budget here. These are elapsed scene-build times, **not** measurements of native window placement, GPU presentation, or displayed FPS. To isolate any remaining drag stutter, compare the release ZIP and another native window on the same physical monitor; capture DWM/present timing during the title-bar drag separately from scrolling.

To reproduce on Windows, use the repository toolchain. For debug, give the example the same main-thread stack as `apps/desktop/build.rs` (the default Windows debug stack overflowed in this probe):

```powershell
$env:CARGO_PROFILE_DEV_BUILD_OVERRIDE_DEBUG = 'line-tables-only'
$env:CARGO_PROFILE_TEST_BUILD_OVERRIDE_DEBUG = 'line-tables-only'
cargo rustc --locked -p ui-gpui --example redraw_probe -- -C link-arg=/STACK:8388608
./target/debug/examples/redraw_probe.exe
$env:CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_DEBUG = 'line-tables-only'
cargo build --release --locked --workspace --example redraw_probe
./target/release/examples/redraw_probe.exe
```

## Wheel behavior

GPUI's default uniform list adds a line-wheel packet's entire pixel delta at once. More frequent polling cannot add intermediate positions between those packets. The topic rows now consume vertical line input and advance the same bounded scroll handle over 100 ms on display callbacks. Pixel input and reduced-motion mode keep native scrolling. Keyboard navigation, scrollbar interaction, and resetting the topic viewport cancel outstanding motion.

A local Xvfb/Openbox session used the same offline fixture with 1,250 added top-level rows, a 1010 × 700 window, and the software renderer in both debug builds. Six separate downward wheel notches were sent over the rows. Sampling the same 160 × 200 tree region for 400 ms after each notch showed **1, 1, 1, 1, 1, 1** visible changes before and **2, 2, 2, 3, 3, 3** after. This verifies intermediate paints, not 120 Hz performance on a physical display. Unit tests cover final distance at different frame steps, clamping, repeated notches, reversal, and a changed scroll position.

Windows and Linux passed 127 workspace tests and strict all-target Clippy. Windows release and Linux Xvfb startup/shutdown passed with disposable data directories. macOS, a physical high-refresh input-to-display trace, and a screen-reader session were not tested in this pass.

# Changelog

## v0.1.7

### Linux packaging

- DEBs now declare the highest glibc version imported by the desktop and CLI. This fixes the installation failure on glibc 2.28 systems for x86-64 and ARM64. New-world LoongArch64 still requires glibc 2.36.
- The x86-64 and ARM64 packages accept either `libgcc1` or `libgcc-s1`. DEBs use xz compression for older versions of dpkg and include dependencies for EGL, Wayland and the fallback font.
- Release checks install the x86-64 and ARM64 DEBs on Debian 10 and load both executables. Opening a window requires a compatible graphics driver and compositor.

## v0.1.6

### Desktop

- Topic tree message previews use more of the available width when the window is maximized or the pane is widened.
- Open a single message in the system default application even when Diff is selected. The Diff or Preview preference is remembered across topics, windows, and restarts.
- The reorganized settings sidebar lets you enter the in-memory payload cache budget in MB, GB, MiB, GiB, or bytes.
- One-time connection imports from classic Electron MQTT Explorer support more subscription formats and preserve per-filter QoS where available. They do not read Chromium local storage.

### Agent and CLI

- Desktop packages include the local Agent CLI and Skill. The opt-in interface supports topic, payload, and history queries plus permission-gated broker actions. The desktop includes an operation audit and shows Copy for AI when the interface is enabled.
- Query the latest message per topic using MQTT wildcards, search the latest decoded text, and see branch counts for the current topic page. CLI subcommands now have their own `--help`.
- `message --save-decoded-to` writes the decompressed payload; `--save-to` still writes the original wire bytes. `publish --payload-file` sends a binary file as-is and requires per-request confirmation.

### Packaging

- The LoongArch64 Linyaps package's desktop and CLI binaries now target glibc 2.36 instead of 2.38. The Linyaps base is unchanged. The separate glibc 2.28 LoongArch ABI 1.0 build remains experimental and is not included in this release.

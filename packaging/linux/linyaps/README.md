# Linyaps (Deepin) UAB packages

Use Linux with Linyaps 1.14 (`ll-builder` and `ll-cli`), binutils, `jq`, a recent `dump.erofs` from `erofs-utils`, and access to the configured base repository. The [manifest](linglong.yaml.in) requests the `org.deepin.base/25.2.2` series; Linyaps resolves the available revision. The [25.2.2 base inventory](https://linyaps.org.cn/guide/reference/org.deepin.base_25.2.2_binary.list.html) lists glibc 2.38 and the native X11, Wayland, D-Bus, font and graphics libraries. The recipe relies on that base rather than copying libraries from the build host.

Stage the target executable with [`../stage.sh`](../stage.sh), or extract the matching binary tarball with `--strip-components=1` into an empty directory. Then package it:

```sh
bash packaging/linux/linyaps/package.sh path/to/stage 0.1.2 dist arm64
```

Accepted targets are `x86_64` (default), `arm64`, and `loong64` (LoongArch64 new-world ABI). The wrapper does not compile Rust. It uses a fresh build directory and writes `dist/mqtt-explorer-rust-VERSION-ARCH.uab`; the Linyaps version adds a fourth component. The wrapper rejects executables needing glibc newer than the Deepin base.

For a cross-architecture build the wrapper adds `--skip-output-check` and leaves the manifest's target architecture unchanged. Export still needs the target architecture's `cn.org.linyaps.builder.utils` from the Linyaps repository. Linyaps 1.14.4 can copy the target header from those utilities on an x86-64 host without emulating the application. The [verifier](verify.sh) checks the UAB architecture, app metadata, EROFS bundle digest, and staged executable bytes without launching the GUI.

The [hosted workflow](../../../.github/workflows/packaging.yml) reuses the tested native tarballs for all three architectures. The LoongArch64 desktop and CLI binaries must import no symbols newer than glibc 2.36. [The runtime check](verify-loong64-runtime.sh) runs `--version` with immediate binding under QEMU against a signed Deepin Crimson sysroot. This does not lower the UAB's declared base or run it on LoongArch hardware. The UAB export uses a disposable Arch container with the builder's scratch directories and cache on tmpfs for OverlayFS.

The desktop entry names the executable inside the sandbox; Linyaps wraps it with `ll-cli run` on installation. The bundle contains the unchanged PNG frame from the Windows application icon and its attribution. The verifier checks the embedded PNG bytes and desktop entry. This is an installable UAB, not a directly runnable UABX. Installation may fetch the base. The recipe does not upload anything.

In a disposable graphical session, install the UAB, check library resolution inside the container, and run a startup/exit smoke with an isolated data directory:

```sh
app=io.github.hanhan666666.MQTTExplorerRust
ll-cli install ./dist/mqtt-explorer-rust-0.1.2-x86_64.uab
ll-cli run "$app" -- /bin/sh -ec '
    executable=/opt/apps/io.github.hanhan666666.MQTTExplorerRust/files/bin/mqtt-explorer-rust
    libraries=$(ldd "$executable")
    printf "%s\n" "$libraries"
    case $libraries in *"not found"*) exit 1 ;; esac
    data=$(mktemp -d)
    cleanup() { rm -rf -- "$data"; }
    trap cleanup EXIT
    "$executable" --smoke-test --data-dir "$data"
'
ll-cli uninstall --no-auto-prune "$app"
```

Check the desktop menu separately: the smoke check does not verify graphics on other devices, desktop integration, permissions, updates, or migration of a native installation's data.

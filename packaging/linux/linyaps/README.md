# Linyaps (Deepin) local evaluation

Use an x86-64 Linux system with Linyaps 1.14 (`ll-builder` and `ll-cli`) and access to its configured base repository. The [manifest](linglong.yaml.in) requests the `org.deepin.base/25.2.2` series; Linyaps resolves the available revision. The [25.2.2 base inventory](https://linyaps.org.cn/guide/reference/org.deepin.base_25.2.2_binary.list.html) lists glibc 2.38 and the native X11, Wayland, D-Bus, font and graphics libraries. The recipe relies on that base rather than copying libraries from the build host.

From the repository root, stage an x86-64 Bookworm build with [`../stage.sh`](../stage.sh), then package it:

```sh
bash packaging/linux/linyaps/package.sh path/to/stage 0.1.0 dist
```

The wrapper does not compile Rust. It uses a fresh build directory and writes `dist/mqtt-explorer-next-0.1.0-x86_64.uab`; the Linyaps version is `0.1.0.0`. The packaged desktop entry names the executable inside the sandbox; Linyaps wraps it with `ll-cli run` on installation. This is an installable UAB, not a directly runnable UABX. Installation may fetch the base. Nothing is published by the recipe; see the [evaluation notice](../../EVALUATION.md).

In a disposable graphical session, install the UAB, check library resolution inside the container, and run a startup/exit smoke with an isolated data directory:

```sh
app=io.github.hanhan666666.MQTTExplorerNext
ll-cli install ./dist/mqtt-explorer-next-0.1.0-x86_64.uab
ll-cli run "$app" -- /bin/sh -ec '
    executable=/opt/apps/io.github.hanhan666666.MQTTExplorerNext/files/bin/mqtt-explorer-next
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

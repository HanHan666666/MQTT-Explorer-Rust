# Slackware evaluation package

On an x86_64 Slackware packaging host with `makepkg`, `readelf`, and `xz`, run:

```sh
sh packaging/linux/slackware/package.sh STAGE VERSION OUTPUT_DIRECTORY
```

`STAGE` is the tree created by `packaging/linux/stage.sh` from the x86_64 glibc build. The command creates a `.txz` and refuses to overwrite an existing archive. Test installation and removal with Slackware's `installpkg` and `removepkg` in a disposable system, then run `mqtt-explorer-next --smoke-test --data-dir <fresh-temp-dir>` in a graphical session. Slackware's package manager does not resolve dependencies automatically: the target must provide the executable's glibc, X11/Wayland, font, Vulkan, D-Bus and other shared libraries, a working graphics driver, and a Secret Service for stored passwords.

The common glibc build may require glibc 2.36 or newer. Slackware 15.0's older glibc cannot be assumed compatible; use a sufficiently recent Slackware-current environment or rebuild against the intended target and verify its libraries. Packaging does not prove that either environment works. This archive is for local evaluation, subject to the distribution and third-party notice restrictions in `packaging/EVALUATION.md`.

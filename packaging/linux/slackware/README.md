# Slackware package

On an x86_64 Slackware packaging host with `makepkg`, `readelf`, and `xz`, run:

```sh
sh packaging/linux/slackware/package.sh STAGE VERSION OUTPUT_DIRECTORY
```

`STAGE` is the tree created by `packaging/linux/stage.sh` from the x86_64 glibc build. The command creates a `.txz` and refuses to overwrite an existing archive. Test installation and removal with Slackware's `installpkg` and `removepkg` in a disposable system, then run `mqtt-explorer-rust --smoke-test --data-dir <fresh-temp-dir>` in a graphical session. Slackware's package manager does not resolve dependencies automatically: the target must provide the executable's glibc, X11/Wayland, font, Vulkan, D-Bus and other shared libraries, a working graphics driver, and a Secret Service for stored passwords.

The common x86-64 executable targets glibc 2.17, but this package is checked only on Slackware-current. Do not assume Slackware 15.0 compatibility without testing its native libraries and graphics stack. This archive is for local evaluation, subject to the distribution and third-party notice restrictions in [the evaluation notice](../../EVALUATION.md).

To build and verify the release archive from a stage that includes the license
and generated notices, run this from the repository root on an x86-64 Docker
host:

```sh
mkdir -p dist/slackware
docker run --rm --platform linux/amd64 -v "$PWD:/source:ro" \
    -v "$PWD/dist/slackware:/output" -w /source \
    aclemons/slackware:current@sha256:44e7bce70e8a57bd8bab2d7314f6639c35222f923323c1cf68670eac1608998f \
    sh packaging/linux/slackware/ci.sh /source/dist/linux-stage 0.1.2 /output
```

The CI helper uses the pinned community Slackware-current image. It verifies the
upstream GPG signature and pinned SHA-256 of each dependency, with a cumulative
mirror fallback for packages displaced by updates to `-current`. The minimal
image lacks CA roots, so the helper builds a temporary TLS bundle from a signed,
hash-pinned CA package before fetching further dependencies over HTTPS.

The helper checks installation, compares the installed executable and documents
with the stage, checks linked libraries and `--version`, and verifies package
removal. It does not test graphical startup, upgrades, or application data.

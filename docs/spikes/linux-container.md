# Linux container build recipe

This recipe checks whether the desktop and its dependencies compile in a Debian Bookworm Linux container with the repository's pinned Rust 1.98.1 toolchain. From the repository root run:

```text
docker build --progress=plain -f scripts/Dockerfile.linux-check -t mqtt-explorer-rust-linux-check .
```

The image installs the native development packages used by CI and runs `cargo check --locked -p mqtt-explorer-rust --all-targets -j 4`. Its target directory is internal to the image and it does not mount or alter the host checkout. The Dockerfile-specific ignore file excludes Git metadata, host build outputs and local database files from the build context. Network access is needed to pull the base image, install packages and download locked crates. The image tag and OS package repositories are mutable, so record their resolved versions/digest with any result; the lockfile pins Rust dependencies, not OS packages.

The check image alone is a compile check: it does not link or start the application, test a desktop display, X11 or Wayland, verify input/clipboard/file dialogs/accessibility, or provide macOS evidence. Debian container success also does not establish compatibility with every Linux distribution. Record the command, date, image digest, environment and observed result separately; do not mark the Phase 0 platform gate complete from this check alone.

## Observed compile result

On 2026-11-16, the Docker build completed `cargo check --locked -p desktop --all-targets -j 4` successfully in a Debian Bookworm container using `rust:1.98.1-bookworm`. The resolved base image digest was `sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e`. The separate smoke result below covers linking and a bounded X11 lifecycle, with the stated limitations.

## Observed headless X11 smoke result

On 2026-11-16, the Debian Bookworm container built and linked the desktop binary with `cargo build --locked -p desktop -j 4` in approximately 1 minute 48 seconds. A container run using D-Bus, Xvfb and Mesa software Vulkan started the native binary with `--smoke-test` and exited with status 0; it produced no output. The smoke image recipe is [Dockerfile.linux-smoke](../../scripts/Dockerfile.linux-smoke). Its build argument permits using an existing linked image to avoid repeating the build; the observed run used that linked image.

A typical reproduction after building the check image is:

```text
docker build --progress=plain -f scripts/Dockerfile.linux-smoke -t mqtt-explorer-rust-linux-smoke .
docker run --rm mqtt-explorer-rust-linux-smoke
```

This is a headless X11 lifecycle check, not a visual or interactive review. It does not establish behavior on a physical Linux desktop, Wayland, IME, clipboard, file dialogs, accessibility, or interactive scrolling; macOS remains untested. The Phase 0 gate and ADR remain open.

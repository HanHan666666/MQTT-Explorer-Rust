# Desktop packaging

The [packaging workflow](../.github/workflows/packaging.yml) builds and checks the targets below. [GitHub Releases](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases) only accepts release packages from this workflow, not builds made on a developer's PC or VM. Its Actions artifacts are not automatically published. The [UOS Store handoff](uos/README.md) is separate from package builds.

## Workflow targets

| Target | Format | Recipe |
| --- | --- | --- |
| Windows x64 | Inno Setup installer and portable `.exe` | [Installer](windows/installer.ps1), [verification](windows/verify-installer.ps1) |
| macOS Intel and Apple Silicon | Separate `.dmg` images containing the `.app` | [DMG](macos/package.sh), [verification](macos/verify.sh) |
| Linux x86-64 and ARM64, glibc | `.tar.gz`, Debian `.deb`, Fedora `.rpm`, and `.AppImage` | [Native glibc 2.17 build](linux/build-glibc217.sh), [staging](linux/stage.sh), [archive and package recipes](linux/package.sh) |
| Linux LoongArch64, glibc | `*_loong64.deb` and `*-linux-loong64.tar.gz` | [glibc 2.36 cross-build](linux/loong64/build.sh), [QEMU checks](linux/ci.sh) |
| Deepin / Linyaps | `.uab` for `x86_64`, `arm64`, and `loong64` | [UAB build and verification](linux/linyaps/README.md) |
| Slackware-current x86-64 | `.txz` | [Slackware package](linux/slackware/README.md) |
| Nix x86-64 Linux | App-only Nix store export in `.tar.xz` | [Nix archive](linux/nix/README.md) |
| Linux x86-64 only, glibc | Arch `.pkg.tar.zst`, Void `.xbps` with repository index, and a standalone `.flatpak` bundle | [Arch](linux/arch/package.sh), [Void](linux/void/package.sh), [Flatpak](linux/flatpak/package.sh) |
| Alpine 3.23 x86-64, musl | Native `.apk` | [Alpine build and packaging](linux/alpine/README.md) |

A runnable package needs the target's desktop and graphics stack. Match the architecture and Linux libc; the glibc artifacts are not Alpine or Void musl builds. The older [Windows portable ZIP](windows/README.md) is a separate local recipe.

Every application package uses the original artwork in [`app.ico`](../apps/desktop/resources/app.ico). Windows embeds the ICO, Linux installs its unchanged PNG frame and uses it in the desktop entry, and macOS wraps that same PNG in the ICNS used by the app bundle and mounted disk image. No artwork is generated or resized. The package checks compare the icon bytes and verify the launcher references before release. A Linux tarball includes the icon and desktop entry; extracting it alone does not install them into the desktop menu.

The desktop [updater](../docs/UI.md#updates) consumes the existing per-user Windows installer, architecture-specific macOS DMGs, and `SHA256SUMS.txt` from an exact public release tag. Keep their filenames in sync with `apps/desktop/src/update/` when changing the [release publisher](../.github/scripts/publish-release.sh). Linux only links to the release page. No account token, additional update feed, or installer is required for the check.

## Native Linux executable compatibility

These baselines apply to the ELF executable inside the release tarball, not every package format or the desktop driver stack.

| Executable | Build baseline | Compatibility check |
| --- | --- | --- |
| x86-64 and ARM64 | glibc 2.17 (pinned manylinux2014 build images and signed CentOS archives) | Verify imported version nodes, then run `--version` with immediate binding in the build environment and from the tarball on Debian 9 and 10. |
| LoongArch64 | glibc 2.36 (pinned Rust CI cross-toolchain for the LP64D new-world ABI) | Rebuild the link-time libraries against the toolchain's sysroot, then verify the executable and run `--version` with the 2.36 loader under QEMU. Also install and check the DEB with Forky libraries under QEMU. |

On Debian 9, use the `.tar.gz` executable for the tested loader path. Each DEB declares the highest imported glibc version across its desktop and CLI executables. CI checks installation and loader compatibility of the x86-64/ARM64 DEBs on Debian 10; the test environment does not set the package's dependency floor. The AppImage outer runtime has its own glibc and FUSE requirements. An old system can install the DEB and load the executable but still lack the graphics support to open a window; use a compatible Vulkan or OpenGL driver and desktop compositor. No glibc or replacement system libraries are distributed with the native tarballs.

For AppImage, install the host's `libfuse3` shared library (on Debian 12: `libfuse3-3`) and the regular application runtime libraries. Give the file execute permission with `chmod +x FILE.AppImage`. Normal mounting also needs the system `fusermount3` helper and access to `/dev/fuse`; `./FILE.AppImage --appimage-extract-and-run` does not need the mount device or helper. See [AppImage runtime build and notices](linux/appimage/README.md).

### Experimental LoongArch ABI 1.0 (UOS V20)

The [upstream Rust LoongArch GNU target](https://doc.rust-lang.org/rustc/platform-support/loongarch-linux.html) starts at glibc 2.36. UOS V20 systems using the older ABI require a separate build against glibc 2.28. The two builds use different loaders and Debian architecture names: `/lib64/ld.so.1` with `loongarch64` for ABI 1.0, and `/lib64/ld-linux-loongarch-lp64d.so.1` with `loong64` for the upstream ABI. Do not relabel one as the other.

In a disposable Debian Forky x86-64 builder, install the workspace Cargo 1.98.1 and `build-essential bison ca-certificates cmake curl jq meson ninja-build pkgconf python3 xz-utils`. Run from the source root with an existing `dist` directory:

```sh
bash packaging/linux/loong64/build-abi1.sh dist/loongarch64-abi1
```

The recipe keeps the locked crate graph and uses a pinned Loongnix Rust compiler and standard library for ABI 1.0. It checks the loader, object ABI and imported glibc symbols for both executables before building the `*_loongarch64.deb` and `*-linux-loongarch64.tar.gz`. `LOONGARCH_SOURCE_CACHE` can point to a local directory of exact upstream archives; checksums are verified with or without it. Cargo uses its own dependency cache. Set `THIRD_PARTY_NOTICES` to the generated notices file when available.

These packages are for evaluation only and are not collected by the release or UOS handoff workflows. Verify dependency resolution and launch of the installed DEB on a UOS V20 LoongArch system before adding it to the store pipeline. The Linyaps package retains its new-world base and does not target UOS V20's ABI 1.0.

## Publishing a tested build

Review the notices, then make sure `master` contains the intended release commit, a new workspace version in `Cargo.toml`, and a matching `## vMAJOR.MINOR.PATCH` section in [CHANGELOG.md](../CHANGELOG.md). The publisher includes that section in the GitHub release notes. Dispatch **Publish tested desktop release** from GitHub Actions on `master`, or run:

```sh
gh workflow run release.yml --ref master
```

Pushes and pull requests do not run **Desktop validation** or **Desktop packaging**. The release workflow runs both automatically for its selected `master` commit and publishes only after both succeed. No run IDs are needed. The publisher takes artifacts from that release run, checks their contents and SHA-256 digests, creates a GitHub draft, verifies the uploaded assets, and tags the tested commit before publication. It refuses to modify existing releases or tags. If publication fails after creating a draft, inspect that draft and any tag before retrying. Once the release is public, GitHub requests a separate Gitea run to update the existing UOS drafts. The store drafts are not submitted for review. A failed request or store job does not fail GitHub publication.

## What the smoke checks cover

The checks exercise the package on its runner or container: install, mount, or extract it as appropriate, then check version or startup and exit, depending on the job. The ARM64 Debian, RPM and AppImage checks run natively; the LoongArch64 checks run the CLI version under QEMU. Linux graphical smoke uses Xvfb on x86-64; AppImage CI uses extraction, not FUSE mounting. The UAB verifier checks architecture, metadata, bundle integrity and the embedded executable. See [observed validation results](../docs/VALIDATION.md) for what has actually run.

Before claiming desktop compatibility, test the installed package on the target desktop. Check real Wayland sessions and supported GPUs; connect, publish, receive, and reconnect against a [disposable MQTT broker](../scripts/mqtt-fixture/README.md); verify saved passwords through the native vault across launches and exercise native file pickers and sandbox portals. Startup smoke does not establish Windows signing, macOS Developer ID signing or notarization, or trusted package signatures. Use a fresh `--data-dir` for evaluation; never test against an existing user profile or broker.

## Local and deferred formats

- **Gentoo, Guix, and Snap:** [Gentoo](linux/gentoo/README.md) and [Guix](linux/guix/README.md) are deferred; Snap remains research only.

## Licensing and future catalogs

The project's original work is under [CC BY-ND 4.0](../LICENSE); third-party components retain their own licenses. [Generate and review third-party notices](licenses/README.md) before distribution. Catalogs that require a free or open-source software license may not accept a NoDerivatives license. Check each catalog's current eligibility and distribution terms before proposing a submission.

Other store and catalog entry points (not submissions):

- **Windows:** [Microsoft Store](https://learn.microsoft.com/en-us/windows/apps/publish/get-started) and [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/package/).
- **macOS:** [Mac App Store](https://developer.apple.com/app-store/submitting/) and [Homebrew Cask](https://docs.brew.sh/Acceptable-Casks).
- **Linux stores and catalogs:** [Linyaps Store](https://linyaps.org.cn/en/guide/publishing/uab.html), [Deepin App Store](https://www.deepin.org/en/deliver-applications/), [Snap Store](https://snapcraft.io/docs/releasing-your-app/), and [AppImageHub](https://github.com/AppImage/appimage.github.io).
- **Distribution repositories and recipe catalogs:** [Debian](https://mentors.debian.net/intro-maintainers/), [Fedora](https://docs.fedoraproject.org/en-US/package-maintainers/Joining_the_Package_Maintainers/), [openSUSE Build Service](https://build.opensuse.org/), [AUR](https://wiki.archlinux.org/title/AUR_submission_guidelines), [Nixpkgs](https://github.com/NixOS/nixpkgs/blob/master/CONTRIBUTING.md), [Alpine aports](https://gitlab.alpinelinux.org/alpine/aports), [Void Packages](https://github.com/void-linux/void-packages), [SlackBuilds.org](https://www.slackbuilds.org/guidelines/), [Gentoo](https://wiki.gentoo.org/wiki/Project:GURU), and [Guix](https://guix.gnu.org/manual/en/html_node/Contributing.html).
- **[Flathub](https://docs.flathub.org/docs/for-app-authors/submission):** the standalone bundle is not a submission. [Flathub's policy](https://docs.flathub.org/docs/for-app-authors/requirements#generative-ai-policy) prohibits AI-generated or AI-assisted manifests; any future submission would need a human-written manifest, a human submitter, and disclosure of other included AI-generated material as required.

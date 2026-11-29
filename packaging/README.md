# Desktop packaging

The [packaging workflow](../.github/workflows/packaging.yml) builds and checks the targets below. [GitHub Releases](https://github.com/HanHan666666/MQTT-Explorer-Next/releases) only accepts release packages from this workflow, not builds made on a developer's PC or VM. Its Actions artifacts are not automatically published. No store or distribution repository submission is part of this work.

## Workflow targets

| Target | Format | Recipe |
| --- | --- | --- |
| Windows x64 | Inno Setup installer and portable `.exe` | [Installer](windows/installer.ps1), [verification](windows/verify-installer.ps1) |
| macOS Intel and Apple Silicon | Separate `.dmg` images containing the `.app` | [DMG](macos/package.sh), [verification](macos/verify.sh) |
| Linux x86-64 and ARM64, glibc | `.tar.gz`, Debian `.deb`, Fedora `.rpm`, and `.AppImage` | [Native Bookworm build](linux/build-bookworm.sh), [staging](linux/stage.sh), [archive and package recipes](linux/package.sh) |
| Linux LoongArch64, glibc | `*_loong64.deb` and `*-linux-loong64.tar.gz` | [Debian Forky cross-build](linux/build-loong64.sh), [QEMU checks](linux/ci.sh) |
| Deepin / Linyaps | `.uab` for `x86_64`, `arm64`, and `loong64` | [UAB build and verification](linux/linyaps/README.md) |
| Slackware-current x86-64 | `.txz` | [Slackware package](linux/slackware/README.md) |
| Nix x86-64 Linux | App-only Nix store export in `.tar.xz` | [Nix archive](linux/nix/README.md) |
| Linux x86-64 only, glibc | Arch `.pkg.tar.zst`, Void `.xbps` with repository index, and a standalone `.flatpak` bundle | [Arch](linux/arch/package.sh), [Void](linux/void/package.sh), [Flatpak](linux/flatpak/package.sh) |
| Alpine 3.23 x86-64, musl | Native `.apk` | [Alpine build and packaging](linux/alpine/README.md) |

A runnable package needs the target's desktop and graphics stack. Match the architecture and Linux libc; the glibc artifacts are not Alpine or Void musl builds. Debian 12 is the build baseline for x86-64 and ARM64; the LoongArch64 build is checked with Debian Forky libraries, not with Debian 12 or on physical LoongArch hardware. The older [Windows portable ZIP](windows/README.md) is a separate local recipe.

For AppImage, install the host's `libfuse3` shared library (on Debian 12: `libfuse3-3`) and the regular application runtime libraries. Give the file execute permission with `chmod +x FILE.AppImage`. Normal mounting also needs the system `fusermount3` helper and access to `/dev/fuse`; `./FILE.AppImage --appimage-extract-and-run` does not need the mount device or helper. See [AppImage runtime build and notices](linux/appimage/README.md).

## Publishing a tested build

After reviewing the notices and getting successful **Desktop validation** and **Desktop packaging** push runs for the same `master` commit, dispatch the [release workflow](../.github/workflows/release.yml):

```sh
gh workflow run release.yml --ref master -f validation_run=VALIDATION_RUN_ID -f packaging_run=PACKAGING_RUN_ID
```

For a new release, the workflow checks the run provenance, required artifact contents, and SHA-256 digests. It creates a draft for the version in the tested commit, checks the uploaded assets, and tags the tested commit before publication. If publication fails after creating a draft, inspect that draft and any tag before retrying. No package store is contacted.

For an existing release, pass `-f linux_supplement=true` to append the multi-architecture downloads, or `-f linux_extras=true` for the UAB, Slackware, and Nix downloads. The tested application source must match the existing tag. The workflow reuses identical uploads on retry, refuses unexpected asset changes, and never moves the tag. The `v0.1.0` extras migration can replace only the three known local packages and their checksum file, identified by their original SHA-256 digests.

## What the smoke checks cover

The checks exercise the package on its runner or container: install, mount, or extract it as appropriate, then check version or startup and exit, depending on the job. The ARM64 Debian, RPM and AppImage checks run natively; the LoongArch64 checks run the CLI version under QEMU. Linux graphical smoke uses Xvfb on x86-64; AppImage CI uses extraction, not FUSE mounting. The UAB verifier checks architecture, metadata, bundle integrity and the embedded executable. See [observed validation results](../docs/VALIDATION.md) for what has actually run.

Before claiming desktop compatibility, test the installed package on the target desktop. Check real Wayland sessions and supported GPUs; connect, publish, receive, and reconnect against a [disposable MQTT broker](../scripts/mqtt-fixture/README.md); verify saved passwords through the native vault across launches and exercise native file pickers and sandbox portals. Separately verify that upgrades and uninstall preserve profiles and history as documented. Startup smoke does not establish Windows signing, macOS Developer ID signing or notarization, or trusted package signatures. Use a fresh `--data-dir` for evaluation; never test against an existing user profile or broker.

## Local and deferred formats

- **Gentoo, Guix, and Snap:** [Gentoo](linux/gentoo/README.md) and [Guix](linux/guix/README.md) are deferred; Snap remains research only.

## Licensing and future catalogs

The project's original work is under [CC BY-ND 4.0](../LICENSE); third-party components retain their own licenses. [Generate and review third-party notices](licenses/README.md) before distribution. Catalogs that require a free or open-source software license may not accept a NoDerivatives license. Check each catalog's current eligibility and distribution terms before proposing a submission.

Future store and catalog entry points (not submissions):

- **Windows:** [Microsoft Store](https://learn.microsoft.com/en-us/windows/apps/publish/get-started) and [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/package/).
- **macOS:** [Mac App Store](https://developer.apple.com/app-store/submitting/) and [Homebrew Cask](https://docs.brew.sh/Acceptable-Casks).
- **Linux stores and catalogs:** [Linyaps Store](https://linyaps.org.cn/en/guide/publishing/uab.html), [Deepin App Store](https://www.deepin.org/en/deliver-applications/), [Snap Store](https://snapcraft.io/docs/releasing-your-app/), and [AppImageHub](https://github.com/AppImage/appimage.github.io).
- **Distribution repositories and recipe catalogs:** [Debian](https://mentors.debian.net/intro-maintainers/), [Fedora](https://docs.fedoraproject.org/en-US/package-maintainers/Joining_the_Package_Maintainers/), [openSUSE Build Service](https://build.opensuse.org/), [AUR](https://wiki.archlinux.org/title/AUR_submission_guidelines), [Nixpkgs](https://github.com/NixOS/nixpkgs/blob/master/CONTRIBUTING.md), [Alpine aports](https://gitlab.alpinelinux.org/alpine/aports), [Void Packages](https://github.com/void-linux/void-packages), [SlackBuilds.org](https://www.slackbuilds.org/guidelines/), [Gentoo](https://wiki.gentoo.org/wiki/Project:GURU), and [Guix](https://guix.gnu.org/manual/en/html_node/Contributing.html).
- **[Flathub](https://docs.flathub.org/docs/for-app-authors/submission):** the standalone bundle is not a submission. [Flathub's policy](https://docs.flathub.org/docs/for-app-authors/requirements#generative-ai-policy) prohibits AI-generated or AI-assisted manifests; any future submission would need a human-written manifest, a human submitter, and disclosure of other included AI-generated material as required.

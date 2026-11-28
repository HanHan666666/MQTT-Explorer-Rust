# Desktop packaging

The [packaging workflow](../.github/workflows/packaging.yml) builds and checks the targets below. Its Actions artifacts are not a public release. Public downloads go on [GitHub Releases](https://github.com/HanHan666666/MQTT-Explorer-Next/releases) only after the checks and distribution review pass. No store or distribution repository submission is part of this work.

## Workflow targets

| Target | Format | Recipe |
| --- | --- | --- |
| Windows x64 | Inno Setup installer and portable `.exe` | [Installer](windows/installer.ps1), [verification](windows/verify-installer.ps1) |
| macOS Intel and Apple Silicon | Separate `.dmg` images containing the `.app` | [DMG](macos/package.sh), [verification](macos/verify.sh) |
| Linux x86-64, glibc | `.tar.gz`, Debian `.deb`, Fedora `.rpm`, Arch `.pkg.tar.zst`, Void `.xbps` with repository index, and a standalone `.flatpak` bundle | [Bookworm build](linux/build-bookworm.sh), [staging](linux/stage.sh), [tar/DEB/RPM](linux/package.sh), [Arch](linux/arch/package.sh), [Void](linux/void/package.sh), [Flatpak](linux/flatpak/package.sh) |
| Alpine 3.23 x86-64, musl | Native `.apk` | [Alpine build and packaging](linux/alpine/README.md) |

A runnable package needs the target's desktop and graphics stack. Match the architecture and Linux libc; the glibc artifacts are not Alpine or Void musl builds. The older [Windows portable ZIP](windows/README.md) is a separate local recipe.

## Publishing a tested build

After reviewing the notices and getting successful **Desktop validation** and **Desktop packaging** push runs for the same `master` commit, dispatch the [release workflow](../.github/workflows/release.yml):

```sh
gh workflow run release.yml --ref master -f validation_run=VALIDATION_RUN_ID -f packaging_run=PACKAGING_RUN_ID
```

The workflow checks the run provenance, artifact contents and SHA-256 digests, and uses the version in the tested commit. It uploads a draft first, checks the uploaded assets, and creates the version tag at the tested commit before publication. It never overwrites an existing tag or release. If publication fails after creating a draft, inspect that draft and any tag before retrying. No package store is contacted.

## What the smoke checks cover

The checks exercise the package on the listed runner or container: install, mount, or extract it as appropriate, then check version or startup and exit, depending on the job. Linux graphical smoke uses Xvfb; the Void CI check currently verifies installation and version. See [observed validation results](../docs/VALIDATION.md) for what has actually run.

Before claiming desktop compatibility, test the installed package on the target desktop. Check real Wayland sessions and supported GPUs; connect, publish, receive, and reconnect against a [disposable MQTT broker](../scripts/mqtt-fixture/README.md); verify saved passwords through the native vault across launches and exercise native file pickers and sandbox portals. Separately verify that upgrades and uninstall preserve profiles and history as documented. Startup smoke does not establish Windows signing, macOS Developer ID signing or notarization, or trusted package signatures. Use a fresh `--data-dir` for evaluation; never test against an existing user profile or broker.

## Local and deferred formats

- **AppImage:** the workflow tests an [evaluation build](linux/appimage/tools.sh) in extract-and-run mode. Keep it out of public releases until the pinned type-2 runtime's applicable GPL/LGPL source and notice obligations are reviewed and met. This test does not validate FUSE mounting on a target desktop.
- **Linyaps (Deepin):** a [local UAB recipe](linux/linyaps/README.md) is available. VM validation and hosted CI integration are separate from the current release workflow.
- **Slackware and Nix:** local [Slackware `.txz`](linux/slackware/README.md) and [Nix derivation](linux/nix/README.md) recipes, not workflow release targets. [Gentoo](linux/gentoo/README.md) and [Guix](linux/guix/README.md) are deferred. Snap remains research only.

## Licensing and future catalogs

The project's original work is under [CC BY-ND 4.0](../LICENSE); third-party components retain their own licenses. [Generate and review third-party notices](licenses/README.md) before distribution. Catalogs that require a free or open-source software license may not accept a NoDerivatives license. Check each catalog's current eligibility and distribution terms before proposing a submission.

Future store and catalog entry points (not submissions):

- **Windows:** [Microsoft Store](https://learn.microsoft.com/en-us/windows/apps/publish/get-started) and [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/package/).
- **macOS:** [Mac App Store](https://developer.apple.com/app-store/submitting/) and [Homebrew Cask](https://docs.brew.sh/Acceptable-Casks).
- **Linux stores and catalogs:** [Linyaps Store](https://linyaps.org.cn/en/guide/publishing/uab.html), [Deepin App Store](https://www.deepin.org/en/deliver-applications/), [Snap Store](https://snapcraft.io/docs/releasing-your-app/), and [AppImageHub](https://github.com/AppImage/appimage.github.io).
- **Distribution repositories and recipe catalogs:** [Debian](https://mentors.debian.net/intro-maintainers/), [Fedora](https://docs.fedoraproject.org/en-US/package-maintainers/Joining_the_Package_Maintainers/), [openSUSE Build Service](https://build.opensuse.org/), [AUR](https://wiki.archlinux.org/title/AUR_submission_guidelines), [Nixpkgs](https://github.com/NixOS/nixpkgs/blob/master/CONTRIBUTING.md), [Alpine aports](https://gitlab.alpinelinux.org/alpine/aports), [Void Packages](https://github.com/void-linux/void-packages), [SlackBuilds.org](https://www.slackbuilds.org/guidelines/), [Gentoo](https://wiki.gentoo.org/wiki/Project:GURU), and [Guix](https://guix.gnu.org/manual/en/html_node/Contributing.html).
- **[Flathub](https://docs.flathub.org/docs/for-app-authors/submission):** the standalone bundle is not a submission. [Flathub's policy](https://docs.flathub.org/docs/for-app-authors/requirements#generative-ai-policy) prohibits AI-generated or AI-assisted manifests; any future submission would need a human-written manifest, a human submitter, and disclosure of other included AI-generated material as required.

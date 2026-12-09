# UOS Store handoff

[Publish a tested GitHub release](../README.md#publishing-a-tested-build) as usual. Only after the stable release is public, GitHub dispatches [the store workflow](../../.gitea/workflows/uos-store.yml) on the Gitea repository's `master`. It passes the exact release tag, source commit and manifest SHA-256. Dispatch confirms only that Gitea queued a run. Gitea updates the two existing store drafts without submitting them for review. Its outcome does not block GitHub publication. Ordinary builds and GitHub drafts or prereleases do not contact the store.

The Gitea job rechecks the public tag and verifies the manifest and all six downloads. The three Linyaps `.uab` files are uploaded as built. The three DEBs are repacked for the [store layout](https://www.deepin.org/en/app-store-submission-listing-guide/): a separate lowercase reverse-DNS package ID, a four-component version, and installation under `/opt/apps/<appid>/`. The ELF binaries and dependencies are preserved. Repacking checks the ABI of both executables and rejects a `libc6` dependency that does not match their highest imported glibc version. The GCC runtime remains `libgcc1 | libgcc-s1` on x86-64 and ARM64, and `libgcc-s1` on new-world `loong64`. Do not repack and resubmit an unchanged GitHub tag after a failed review. New-world `loong64` is not the old `loongarch64` UOS V20 ABI.

Each format has its own listing for x86-64, ARM64 and LoongArch64. The workflow selects the store's available system lines and baselines for each package family and architecture, leaves the exclusion lists empty, and selects both release regions. These are store selections, not a claim that every system has been tested. The drafts retain the existing screenshots and add English listing copy for the international region.

For the x86-64 UOS V20 rejection reporting glibc 2.28, use `linuxdeepin/apricot:v20.8-compatible` (the image identifies itself as Deepin 20.9 and has `libgcc1`) as a closer dependency check than `linuxdeepin/deepin:23` (glibc 2.38). Neither image is UOS V20 Professional. Also install and start the final store-layout DEB in a disposable Debian 10 or Deepin 20.9 userland with a compatible display compositor. [`verify-buster-deb.sh`](../linux/verify-buster-deb.sh) accepts the store DEB and, with `--wayland` and an absolute mounted `WAYLAND_DISPLAY` socket, checks window rendering with Debian's archived Mesa backports. Verify the native UOS desktop and the actual architecture before claiming UOS compatibility.

## Setup

- Deploy `master` to both GitHub and Gitea. When changing the store workflow or its scripts/listing assets, update Gitea `master` as well. The two repositories do not need matching heads to submit an existing GitHub release.
- In GitHub Actions, set repository variable `GITEA_UOS_API_REPO` to the Gitea repository API URL ending in `/api/v1/repos/wuhan/MQTT-Explorer-Rust`. Set `GITEA_UOS_TOKEN` as a secret with Gitea repository write scope and permission to dispatch Actions on that repo. Prefer a dedicated Gitea actor limited to this repository.
- In Gitea Actions, set `APPSTORE_USERNAME` and `APPSTORE_PASSWORD` as secrets for the developer account. Never add these to GitHub or pass them in dispatch inputs. Restrict Gitea workflow write access and use a trusted Linux runner with the `ubuntu-24.04` label, Node 24, apt access, and network access to GitHub, the Gitea uploader repository, PyPI and UnionTech.
- The runner extracts the unchanged 256×256 PNG frame from the checked-in [Windows ICO](../../apps/desktop/resources/app.ico). There is no icon secret or generated fallback. See the [image attribution](../../apps/desktop/resources/ICON-NOTICE.txt).

## Check or retry an existing release

Dispatch a read-only run using the exact release tag:

```sh
gh workflow run uos-store-dispatch.yml --ref master -f release_tag=v0.1.3
```

If the drafts already contain this version, the read-only run verifies their stored package digests and listing metadata. Otherwise it verifies the proposed save payload. To update the existing drafts manually after validation, add `-f save_draft=true`. Do not rerun the GitHub release publisher for an existing tag. The workflow does not change an in-review or published revision. If the portal has no editable draft, create one there first. After a partial or ambiguous save, inspect both drafts before retrying. Use the UOS developer portal to submit each verified draft for review.

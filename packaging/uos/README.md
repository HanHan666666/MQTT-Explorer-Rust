# UOS Store handoff

[Publish a tested GitHub release](../README.md#publishing-a-tested-build) as usual. Only after the stable release is public, GitHub dispatches [the store workflow](../../.gitea/workflows/uos-store.yml) on the Gitea repository's `master`. It passes the exact release tag, source commit and manifest SHA-256. Dispatch confirms Gitea queued a run, not that it uploaded anything. Gitea runs independently; failures do not block GitHub publication. Ordinary builds, drafts and prereleases do not submit to the store.

The Gitea job rechecks the public tag and verifies the manifest and all six downloads. The three Linyaps `.uab` files are uploaded as built. The three DEBs are repacked for the [store layout](https://www.deepin.org/en/app-store-submission-listing-guide/): a separate lowercase reverse-DNS package ID, a four-component version, and installation under `/opt/apps/<appid>/`. The original ELF file and dependency fields are preserved. This does not change the native DEBs published on GitHub. Each format has its own listing for x86-64, ARM64 and LoongArch64; both target UOS Professional V25 (2502). The listing uses three existing README captures exported as 1200×800 PNGs, an original icon and a Chinese description.

## Setup

- Deploy `master` to both GitHub and Gitea. When changing the store workflow or its scripts/listing assets, update Gitea `master` as well. The two repositories do not need matching heads to submit an existing GitHub release.
- In GitHub Actions, set repository variable `GITEA_UOS_API_REPO` to the Gitea repository API URL ending in `/api/v1/repos/wuhan/MQTT-Explorer-Rust`. Set `GITEA_UOS_TOKEN` as a secret with Gitea repository write scope and permission to dispatch Actions on that repo. Prefer a dedicated Gitea actor limited to this repository.
- In Gitea Actions, set `APPSTORE_USERNAME` and `APPSTORE_PASSWORD` as secrets for the developer account. Never add these to GitHub or pass them in dispatch inputs. Restrict Gitea workflow write access and use a trusted Linux runner with the `ubuntu-24.04` label, Node 24, apt access, and network access to GitHub, the Gitea uploader repository, PyPI and UnionTech.

## Check or retry an existing release

Dispatch a read-only run using the exact release tag:

```sh
gh workflow run uos-store-dispatch.yml --ref master -f release_tag=v0.1.2
```

Check the result in Gitea Actions. To submit the specified release for review after validation, add `-f submit=true`. Do not rerun the GitHub release publisher for an existing tag. The Gitea runner serializes store jobs; if a queued run is superseded, dispatch that exact release again only if still needed. A matching recorded version is not submitted again. The workflow does not withdraw an in-review version; after any rejection, partial readback or ambiguous submission, inspect the developer portal before retrying. A Gitea submit result means the store recorded the three architectures, not that the store approved or listed the app.

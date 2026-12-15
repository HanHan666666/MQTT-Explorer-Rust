"""Dispatch store work without sending store credentials to GitHub."""

import json
import os
import re
from urllib.error import HTTPError, URLError
from urllib.parse import urlsplit
from urllib.request import Request, build_opener

from release_assets import MANIFEST, NoRedirect, asset_digests, packages_for, published_release


def dispatch(api, token, tag, sha, save_draft, github_token, submit_review="false"):
    parsed = urlsplit(api)
    if (
        parsed.scheme != "https" or not parsed.hostname or parsed.username is not None
        or parsed.query or parsed.fragment or not re.search(r"/api/v1/repos/[^/]+/[^/]+$", parsed.path)
    ):
        raise ValueError("Set GITEA_UOS_API_REPO to the HTTPS API URL of the Gitea repository.")
    if not token:
        raise ValueError("The GITEA_UOS_TOKEN Actions secret is not set.")
    if save_draft not in ("true", "false") or submit_review not in ("true", "false"):
        raise ValueError("Invalid store operation flag.")
    if save_draft == submit_review == "true":
        raise ValueError("Choose either draft save or review submission.")

    sha, release = published_release(tag, sha, github_token)
    names = [package.filename for package in packages_for(tag)]
    digest = asset_digests(release, [MANIFEST, *names])[MANIFEST]
    request = Request(
        f"{api}/actions/workflows/uos-store.yml/dispatches?return_run_details=true",
        data=json.dumps({
            "ref": "refs/heads/master",
            "inputs": {"release_tag": tag, "source_sha": sha, "save_draft": save_draft,
                       "submit_review": submit_review, "manifest_sha256": digest},
        }).encode("utf-8"),
        headers={"Authorization": f"token {token}", "Content-Type": "application/json"},
        method="POST",
    )
    try:
        with build_opener(NoRedirect()).open(request, timeout=20) as response:
            if response.status == 204:
                return f"Gitea accepted {tag}; it did not return a run ID."
            run_id = json.load(response).get("workflow_run_id")
            if response.status != 200 or type(run_id) is not int or run_id <= 0:
                raise ValueError("Gitea did not return a valid dispatch receipt. Inspect Gitea before retrying.")
        return f"Gitea accepted {tag} as run #{run_id}. Check Gitea for the store result."
    except HTTPError as error:
        raise ValueError(f"Gitea dispatch returned HTTP {error.code}. Inspect Gitea before retrying.") from None
    except (OSError, URLError) as error:
        raise ValueError(f"Gitea dispatch receipt unavailable ({type(error).__name__}). Inspect Gitea before retrying.") from None


if __name__ == "__main__":
    try:
        result = dispatch(
            os.environ.get("GITEA_UOS_API_REPO", ""),
            os.environ.get("GITEA_UOS_TOKEN", ""),
            os.environ["RELEASE_TAG"],
            os.environ.get("RELEASE_SHA", ""),
            os.environ["UOS_SAVE_DRAFT"],
            os.environ.get("GH_TOKEN", ""),
            os.environ.get("UOS_SUBMIT_REVIEW", "false"),
        )
    except (KeyError, OSError, ValueError) as error:
        print(f"::warning::UOS Store handoff failed: {error}")
        raise SystemExit(1) from None
    print(result)

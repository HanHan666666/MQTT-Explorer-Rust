"""Fetch only the verified DEB/UAB assets of an exact public GitHub release."""

import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from urllib.error import URLError
from urllib.request import HTTPRedirectHandler, Request, build_opener, urlopen


REPO = "HanHan666666/MQTT-Explorer-Rust"
PROJECT = f"https://github.com/{REPO}"
API = f"https://api.github.com/repos/{REPO}"
TAG_PATTERN = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
SHA_PATTERN = re.compile(r"[0-9a-f]{40}")
SHA256_PATTERN = re.compile(r"[0-9a-f]{64}")
MANIFEST = "SHA256SUMS.txt"


@dataclass(frozen=True)
class Package:
    family: str
    format: str
    name: str
    version: str
    arch: str
    filename: str

    @property
    def store_filename(self):
        if self.family == "deb":
            return f"{self.name}_{self.version}_{self.arch}.deb"
        return self.filename


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, msg, headers, newurl):
        return None


def release_version(tag):
    if not TAG_PATTERN.fullmatch(tag):
        raise ValueError("Expected an exact vMAJOR.MINOR.PATCH release tag.")
    return tag[1:]


def packages_for(tag):
    version = release_version(tag)
    slug = "mqtt-explorer-rust"
    deb_name = "io.github.hanhan666666.mqttexplorerrust.native"
    uab_name = "io.github.hanhan666666.MQTTExplorerRust"
    return (
        *(
            Package("deb", "deb", deb_name, f"{version}.0", arch, f"{slug}_{version}_{arch}.deb")
            for arch in ("amd64", "arm64", "loong64")
        ),
        *(
            Package("linglong", "uab", uab_name, f"{version}.0", arch, f"{slug}-{version}-{suffix}.uab")
            for arch, suffix in (("amd64", "x86_64"), ("arm64", "arm64"), ("loong64", "loong64"))
        ),
    )


def get_json(path, token):
    request = Request(f"{API}/{path}", headers={
        "Accept": "application/vnd.github+json",
        "Authorization": f"Bearer {token}",
        "User-Agent": "MQTT-Explorer-Rust-UOS",
    })
    with build_opener(NoRedirect()).open(request, timeout=30) as response:
        return json.load(response)


def published_release(tag, expected_sha, token):
    release_version(tag)
    if expected_sha and not SHA_PATTERN.fullmatch(expected_sha):
        raise ValueError("Expected a 40-character GitHub source SHA.")
    if not token:
        raise ValueError("The GitHub job token is required to verify release metadata.")
    release = get_json(f"releases/tags/{tag}", token)
    if release["tag_name"] != tag or release["draft"] or release["prerelease"] or not release["published_at"]:
        raise ValueError(f"{tag} is not a published stable GitHub release.")
    ref = get_json(f"git/ref/tags/{tag}", token)
    obj = ref["object"]
    sha = obj["sha"]
    if obj["type"] != "commit" or not SHA_PATTERN.fullmatch(sha) or release["target_commitish"] != sha:
        raise ValueError(f"{tag} does not identify the tested release commit.")
    if expected_sha and expected_sha != sha:
        raise ValueError(f"{tag} does not point to the supplied GitHub commit.")
    return sha, release


def asset_digests(release, names):
    rows = release["assets"]
    digests = {}
    for name in names:
        matches = [row for row in rows if row["name"] == name]
        if len(matches) != 1 or matches[0]["state"] != "uploaded":
            raise ValueError(f"Expected one uploaded GitHub asset: {name}")
        digest = matches[0].get("digest") or ""
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", digest):
            raise ValueError(f"GitHub asset has no SHA-256 digest: {name}")
        digests[name] = digest.removeprefix("sha256:")
    return digests


def manifest_digests(manifest):
    digests = {}
    for line in manifest.splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9_.+-]+)", line)
        if not match or match[2] in digests:
            raise ValueError(f"Invalid or duplicate entry in {MANIFEST}.")
        digests[match[2]] = match[1]
    return digests


def download(tag, path, digest):
    request = Request(f"{PROJECT}/releases/download/{tag}/{path.name}", headers={"User-Agent": "MQTT-Explorer-Rust-UOS"})
    with urlopen(request, timeout=60) as response, path.open("xb") as file:
        shutil.copyfileobj(response, file)
    with path.open("rb") as file:
        if hashlib.file_digest(file, "sha256").hexdigest() != digest:
            raise ValueError(f"Downloaded asset has a different SHA-256 digest: {path.name}")


def verify_tag(tag, sha):
    ref = f"refs/tags/{tag}"
    actual = subprocess.run(
        ["git", "ls-remote", "--exit-code", "--refs", f"{PROJECT}.git", ref],
        check=True, capture_output=True, text=True, timeout=30,
        env={**os.environ, "GIT_TERMINAL_PROMPT": "0"},
    )
    if actual.stdout.strip() != f"{sha}\t{ref}":
        raise ValueError(f"The public GitHub tag {tag} does not point to the supplied commit.")


def prepare(tag, sha, manifest_sha, output):
    names = [package.filename for package in packages_for(tag)]
    if not SHA_PATTERN.fullmatch(sha):
        raise ValueError("Store intake requires the verified GitHub source SHA.")
    if not SHA256_PATTERN.fullmatch(manifest_sha):
        raise ValueError("Store intake requires the verified GitHub manifest SHA-256.")
    verify_tag(tag, sha)
    output.mkdir()
    download(tag, output / MANIFEST, manifest_sha)
    manifest = manifest_digests((output / MANIFEST).read_text(encoding="ascii"))
    missing = set(names).difference(manifest)
    if missing:
        raise ValueError(f"Missing entries in {MANIFEST}: {', '.join(sorted(missing))}")
    for name in names:
        download(tag, output / name, manifest[name])
    print(f"Verified {len(names)} assets for GitHub release {tag} at {sha}.")


if __name__ == "__main__":
    try:
        prepare(
            os.environ["RELEASE_TAG"], os.environ["RELEASE_SHA"], os.environ["RELEASE_MANIFEST_SHA256"],
            Path(sys.argv[1]),
        )
    except (KeyError, OSError, subprocess.SubprocessError, URLError, ValueError) as error:
        raise SystemExit(f"GitHub release intake failed: {error}") from None

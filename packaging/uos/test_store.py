import hashlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch
from urllib.error import HTTPError

import dispatch
import release_assets
import submit


TAG = "v0.1.2"
SHA = "a" * 40
DIGEST = "b" * 64
API = "https://gitea.example.invalid/gitea/api/v1/repos/owner/project"


def release():
    files = [release_assets.MANIFEST, *(package.filename for package in release_assets.packages_for(TAG))]
    return {"assets": [{"name": name, "digest": f"sha256:{DIGEST}", "state": "uploaded"} for name in files]}


class DispatchTests(unittest.TestCase):
    @patch.object(dispatch, "published_release", return_value=(SHA, release()))
    @patch.object(dispatch, "build_opener")
    def test_dispatch_carries_verified_tag_commit_and_manifest(self, build_opener, check_release):
        response = io.BytesIO(b'{"workflow_run_id":12}')
        response.status = 200
        opener = build_opener.return_value
        opener.open.return_value = response

        result = dispatch.dispatch(API, "gitea-pat", TAG, "", "false", "github-token")

        request = opener.open.call_args.args[0]
        self.assertEqual(request.get_method(), "POST")
        self.assertEqual(request.get_header("Authorization"), "token gitea-pat")
        self.assertEqual(request.full_url, f"{API}/actions/workflows/uos-store.yml/dispatches?return_run_details=true")
        self.assertEqual(json.loads(request.data), {
            "ref": "refs/heads/master",
            "inputs": {"release_tag": TAG, "source_sha": SHA, "manifest_sha256": DIGEST, "submit": "false"},
        })
        self.assertIn("run #12", result)
        check_release.assert_called_once_with(TAG, "", "github-token")

    @patch.object(dispatch, "published_release", return_value=(SHA, release()))
    @patch.object(dispatch, "build_opener")
    def test_failed_dispatch_is_not_retried(self, build_opener, _check_release):
        opener = build_opener.return_value
        opener.open.side_effect = HTTPError(API, 503, "unavailable", {}, None)
        with self.assertRaisesRegex(ValueError, "HTTP 503"):
            dispatch.dispatch(API, "gitea-pat", TAG, SHA, "true", "github-token")
        opener.open.assert_called_once()


class IntakeTests(unittest.TestCase):
    def test_manifest_rejects_duplicate_paths(self):
        entry = f"{DIGEST}  file.deb"
        with self.assertRaisesRegex(ValueError, "duplicate"):
            release_assets.manifest_digests(f"{entry}\n{entry}")

    def test_download_rejects_different_bytes(self):
        digest = hashlib.sha256(b"verified asset").hexdigest()
        with tempfile.TemporaryDirectory() as tmp, patch.object(release_assets, "urlopen", return_value=io.BytesIO(b"other")):
            with self.assertRaisesRegex(ValueError, "different SHA-256"):
                release_assets.download(TAG, Path(tmp) / "asset.deb", digest)


class ListingTests(unittest.TestCase):
    def setUp(self):
        packages = release_assets.packages_for(TAG)[:3]
        self.group = SimpleNamespace(
            app=SimpleNamespace(pkg_name=packages[0].name), package_family="deb",
            release=SimpleNamespace(note="Release note"), packages=tuple(
                SimpleNamespace(
                    package=SimpleNamespace(package_key=package.arch),
                    package_info=SimpleNamespace(pkg_version=package.version, sha256=DIGEST, file_path=Path(package.store_filename)),
                    targets=[SimpleNamespace(baseline_id="143")],
                ) for package in packages
            ),
        )
        self.detail = {
            "app_origin_pkgs": [
                {"pkgType": 11, "pkg_name": packages[0].name, "pkg_version": "0.1.2.0",
                 "pkg_arch": arch, "sha256": DIGEST, "system_platform": [22],
                 "baseline": [{"system_platform": 22, "id": "143"}]}
                for arch in ("4", "3", "6")
            ],
            "app_lan_infos": [{"lan": "zh_CN", "update_desc": self.group.release.note}],
        }
        self.row = {"app_id": 12, "id": "current", "status": 52, "submit_time": "2026-11-29 20:21:00"}
        self.client = Mock()
        self.client.find_apps_by_pkg_name.return_value = [self.row]
        self.client.get_app_detail.return_value = self.detail

    def test_exact_in_review_release_is_not_submitted_twice(self):
        with patch("builtins.print"):
            submit.process_group(self.client, self.group, submit=True)
        self.client.upload_file_bytes.assert_not_called()
        self.client.submit_payload.assert_not_called()

    def test_equal_release_with_wrong_note_is_not_success(self):
        self.detail["app_lan_infos"] = []
        with self.assertRaisesRegex(submit.StoreError, "not ready"):
            submit.process_group(self.client, self.group, submit=True)
        self.client.upload_file_bytes.assert_not_called()

    def test_mixed_versions_and_wrong_baseline_are_refused(self):
        self.detail["app_origin_pkgs"][0]["pkg_version"] = "0.1.0.0"
        with self.assertRaisesRegex(submit.StoreError, "consistent version"):
            submit.compare_packages(self.group, self.detail)
        self.detail["app_origin_pkgs"][0]["baseline"][0]["id"] = "142"
        with self.assertRaisesRegex(submit.StoreError, "different UOS baseline"):
            submit.compare_packages(self.group, self.detail)

    def test_a_listed_version_does_not_hide_a_pending_revision(self):
        self.row["status"] = 101
        for package in self.detail["app_origin_pkgs"]:
            package["pkg_version"] = "0.1.1.0"
        pending = {"id": "pending", "status": 103, "submit_time": "2026-11-29 20:22:00"}
        self.client.get_app_history.return_value = {"rows": [self.row, pending], "total": 2}

        with self.assertRaisesRegex(submit.StoreError, "pending or newer revision"):
            submit.process_group(self.client, self.group, submit=True)

        self.client.upload_file_bytes.assert_not_called()

    def test_readback_waits_for_all_three_architectures(self):
        self.client.get_app_detail.side_effect = [{"app_origin_pkgs": []}, self.detail]
        with patch.object(submit.time, "sleep"), patch("builtins.print"):
            submit.confirm_submission(self.client, self.group, "12")
        self.assertEqual(self.client.get_app_detail.call_count, 2)


if __name__ == "__main__":
    unittest.main()

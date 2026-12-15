import hashlib
import io
import json
import tempfile
import unittest
from copy import deepcopy
from pathlib import Path
from unittest.mock import Mock, patch
from urllib.error import HTTPError

from appstore.models import BaselineOption, CapabilityCache, PackageInfo, PackageRecord, StoreAdaptOption, SystemLine, UploadedFileRef
from appstore.submission import build_release_payload

import dispatch
import listing_policy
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

        result = dispatch.dispatch(API, "gitea-pat", TAG, "", "false", "github-token", "true")

        request = opener.open.call_args.args[0]
        self.assertEqual(request.get_method(), "POST")
        self.assertEqual(request.get_header("Authorization"), "token gitea-pat")
        self.assertEqual(request.full_url, f"{API}/actions/workflows/uos-store.yml/dispatches?return_run_details=true")
        self.assertEqual(json.loads(request.data), {
            "ref": "refs/heads/master",
            "inputs": {"release_tag": TAG, "source_sha": SHA, "manifest_sha256": DIGEST,
                       "save_draft": "false", "submit_review": "true"},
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


class TargetTests(unittest.TestCase):
    def test_all_selectable_baselines_only_for_the_package_family_and_arch(self):
        cache = CapabilityCache(
            generated_at="now",
            deb_system_lines={"26": SystemLine("26", "Education", "deb")},
            linglong_system_lines={key: SystemLine(key, key, "linglong") for key in ("2", "11", "22")},
            baseline_options={
                "linglong:2": tuple(BaselineOption("2", minor, minor) for minor in ("1070", "1075", "1080")),
                "linglong:22": (BaselineOption("22", "143", "2502"),),
            },
            arch_options={"3": StoreAdaptOption("3", "ARM", system_line_codes=("2", "11", "26"))},
        )
        package = PackageRecord(1, "test-app", TAG, "arm64", "linglong", "uab", Path("app.uab"), "arm64")
        targets = listing_policy.targets_for_package(package, cache)
        self.assertEqual({target.sup_sys_code: target.baseline_ids for target in targets}, {"2": ("1075", "1080"), "11": ()})
        self.assertTrue(all(not target.unsupport_baseline_ids for target in targets))

    def test_missing_architecture_options_do_not_enable_all_systems(self):
        cache = CapabilityCache("now", {"22": SystemLine("22", "Professional", "deb")}, {}, {})
        package = PackageRecord(1, "test-app", TAG, "loong64", "deb", "deb", Path("app.deb"), "loong64")
        with self.assertRaisesRegex(submit.StoreError, "Missing store system capabilities"):
            listing_policy.targets_for_package(package, cache)


class ListingTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        (self.directory / "icon.png").write_bytes(b"fixture icon")
        self.cache = CapabilityCache(
            "now", {key: SystemLine(key, key, "deb") for key in ("11", "22")},
            {key: SystemLine(key, key, "linglong") for key in ("11", "22")},
            {f"{family}:{code}": (BaselineOption(code, identifier, minor),)
             for family in ("deb", "linglong") for code, identifier, minor in (("11", "51", "23"), ("22", "143", "2502"))},
            arch_options={code: StoreAdaptOption(code, code, system_line_codes=("11", "22")) for code in ("3", "4", "6")},
        )
        self.client = Mock()
        self.client.upload_file_bytes.side_effect = lambda name, data, kind: UploadedFileRef(kind, f"new:{name}", len(data), "")
        self.row = {"app_id": 12, "id": "current", "status": -99}

    def prepare(self, family):
        packages = [package for package in release_assets.packages_for(TAG) if package.family == family]
        inspected = []
        for package in packages:
            path = self.directory / package.store_filename
            path.write_bytes(b"fixture package")
            inspected.append(PackageInfo(package.name, package.version, package.arch, path.stat().st_size, DIGEST, path))
        with patch.object(submit, "read_package_info", side_effect=inspected):
            group = submit.prepare_group(TAG, packages, self.directory, self.directory, self.directory, self.cache)
        detail = {
            "app_origin_pkgs": [
                {"pkgType": 11 if family == "deb" else 22, "pkg_name": packages[0].name, "pkg_version": "0.1.1.0",
                 "id": f"package:{arch}", "pkg_arch": arch, "sha256": SHA, "file_save_key": f"old:{arch}",
                 "system_platform": [22], "baseline": [{"system_platform": 22, "id": "143"}]}
                for arch in ("4", "3", "6")
            ],
            "app_basic_info": {**self.row, "region": "1", "category_id": 14},
            "app_fit_info": {"region": [{"code": 1}], "system_platform": [{"code": 22}], "baseline": [{"id": "143"}]},
            "app_lan_infos": [{
                "lan": "zh_CN", "name": group.app.app_name_zh, "brief_info": "Keep this blurb", "dev_name": "Developer",
                "icon_save_key": "old:icon", "appScreenShotList": [{"screen_shot_key": f"shot:{index}"} for index in range(3)],
            }],
        }
        self.client.find_apps_by_pkg_name.return_value = [self.row]
        self.client.get_app_detail.return_value = detail
        return group, detail

    def save_on_server(self, _revision, payload):
        self.client.get_app_detail.return_value = deepcopy(payload["app_info"])

    def test_review_routes_existing_listings_and_skips_retries(self):
        for status, family in ((101, "linglong"), (0, "deb"), (-99, "deb")):
            with self.subTest(status=status):
                self.client.reset_mock()
                self.row.update(status=status, id="current")
                group, _ = self.prepare(family)

                def accept(payload):
                    self.assertEqual(payload["operate_type"], 52)
                    recorded = deepcopy(payload["app_info"])
                    self.row.update(status=52, id="pending")
                    recorded["app_basic_info"].update(self.row)
                    self.client.get_app_detail.return_value = recorded

                self.client.update_draft.side_effect = lambda revision, payload: accept(payload)
                self.client.submit_payload.side_effect = accept
                with patch("builtins.print"):
                    submit.process_group(self.client, group, save_draft=False, submit_review=True)
                    submit.process_group(self.client, group, save_draft=False, submit_review=True)
                self.assertEqual(self.client.upload_file_bytes.call_count, 4)
                if status == -99:
                    self.client.update_draft.assert_called_once()
                    self.client.submit_payload.assert_not_called()
                else:
                    self.client.submit_payload.assert_called_once()
                    self.client.update_draft.assert_not_called()

    def test_review_skips_in_review_and_already_published_versions(self):
        for status in (52, 103, 101):
            self.row["status"] = status
            group, detail = self.prepare("deb")
            for package in detail["app_origin_pkgs"]:
                package.update(pkg_version="0.1.2.0", sha256=DIGEST)
            with patch("builtins.print"):
                submit.process_group(self.client, group, save_draft=False, submit_review=True)
        self.client.upload_file_bytes.assert_not_called()
        self.client.submit_payload.assert_not_called()
        self.client.update_draft.assert_not_called()

    def test_save_updates_each_family_in_place_without_submitting(self):
        for family in ("deb", "linglong"):
            with self.subTest(family=family):
                self.client.reset_mock()
                group, _ = self.prepare(family)
                self.client.update_draft.side_effect = self.save_on_server
                with patch("builtins.print"):
                    submit.process_group(self.client, group, save_draft=True)
                self.client.update_draft.assert_called_once()
                revision, payload = self.client.update_draft.call_args.args
                self.assertEqual(revision, "current")
                self.assertEqual(payload["operate_type"], -99)
                self.assertNotIn("app_id", payload)
                detail = payload["app_info"]
                self.assertEqual(detail["app_basic_info"]["region"], "1,2")
                self.assertEqual(detail["app_basic_info"]["app_id"], 12)
                for package in detail["app_origin_pkgs"]:
                    self.assertEqual(package["pkg_version"], "0.1.2.0")
                    self.assertEqual(set(package["system_platform"]), {"11", "22"})
                    self.assertEqual(package["unsupportBaseline"], [])
                    self.assertTrue(package["file_save_key"].startswith("new:"))
                self.assertEqual([locale["lan"] for locale in detail["app_lan_infos"]], ["zh_CN", "en_US"])
                self.assertEqual(detail["app_lan_infos"][0]["brief_info"], "Keep this blurb")
                self.assertEqual(detail["app_lan_infos"][1]["dev_name"], "Developer")
                for locale in detail["app_lan_infos"]:
                    self.assertEqual(listing_policy.screenshot_keys(locale), ("shot:0", "shot:1", "shot:2"))
                self.assertEqual(self.client.upload_file_bytes.call_count, 4)
                self.client.submit_payload.assert_not_called()

    def test_save_same_release_does_not_upload_packages_again(self):
        group, detail = self.prepare("deb")
        for package in detail["app_origin_pkgs"]:
            package.update(pkg_version="0.1.2.0", sha256=DIGEST)
        self.client.update_draft.side_effect = self.save_on_server
        with patch("builtins.print"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.upload_file_bytes.assert_called_once_with("icon.png", b"fixture icon", "icon")
        self.client.submit_payload.assert_not_called()

    def test_read_only_preflight_never_uploads_or_saves(self):
        group, _ = self.prepare("deb")
        with patch("builtins.print"):
            submit.process_group(self.client, group, save_draft=False)
        self.client.upload_file_bytes.assert_not_called()
        self.client.update_draft.assert_not_called()

    def test_read_only_check_verifies_a_saved_version_without_rewriting_it(self):
        group, _ = self.prepare("linglong")
        self.client.update_draft.side_effect = self.save_on_server
        with patch("builtins.print"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.reset_mock()
        with patch("builtins.print"):
            submit.process_group(self.client, group, save_draft=False)
        self.client.get_app_detail.return_value["app_lan_infos"][0]["desc_info"] = "Missing icon attribution"
        with self.assertRaisesRegex(submit.StoreError, "listing text"):
            submit.process_group(self.client, group, save_draft=False)
        self.client.upload_file_bytes.assert_not_called()
        self.client.update_draft.assert_not_called()

    def test_non_draft_and_missing_draft_never_write(self):
        group, _ = self.prepare("linglong")
        self.row["status"] = 52
        with self.assertRaisesRegex(submit.StoreError, "not an editable draft"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.find_apps_by_pkg_name.return_value = []
        with self.assertRaisesRegex(submit.StoreError, "No existing store draft"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.upload_file_bytes.assert_not_called()
        self.client.update_draft.assert_not_called()

    def test_does_not_downgrade_or_replace_same_version_with_different_bytes(self):
        group, detail = self.prepare("deb")
        for package in detail["app_origin_pkgs"]:
            package["pkg_version"] = "0.1.3.0"
        with self.assertRaisesRegex(submit.StoreError, "refusing to downgrade"):
            submit.process_group(self.client, group, save_draft=True)
        for package in detail["app_origin_pkgs"]:
            package["pkg_version"] = "0.1.2.0"
        with self.assertRaisesRegex(submit.StoreError, "different bytes"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.upload_file_bytes.assert_not_called()
        self.client.update_draft.assert_not_called()

    def test_invalid_policy_is_rejected_before_file_uploads(self):
        group, _ = self.prepare("deb")

        def invalid_payload(*args, **kwargs):
            payload = build_release_payload(*args, **kwargs)
            payload["app_info"]["app_basic_info"]["region"] = "1"
            return payload

        with (
            patch.object(submit, "build_release_payload", side_effect=invalid_payload),
            self.assertRaisesRegex(submit.StoreError, "both release regions"),
        ):
            submit.process_group(self.client, group, save_draft=True)
        self.client.upload_file_bytes.assert_not_called()
        self.client.update_draft.assert_not_called()

    def test_aborts_when_draft_changes_before_save(self):
        group, detail = self.prepare("linglong")
        changed = deepcopy(detail)
        changed["app_lan_infos"][0]["brief_info"] = "Edited since preflight"
        self.client.get_app_detail.side_effect = [detail, changed]
        with self.assertRaisesRegex(submit.StoreError, "changed while preparing"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.update_draft.assert_not_called()

    def test_incomplete_readback_fails_without_a_second_save(self):
        group, _ = self.prepare("deb")
        with (
            patch.object(submit.time, "sleep"),
            self.assertRaisesRegex(submit.StoreError, "Draft readback incomplete: .*requested release version"),
        ):
            submit.process_group(self.client, group, save_draft=True)
        self.client.update_draft.assert_called_once()

    def test_readback_handles_flat_baselines_and_uses_screenshot_display_order(self):
        group, detail = self.prepare("deb")
        for index, shot in enumerate(detail["app_lan_infos"][0]["appScreenShotList"]):
            shot["sort"] = index

        def save_with_flat_baselines(revision, payload):
            self.save_on_server(revision, payload)
            recorded = self.client.get_app_detail.return_value
            for package in recorded["app_origin_pkgs"]:
                self.assertEqual(set(package["supBlineVer"].split(",")), {"51", "143"})
                package.pop("baseline")
            for locale in recorded["app_lan_infos"]:
                locale["appScreenShotList"].reverse()

        self.client.update_draft.side_effect = save_with_flat_baselines
        with patch("builtins.print"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.update_draft.assert_called_once()

    def test_readback_accepts_a_baseline_summary_with_the_complete_selection(self):
        self.cache.baseline_options["deb:11"] += (BaselineOption("11", "52", "23.1"),)
        group, _ = self.prepare("deb")

        def save_with_baseline_summary(revision, payload):
            self.save_on_server(revision, payload)
            for package in self.client.get_app_detail.return_value["app_origin_pkgs"]:
                package["baseline"] = [entry for entry in package["baseline"] if entry["id"] != "52"]

        self.client.update_draft.side_effect = save_with_baseline_summary
        with patch.object(submit.time, "sleep"), patch("builtins.print"):
            submit.process_group(self.client, group, save_draft=True)
        self.client.update_draft.assert_called_once()
        self.client.submit_payload.assert_not_called()

    def test_readback_rejects_a_baseline_summary_that_disagrees_with_the_selection(self):
        expected = {("11", "51"), ("11", "52"), ("22", "143")}
        raw = {"baseline": [{"system_platform": 11, "id": "52"}], "supBlineVer": "51,143"}
        with self.assertRaisesRegex(submit.StoreError, "inconsistent package baseline fields"):
            listing_policy.store_baselines(raw, expected)


if __name__ == "__main__":
    unittest.main()

"""Check, save or submit verified releases for existing UOS listings."""

import os
import sys
import time
from copy import deepcopy
from dataclasses import replace
from pathlib import Path

from appstore.appstore_client import AppStoreClient, can_withdraw_app_review
from appstore.capabilities import load_capability_cache, sync_capabilities_to_cache
from appstore.inspectors import read_package_info
from appstore.models import AppRecord, PackageRecord, ReleaseRecord, UploadedFileRef
from appstore.platforms import normalize_package_arch
from appstore.submission import build_release_payload, validate_release_group
from appstore.update_payload import DRAFT_STATUS, draft_detail_id

from listing_policy import LANGUAGES, REGIONS, StoreError, localized_texts, screenshot_keys, store_packages
from listing_policy import targets_for_package, verify_listing_policy
from release_assets import PROJECT, packages_for


DEVELOPMENT_CATEGORY = 14
SHORT_DESCRIPTION = "原生桌面 MQTT 客户端，用于浏览主题、调试消息与分析数据。"
DESCRIPTION = (
    "MQTT Explorer Rust 是使用 Rust 编写的独立桌面 MQTT 客户端，"
    "适合物联网开发、设备调试和遥测数据排查。支持 MQTT 3.1.1 和 5.0，"
    "可通过 TCP、TLS 或 WebSocket 连接 Broker。"
    "可按主题树浏览和搜索消息，查看 JSON、文本或十六进制载荷，比较历史版本，"
    "订阅和发布消息，以及绘制实时曲线。支持 LZ4、Gzip 和 Zstandard 载荷解压，"
    "消息历史可保存在本地并导出为 CSV 或 JSONL。"
)


def version_key(version):
    parts = version.split(".")
    if len(parts) not in (3, 4) or not all(part.isascii() and part.isdigit() for part in parts):
        raise StoreError("Unexpected store package version; inspect the listing before updating.")
    return tuple(map(int, parts)) + (0,) * (4 - len(parts))


def prepare_group(tag, expected, assets, debs, images, cache):
    family = expected[0].family
    name = expected[0].name
    app = AppRecord(
        app_key=name, app_name_zh="MQTT Explorer Rust", pkg_name=name, category_id=DEVELOPMENT_CATEGORY,
        website=PROJECT, short_desc_zh=SHORT_DESCRIPTION, full_desc_zh=DESCRIPTION,
        icon_path=images / "icon.png",
        screenshot_paths=(),
    )
    if not app.icon_path.is_file() or not app.icon_path.stat().st_size:
        raise StoreError(f"{family}: the listing icon is missing or empty.")
    release = ReleaseRecord(
        row_id=1, app_key=name, release_key=tag, release_name=tag, execution_mode="api", region=",".join(REGIONS),
        note=f"更新至 {tag}。发布说明：{PROJECT}/releases/tag/{tag}",
    )
    records, infos, targets = [], {}, {}
    for index, package in enumerate(expected, start=1):
        path = (debs if family == "deb" else assets) / package.store_filename
        info = read_package_info(family, package.format, path)
        actual = (info.pkg_name, info.pkg_version, normalize_package_arch(info.pkg_arch))
        if actual != (package.name, package.version, package.arch):
            raise StoreError(f"Unexpected package name, version or architecture: {path.name}")
        record = PackageRecord(index, name, tag, package.arch, family, package.format, path, package.arch, "stable")
        records.append(record)
        infos[package.arch] = info
        targets[package.arch] = targets_for_package(record, cache)
    return validate_release_group(app, release, tuple(records), targets, infos, cache)


def get_listing(client, group):
    rows = client.find_apps_by_pkg_name(group.app.pkg_name)
    if not rows:
        return None, None
    if len(rows) != 1 or not rows[0].get("app_id") or not rows[0].get("id"):
        raise StoreError("Cannot uniquely identify the store listing and its current revision.")
    row = rows[0]
    return row, client.get_app_detail(str(row["id"]))


def compare_packages(group, detail):
    rows = store_packages(group, detail)
    versions = set()
    for item in group.packages:
        info = item.package_info
        row = rows[item.package.package_key]
        remote = version_key(row["pkg_version"])
        versions.add(remote)
        if remote == version_key(info.pkg_version) and row["sha256"] and row["sha256"].lower() != info.sha256:
            raise StoreError(f"The store already has different bytes for {info.file_path.name}.")
    if len(versions) != 1:
        raise StoreError("Store revision does not have one consistent version across all three UOS target architectures.")
    remote = versions.pop()
    want = version_key(group.packages[0].package_info.pkg_version)
    return "older" if remote < want else "newer" if remote > want else "same"


def draft_identity(row, detail):
    if row is None:
        raise StoreError("No existing store draft; create one in the portal before running this workflow.")
    app_id, revision = str(row["app_id"]), str(row["id"])
    basic = detail.get("app_basic_info") or {}
    if str(row.get("status")) != DRAFT_STATUS or draft_detail_id(detail) != revision or str(basic.get("app_id")) != app_id:
        raise StoreError(f"Listing {app_id} is not an editable draft. No review or listed revision will be changed.")
    return app_id, revision


def with_listing_languages(detail):
    draft = deepcopy(detail)
    locales = {locale["lan"]: locale for locale in draft.get("app_lan_infos", [])}
    if len(locales) != len(draft.get("app_lan_infos", [])):
        raise StoreError("The draft has duplicate listing languages.")
    primary = locales.get("zh_CN", {})
    if len(set(screenshot_keys(primary))) < 3:
        raise StoreError("The existing draft needs at least three screenshots in its main language.")
    for language in LANGUAGES:
        if language not in locales:
            locales[language] = {"lan": language}
        if not locales[language].get("dev_name"):
            locales[language]["dev_name"] = primary.get("dev_name", "")
        if len(set(screenshot_keys(locales[language]))) < 3:
            locales[language]["appScreenShotList"] = primary["appScreenShotList"]
    draft["app_lan_infos"] = list(locales.values())
    return draft

def file_ref(client, path, kind, *, upload):
    if not upload:
        return UploadedFileRef(kind, f"dry-run:{path.name}", path.stat().st_size, "")
    try:
        return client.upload_file_bytes(path.name, path.read_bytes(), kind)
    except Exception as error:
        raise StoreError(f"Upload failed for {path.name} ({type(error).__name__}).") from None


def verify_draft(group, detail, expected_files, icon_key, expected_screenshots):
    if compare_packages(group, detail) != "same":
        raise StoreError("The store draft does not contain the requested release version.")
    verify_listing_policy(group, detail, icon_key=icon_key)
    rows = store_packages(group, detail)
    files = {arch: package["file_save_key"] for arch, package in rows.items()}
    if any(rows[item.package.package_key]["pkg_version"] != item.package_info.pkg_version for item in group.packages):
        raise StoreError("The store draft did not preserve the requested package versions.")
    if files != expected_files or not all(files.values()) or len(set(files.values())) != len(files):
        raise StoreError("The store draft does not reference the expected three package uploads.")
    screenshots = {locale["lan"]: screenshot_keys(locale) for locale in detail["app_lan_infos"]}
    if screenshots != expected_screenshots:
        raise StoreError("The store draft did not preserve the listing screenshots.")


def confirm_draft(client, group, identity, expected_files, icon_key, expected_screenshots, *, review=False):
    reason = "No draft readback received."
    for delay in (0, 2, 4, 8):
        time.sleep(delay)
        try:
            row, detail = get_listing(client, group)
            if review:
                if (not row or str(row.get("app_id")) != identity[0]
                        or not can_withdraw_app_review(row.get("status"))):
                    raise StoreError("Pending review not yet visible for this listing.")
            elif draft_identity(row, detail) != identity:
                raise StoreError("The store returned a different draft identity.")
            verify_draft(group, detail, expected_files, icon_key, expected_screenshots)
            state = "submitted for review" if review else "saved draft"
            print(f"{group.package_family}: {state} {identity[0]} for {group.release.release_key} with all three architectures.")
            return
        except StoreError as error:
            reason = str(error)
        except (KeyError, OSError, TypeError, ValueError, RuntimeError) as error:
            reason = f"Could not read the draft ({type(error).__name__})."
    kind = "Review" if review else "Draft"
    raise StoreError(f"{kind} readback incomplete: {reason} Inspect the portal before retrying; the write was not repeated.")


def process_group(client, group, *, save_draft, submit_review=False):
    if save_draft and submit_review:
        raise StoreError("Choose either draft save or review submission.")
    row, detail = get_listing(client, group)
    status = str((row or {}).get("status"))
    if not save_draft and can_withdraw_app_review(status):
        print(f"{group.package_family}: skipping listing {row['app_id']} already in review.")
        return
    is_draft = status == DRAFT_STATUS
    if is_draft or save_draft or not row:
        identity = draft_identity(row, detail)
    else:
        basic = detail["app_basic_info"]
        if status not in ("0", "101") or any(str(basic.get(key)) != str(row[key]) for key in ("app_id", "id", "status")):
            raise StoreError("Unexpected listing status or mismatched revision.")
        identity = str(row["app_id"]), str(row["id"])
    app_id, revision = identity
    comparison = compare_packages(group, detail)
    if comparison == "newer":
        raise StoreError(f"Listing {app_id} already contains a newer version; refusing to downgrade it.")
    if comparison == "same" and not is_draft:
        if status == "0":
            raise StoreError("This version was rejected. Supply a newer release.")
        print(f"{group.package_family}: skipping already published {group.release.release_key}.")
        return
    draft = with_listing_languages(detail)
    screenshots = {locale["lan"]: screenshot_keys(locale) for locale in draft["app_lan_infos"]}
    existing_packages = store_packages(group, detail)
    old_files = {arch: package["file_save_key"] for arch, package in existing_packages.items()}
    if comparison == "same" and any(not package["sha256"] for package in existing_packages.values()):
        raise StoreError("The existing same-version draft packages have no verifiable SHA-256 digests.")
    if not save_draft and not submit_review and comparison == "same":
        verify_draft(group, detail, old_files, None, screenshots)
        print(f"{group.package_family}: verified saved draft {app_id} for {group.release.release_key}; no write.")
        return

    def prepare_payload(*, upload):
        icon = file_ref(client, group.app.icon_path, "icon", upload=upload)
        files = {
            item.package.package_key: file_ref(client, item.package.file_path, "temppkg", upload=upload)
            for item in group.packages
        } if comparison == "older" else {}
        expected_files = {arch: upload_ref.file_save_key for arch, upload_ref in files.items()} if files else old_files
        payload = build_release_payload(
            replace(group, release=replace(group.release, note="")), files, {"icon": icon},
            app_id, existing_app_detail=draft,
            localized_lan_texts=localized_texts(group, draft), save_draft=save_draft,
        )
        if payload["operate_type"] != (int(DRAFT_STATUS) if save_draft else 52):
            raise StoreError("Unexpected store operation.")
        if is_draft:
            if "app_id" in payload or draft_identity(row, payload["app_info"]) != identity:
                raise StoreError("Unexpected draft target.")
        elif str(payload.get("app_id")) != app_id or str(payload["app_info"]["app_basic_info"].get("app_id")) != app_id:
            raise StoreError("Unexpected review target.")
        verify_draft(group, payload["app_info"], expected_files, icon.file_save_key, screenshots)
        return payload, expected_files, icon.file_save_key

    prepare_payload(upload=False)
    if not save_draft and not submit_review:
        print(f"{group.package_family}: verified the review payload for {app_id}; no write.")
        return
    proposed, expected_files, icon_key = prepare_payload(upload=True)
    current_row, current_detail = get_listing(client, group)
    if (not current_row or any(current_row.get(key) != row.get(key) for key in ("id", "app_id", "status"))
            or current_detail != detail):
        raise StoreError(f"Listing {app_id} changed while preparing the files; no write performed.")
    try:
        if is_draft:
            client.update_draft(revision, proposed)
        else:
            client.submit_payload(proposed)
    except Exception as error:
        print(f"Write response uncertain ({type(error).__name__}). Checking store status.", file=sys.stderr)
    confirm_draft(client, group, identity, expected_files, icon_key, screenshots, review=submit_review)


def main(assets, debs, images, tag, save_draft, submit_review):
    username = os.environ.get("APPSTORE_USERNAME")
    password = os.environ.get("APPSTORE_PASSWORD")
    if not username or not password:
        raise StoreError("Set APPSTORE_USERNAME and APPSTORE_PASSWORD in the Gitea Actions secrets.")
    if save_draft not in ("true", "false") or submit_review not in ("true", "false"):
        raise StoreError("UOS_SAVE_DRAFT and UOS_SUBMIT_REVIEW must be true or false.")
    client = AppStoreClient()
    client.login(username, password)
    cache = load_capability_cache(sync_capabilities_to_cache(client, assets.parent / "capabilities"))
    expected = packages_for(tag)
    failed = False
    for family in ("deb", "linglong"):
        try:
            group = prepare_group(tag, [package for package in expected if package.family == family], assets, debs, images, cache)
            process_group(client, group, save_draft=save_draft == "true", submit_review=submit_review == "true")
        except StoreError as error:
            print(f"{family}: {error}", file=sys.stderr)
            failed = True
        except Exception as error:
            print(f"{family}: uploader failed ({type(error).__name__}). Check the store before retrying.", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    try:
        result = main(*(Path(value).resolve() for value in sys.argv[1:]), os.environ["RELEASE_TAG"],
                      os.environ["UOS_SAVE_DRAFT"], os.environ.get("UOS_SUBMIT_REVIEW", "false"))
    except StoreError as error:
        raise SystemExit(str(error)) from None
    except Exception as error:
        raise SystemExit(f"Store setup failed ({type(error).__name__}). Verify login and connectivity.") from None
    raise SystemExit(result)

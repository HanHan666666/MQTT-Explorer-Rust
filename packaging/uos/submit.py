"""Stage or submit the two UOS listings using the pinned appstore toolkit."""

import os
import sys
import time
from pathlib import Path

from appstore.appstore_client import AppStoreClient
from appstore.capabilities import load_capability_cache, sync_capabilities_to_cache
from appstore.inspectors import read_package_info
from appstore.models import AppRecord, PackageRecord, ReleaseRecord, TargetRecord, UploadedFileRef
from appstore.platforms import normalize_package_arch
from appstore.submission import build_release_payload, submit_grouped_release, validate_release_group
from appstore.update_payload import normalize_origin_pkg

from release_assets import PROJECT, packages_for


DEVELOPMENT_CATEGORY = 14
UOS_V25_PROFESSIONAL = "22"
UOS_V25_BASELINE = "2502"
REVIEW = {"2", "52", "103"}
LISTED = {"3", "101"}
OLD_REVISION = {"-2", "4", "5"}
SHORT_DESCRIPTION = "原生桌面 MQTT 客户端，用于浏览主题、调试消息与分析数据。"
DESCRIPTION = (
    "MQTT Explorer Rust 是使用 Rust 编写的独立桌面 MQTT 客户端，"
    "适合物联网开发、设备调试和遥测数据排查。支持 MQTT 3.1.1 和 5.0，"
    "可通过 TCP、TLS 或 WebSocket 连接 Broker。"
    "可按主题树浏览和搜索消息，查看 JSON、文本或十六进制载荷，比较历史版本，"
    "订阅和发布消息，以及绘制实时曲线。支持 LZ4、Gzip 和 Zstandard 载荷解压，"
    "消息历史可保存在本地并导出为 CSV 或 JSONL。"
)


class StoreError(RuntimeError):
    pass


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
        screenshot_paths=tuple(images / f"{image}.png" for image in ("workspace", "charts", "connection")),
    )
    if not all(path.is_file() and path.stat().st_size for path in (app.icon_path, *app.screenshot_paths)):
        raise StoreError(f"{family}: a required listing image is missing or empty.")
    release = ReleaseRecord(
        row_id=1, app_key=name, release_key=tag, release_name=tag, execution_mode="api", region="1",
        note=f"更新至 {tag}。发布说明：{PROJECT}/releases/tag/{tag}",
    )
    baselines = cache.baseline_options.get(f"{family}:{UOS_V25_PROFESSIONAL}", ())
    matches = [option.baseline_id for option in baselines if option.minor_version == UOS_V25_BASELINE]
    if len(matches) != 1:
        raise StoreError(f"Expected an available UOS Professional V25 {UOS_V25_BASELINE} baseline.")

    records, infos, targets = [], {}, {}
    for index, package in enumerate(expected, start=1):
        path = (debs if family == "deb" else assets) / package.store_filename
        info = read_package_info(family, package.format, path)
        actual = (info.pkg_name, info.pkg_version, normalize_package_arch(info.pkg_arch))
        if actual != (package.name, package.version, package.arch):
            raise StoreError(f"Unexpected package name, version or architecture: {path.name}")
        records.append(PackageRecord(index, name, tag, package.arch, family, package.format, path, package.arch, "stable"))
        infos[package.arch] = info
        targets[package.arch] = (
            TargetRecord(index, name, tag, package.arch, UOS_V25_PROFESSIONAL, matches[0]),
        )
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
    """Return same/newer/older; reject ambiguous or partially matching revisions."""
    expected = {item.package.package_key: item for item in group.packages}
    kind = "11" if group.package_family == "deb" else "22"
    versions = {}
    for raw in detail.get("app_origin_pkgs", []):
        row = normalize_origin_pkg(raw)
        arch = normalize_package_arch(str(row.get("pkg_arch", "")))
        if (
            str(row.get("pkgType")) != kind or row.get("pkg_name") != group.app.pkg_name
            or arch not in expected or UOS_V25_PROFESSIONAL not in row["system_platform"]
        ):
            continue
        item = expected[arch]
        info = item.package_info
        if arch in versions:
            raise StoreError("Multiple store packages cover the same architecture and UOS target.")
        expected_baseline = {target.baseline_id for target in item.targets}
        actual_baseline = {
            str(baseline["id"]) for baseline in row["baseline"]
            if str(baseline["system_platform"]) == UOS_V25_PROFESSIONAL
        }
        if actual_baseline != expected_baseline:
            raise StoreError(f"Store package {arch} has a different UOS baseline. Inspect the listing before updating.")
        remote, want = version_key(str(row.get("pkg_version", ""))), version_key(info.pkg_version)
        versions[arch] = remote
        if remote == want and row.get("sha256") and row["sha256"].lower() != info.sha256:
            raise StoreError(f"The store already has different bytes for {info.file_path.name}.")
    if set(versions) != expected.keys() or len(set(versions.values())) != 1:
        raise StoreError("Store revision does not have one consistent version across all three UOS target architectures.")
    remote = next(iter(versions.values()))
    want = version_key(group.packages[0].package_info.pkg_version)
    return "older" if remote < want else "newer" if remote > want else "same"


def has_release_note(group, detail):
    return any(
        item.get("lan") == "zh_CN" and str(item.get("update_desc", "")).strip() == group.release.note
        for item in detail.get("app_lan_infos", [])
    )


def ensure_no_pending_revision(client, row):
    current = str(row["id"])
    submitted = row.get("submit_time")
    if not submitted:
        raise StoreError("The store did not return a submission time for the current revision.")

    seen = set()
    page = 1
    while True:
        history = client.get_app_history(str(row["app_id"]), page_num=page, page_size=50)
        for revision in history["rows"]:
            revision_id = str(revision.get("id", ""))
            status = str(revision.get("status", ""))
            if not revision_id or revision_id in seen:
                raise StoreError("Store history did not return distinct revision IDs.")
            seen.add(revision_id)
            if revision_id == current and status in LISTED:
                continue
            previous = revision.get("submit_time")
            if status not in OLD_REVISION or not previous or previous >= submitted:
                raise StoreError("The store has a pending or newer revision. Inspect the listing before submitting.")
        if len(seen) >= history["total"] or not history["rows"]:
            break
        page += 1
    if len(seen) != history["total"] or current not in seen:
        raise StoreError("The current listing could not be verified against store history.")


def upload_inputs(client, group, existing_detail, *, submit):
    def upload(path, kind):
        if submit:
            try:
                return client.upload_file_bytes(path.name, path.read_bytes(), kind)
            except Exception as error:
                raise StoreError(f"Upload failed for {path.name} ({type(error).__name__}).") from None
        return UploadedFileRef(kind, f"dry-run:{path.name}", path.stat().st_size, "")

    images = None if existing_detail is not None else {
        "icon": upload(group.app.icon_path, "icon"),
        "screenshots": tuple(upload(path, "image") for path in group.app.screenshot_paths),
    }
    files = {item.package.package_key: upload(item.package.file_path, "temppkg") for item in group.packages}
    return images, files


def confirm_submission(client, group, app_id):
    for delay in (0, 2, 4, 8):
        time.sleep(delay)
        try:
            row, detail = get_listing(client, group)
            if row is None or (app_id and str(row["app_id"]) != app_id):
                continue
            if str(row.get("status")) not in REVIEW | LISTED:
                continue
            if compare_packages(group, detail) == "same" and has_release_note(group, detail):
                print(f"{group.package_family}: store recorded all three architectures on listing {row['app_id']} (status {row['status']}).")
                return
        except (ValueError, RuntimeError):
            continue
    raise StoreError("Store readback incomplete. Inspect the portal before retrying; no second submission was attempted.")


def process_group(client, group, *, submit):
    family = group.package_family
    row, detail = get_listing(client, group)
    app_id = "" if row is None else str(row["app_id"])
    if row is not None:
        comparison = compare_packages(group, detail)
        status = str(row.get("status"))
        if comparison == "same" and status in REVIEW | LISTED and has_release_note(group, detail):
            print(f"{family}: version already recorded on listing {app_id}; no write.")
            return
        if comparison != "older" or status not in LISTED:
            raise StoreError(f"Listing {app_id} is not ready for a newer release (comparison: {comparison}, status: {status}).")
        ensure_no_pending_revision(client, row)

    images, files = upload_inputs(client, group, detail, submit=submit)
    if not submit:
        build_release_payload(group, files, images, app_id, existing_app_detail=detail)
        action = "update" if app_id else "first submission"
        print(f"{family}: dry run validated three architectures and prepared the {action}; no write.")
        return
    try:
        response = submit_grouped_release(client, group, images, files, app_id, existing_app_detail=detail)
    except Exception as error:
        raise StoreError(f"Submission not confirmed ({type(error).__name__}). Inspect the portal before retrying.") from None
    data = response.get("datas") or {}
    returned_id = data.get("app_id") if isinstance(data, dict) else None
    confirm_submission(client, group, app_id or str(returned_id or response.get("app_id") or ""))


def main(assets, debs, images, tag, submit):
    username = os.environ.get("APPSTORE_USERNAME")
    password = os.environ.get("APPSTORE_PASSWORD")
    if not username or not password:
        raise StoreError("Set APPSTORE_USERNAME and APPSTORE_PASSWORD in the Gitea Actions secrets.")
    if submit not in ("true", "false"):
        raise StoreError("UOS_SUBMIT must be true or false.")
    client = AppStoreClient()
    client.login(username, password)
    if not any(category.get("id") == DEVELOPMENT_CATEGORY for category in client.fetch_categories()):
        raise StoreError("The Development category is missing from the store.")
    cache = load_capability_cache(sync_capabilities_to_cache(client, assets.parent / "capabilities"))
    expected = packages_for(tag)
    failed = False
    for family in ("deb", "linglong"):
        try:
            group = prepare_group(tag, [package for package in expected if package.family == family], assets, debs, images, cache)
            process_group(client, group, submit=submit == "true")
        except StoreError as error:
            print(f"{family}: {error}", file=sys.stderr)
            failed = True
        except Exception as error:
            print(f"{family}: uploader failed ({type(error).__name__}). Check the store before retrying.", file=sys.stderr)
            failed = True
    return int(failed)


if __name__ == "__main__":
    try:
        result = main(*(Path(value).resolve() for value in sys.argv[1:]), os.environ["RELEASE_TAG"], os.environ["UOS_SUBMIT"])
    except StoreError as error:
        raise SystemExit(str(error)) from None
    except Exception as error:
        raise SystemExit(f"Store setup failed ({type(error).__name__}). Verify login and connectivity.") from None
    raise SystemExit(result)

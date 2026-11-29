from appstore.capabilities import baseline_selectable, system_lines_for_arch
from appstore.models import TargetRecord
from appstore.platforms import normalize_package_arch, resolve_store_arch
from appstore.update_payload import baseline_ids_from_value, normalize_origin_pkg

from release_assets import PROJECT


REGIONS = ("1", "2")
LANGUAGES = ("zh_CN", "en_US")


class StoreError(RuntimeError):
    pass


def targets_for_package(package, cache):
    arch = resolve_store_arch(package.declared_arch).code
    arch_option = cache.arch_options.get(arch)
    if arch_option is None or not arch_option.system_line_codes:
        raise StoreError(f"Missing store system capabilities for {package.declared_arch}.")
    family = package.package_family
    targets = []
    for code in sorted(system_lines_for_arch(cache, family, arch)):
        options = cache.baseline_options.get(f"{family}:{code}", ())
        allowed = tuple(dict.fromkeys(
            option.baseline_id for option in options if baseline_selectable(family, code, option.minor_version)
        ))
        if options and not allowed:
            continue
        targets.append(TargetRecord(
            row_id=package.row_id, app_key=package.app_key, release_key=package.release_key,
            package_key=package.package_key, sup_sys_code=code, baseline_ids=allowed,
        ))
    if not targets:
        raise StoreError(f"No selectable {family} systems for {package.declared_arch}.")
    return tuple(targets)


def localized_texts(group, detail):
    tag = group.release.release_key
    texts = {
        "zh_CN": {"brief_info": group.app.short_desc_zh, "desc_info": group.app.full_desc_zh,
                  "update_desc": group.release.note},
        "en_US": {"brief_info": "Native desktop MQTT client for inspecting topics and debugging messages.",
                  "desc_info": (
                      "MQTT Explorer Rust is an independent native MQTT 3.1.1 and 5.0 client. "
                      "Connect over TCP, TLS or WebSocket. Browse topics, inspect and compare payloads, "
                      "subscribe and publish, chart live values, and export local message history to CSV or JSONL. "
                      "It can decode LZ4, Gzip and Zstandard payloads."
                  ),
                  "update_desc": f"Updated to {tag}. Release notes: {PROJECT}/releases/tag/{tag}"},
    }
    existing = {item["lan"]: item for item in (detail or {}).get("app_lan_infos", [])}
    for lang, fields in texts.items():
        previous = existing.get(lang, {})
        fields["name"] = previous.get("name") or group.app.app_name_zh
        fields["brief_info"] = previous.get("brief_info") or fields["brief_info"]
        fields["desc_info"] = previous.get("desc_info") or fields["desc_info"]
    return texts


def screenshot_keys(locale):
    return tuple(
        shot["screen_shot_key"] for shot in (locale.get("appScreenShotList") or []) if shot.get("screen_shot_key")
    )


def store_packages(group, detail):
    expected = {item.package.package_key for item in group.packages}
    kind = "11" if group.package_family == "deb" else "22"
    rows = {}
    for raw in detail.get("app_origin_pkgs", []):
        row = normalize_origin_pkg(raw)
        arch = normalize_package_arch(row["pkg_arch"])
        if str(row["pkgType"]) != kind or row["pkg_name"] != group.app.pkg_name or arch not in expected or arch in rows:
            raise StoreError("Store revision has an unexpected or duplicate package.")
        rows[arch] = row
    if rows.keys() != expected:
        raise StoreError("Store revision does not cover all three expected architectures.")
    return rows


def verify_listing_policy(group, detail, *, icon_key=None):
    rows = store_packages(group, detail)
    all_systems, all_baselines = set(), set()
    for item in group.packages:
        arch = item.package.package_key
        row = rows[arch]
        systems = {target.sup_sys_code for target in item.targets}
        baselines = {(target.sup_sys_code, baseline) for target in item.targets for baseline in target.baseline_ids}
        actual = {(str(entry["system_platform"]), str(entry["id"])) for entry in row["baseline"]}
        if set(row["system_platform"]) != systems or actual != baselines or row["unsupportBaseline"]:
            raise StoreError(f"Store package {arch} differs from the requested systems, baselines or exclusions.")
        all_systems.update(systems)
        all_baselines.update(baseline for _, baseline in baselines)

    basic = detail.get("app_basic_info") or {}
    fit = detail.get("app_fit_info") or {}
    regions = {str(region["code"]) for region in (fit.get("region") or [])}
    if regions != set(REGIONS) or set(str(basic.get("region", "")).split(",")) != regions:
        raise StoreError("The store did not record both release regions.")
    if {str(system["code"]) for system in (fit.get("system_platform") or [])} != all_systems:
        raise StoreError("The listing system summary differs from the package systems.")
    if set(baseline_ids_from_value(fit.get("baseline"))) != all_baselines:
        raise StoreError("The listing baseline summary differs from the package baselines.")
    if baseline_ids_from_value(fit.get("unsupportBaseline")):
        raise StoreError("The listing still excludes system versions.")

    locales = {item["lan"]: item for item in (detail.get("app_lan_infos") or [])}
    notes = localized_texts(group, detail)
    icon_key = icon_key or (locales.get("zh_CN") or {}).get("icon_save_key")
    for lang in LANGUAGES:
        locale = locales.get(lang) or {}
        if (
            not icon_key or locale.get("icon_save_key") != icon_key or len(set(screenshot_keys(locale))) < 3
            or not locale.get("name") or not locale.get("brief_info") or not locale.get("desc_info")
            or (locale.get("update_desc") or "").strip() != notes[lang]["update_desc"]
        ):
            raise StoreError(f"The store did not record the {lang} listing text, icon, screenshots or release note.")

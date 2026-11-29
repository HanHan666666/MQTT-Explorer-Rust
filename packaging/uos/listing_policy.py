from appstore.capabilities import baseline_selectable, system_lines_for_arch
from appstore.models import TargetRecord
from appstore.platforms import normalize_package_arch, resolve_store_arch
from appstore.update_payload import baseline_ids_from_value, normalize_origin_pkg

from release_assets import PROJECT


REGIONS = ("1", "2")
LANGUAGES = ("zh_CN", "en_US")
ICON_CREDIT = (
    "Icon: classic MQTT Explorer v0.3.5, © 2019 Thomas Nordquist, CC BY-ND 4.0. "
    "https://github.com/thomasnordquist/MQTT-Explorer/releases/tag/v0.3.5"
)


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
        description = previous.get("desc_info") or fields["desc_info"]
        fields["desc_info"] = description if ICON_CREDIT in description else f"{description}\n\n{ICON_CREDIT}"
    return texts


def screenshot_keys(locale):
    shots = [
        (int(shot["sort"]) if shot.get("sort") is not None else index, shot["screen_shot_key"])
        for index, shot in enumerate(locale.get("appScreenShotList") or []) if shot.get("screen_shot_key")
    ]
    return tuple(key for _, key in sorted(shots))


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


def store_codes(value):
    entries = value.split(",") if isinstance(value, str) else (value or [])
    return {str(entry["code"] if isinstance(entry, dict) else entry).strip() for entry in entries}


def store_baselines(raw, expected):
    entries = raw.get("baseline") or []
    scoped = set()
    if isinstance(entries, list):
        for entry in entries:
            if isinstance(entry, dict):
                code = entry.get("system_platform") or entry.get("systemPlatform")
                if code is not None:
                    scoped.update((str(code), identifier) for identifier in baseline_ids_from_value([entry]))
    entry_ids = set(baseline_ids_from_value(entries))
    flat_ids = set(baseline_ids_from_value(raw.get("supBlineVer")))
    if flat_ids and not entry_ids.issubset(flat_ids):
        raise StoreError("The store returned inconsistent package baseline fields.")
    for identifier in (entry_ids | flat_ids) - {identifier for _, identifier in scoped}:
        matches = {pair for pair in expected if pair[1] == identifier}
        if len(matches) != 1:
            raise StoreError("The store returned a baseline without an unambiguous system.")
        scoped.update(matches)
    return scoped


def verify_listing_policy(group, detail, *, icon_key=None):
    rows = store_packages(group, detail)
    raw_by_arch = {
        normalize_package_arch(normalize_origin_pkg(raw)["pkg_arch"]): raw for raw in detail["app_origin_pkgs"]
    }
    all_systems, all_baselines = set(), set()
    for item in group.packages:
        arch = item.package.package_key
        row = rows[arch]
        systems = {target.sup_sys_code for target in item.targets}
        baselines = {(target.sup_sys_code, baseline) for target in item.targets for baseline in target.baseline_ids}
        actual = store_baselines(raw_by_arch[arch], baselines)
        if set(row["system_platform"]) != systems or actual != baselines or row["unsupportBaseline"]:
            raise StoreError(f"Store package {arch} differs from the requested systems, baselines or exclusions.")
        all_systems.update(systems)
        all_baselines.update(baseline for _, baseline in baselines)

    basic = detail.get("app_basic_info") or {}
    fit = detail.get("app_fit_info") or {}
    regions = store_codes(fit.get("region"))
    if regions != set(REGIONS) or store_codes(basic.get("region")) != regions:
        raise StoreError("The store did not record both release regions.")
    if store_codes(fit.get("system_platform")) != all_systems:
        raise StoreError("The listing system summary differs from the package systems.")
    if store_codes(fit.get("arch")) != {resolve_store_arch(arch).code for arch in rows}:
        raise StoreError("The listing architecture summary differs from the package architectures.")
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
            or not locale.get("name") or not locale.get("brief_info") or ICON_CREDIT not in (locale.get("desc_info") or "")
            or (locale.get("update_desc") or "").strip() != notes[lang]["update_desc"]
        ):
            raise StoreError(f"The store did not record the {lang} listing text, icon, screenshots or release note.")

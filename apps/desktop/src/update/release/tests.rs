use super::{
    MAX_PACKAGE, PackageVerifier, is_asset_redirect, latest, manifest_digest, release_from_url,
};
use release_http::Url;
use semver::Version;
use sha2::{Digest, Sha256};

const TAG_ROOT: &str = "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag";
const ASSET_ROOT: &str = "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/download";
const WINDOWS_SUFFIX: &str = "windows-x64-setup.exe";
const WINDOWS_ASSET: &str = "mqtt-explorer-rust-2.10.0-windows-x64-setup.exe";
const SHA256_ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn url(address: &str) -> Url {
    Url::parse(address).expect("fixture is a well-formed URL")
}

#[test]
fn offers_only_newer_stable_tags() {
    let current = Version::new(2, 9, 0);
    for (tag, offered) in [
        ("v2.10.0", true),
        ("v2.9.0", false),
        ("v2.8.9", false),
        ("v2.10.0-rc.1", false),
        ("v2.10.0+build.1", false),
    ] {
        let target = url(&format!("{TAG_ROOT}/{tag}"));
        let result = release_from_url(&target, &current, None).expect("fixture has a valid tag");
        assert_eq!(result.is_some(), offered, "tag {tag}");
    }
}

#[test]
fn rejects_noncanonical_release_locations() {
    for address in [
        "http://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0",
        "https://github.com:444/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0",
        "https://user@github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0",
        "https://github.com.example.invalid/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0",
        "https://github.com/other/MQTT-Explorer-Rust/releases/tag/v2.10.0",
        "https://github.com/HanHan666666/other/releases/tag/v2.10.0",
        "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest",
        "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/2.10.0",
        "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/%762.10.0",
        "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0/extra",
        "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0?test=1",
        "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/tag/v2.10.0#section",
    ] {
        let result = release_from_url(&url(address), &Version::new(2, 9, 0), Some(WINDOWS_SUFFIX));
        assert!(!result.is_ok_and(|release| release.is_some()), "{address}");
    }
}

#[test]
fn builds_the_platform_asset_and_manifest_urls_for_the_exact_tag() {
    let page = format!("{TAG_ROOT}/v2.10.0");
    let target = url(&page);
    let current = Version::new(2, 9, 0);
    for (suffix, name) in [
        (WINDOWS_SUFFIX, WINDOWS_ASSET),
        (
            "macos-arm64.dmg",
            "mqtt-explorer-rust-2.10.0-macos-arm64.dmg",
        ),
        ("macos-x64.dmg", "mqtt-explorer-rust-2.10.0-macos-x64.dmg"),
    ] {
        let release = release_from_url(&target, &current, Some(suffix))
            .expect("fixture is the canonical release URL")
            .expect("fixture release is newer and stable");
        let package = release
            .package
            .expect("fixture specifies a platform suffix");
        assert_eq!(release.version, Version::new(2, 10, 0));
        assert_eq!(release.page, page);
        assert_eq!(package.name, name);
        assert_eq!(package.url, format!("{ASSET_ROOT}/v2.10.0/{name}"));
        assert_eq!(
            package.manifest_url,
            format!("{ASSET_ROOT}/v2.10.0/SHA256SUMS.txt")
        );
    }
    let release = release_from_url(&target, &current, None)
        .expect("fixture is the canonical release URL")
        .expect("fixture release is newer and stable");
    assert_eq!(release.page, page);
    assert!(release.package.is_none());
}

#[test]
fn reads_a_single_gnu_sha256_line_for_the_exact_asset() {
    let expected: [u8; 32] = Sha256::digest(b"abc").into();
    let manifest = format!(
        "{}  {WINDOWS_ASSET}.extra\n{SHA256_ABC}  {WINDOWS_ASSET}\n",
        "0".repeat(64)
    );
    assert_eq!(
        manifest_digest(&manifest, WINDOWS_ASSET).expect("fixture has one exact entry"),
        expected
    );
}

#[test]
fn rejects_missing_invalid_or_duplicate_manifest_entries() {
    let exact = format!("{SHA256_ABC}  {WINDOWS_ASSET}\n");
    for (case, manifest) in [
        (
            "similar name only",
            format!("{SHA256_ABC}  {WINDOWS_ASSET}.extra\n"),
        ),
        ("duplicate", format!("{exact}{exact}")),
        ("short digest", format!("ba78  {WINDOWS_ASSET}\n")),
        (
            "non-hex digest",
            format!("{}  {WINDOWS_ASSET}\n", "z".repeat(64)),
        ),
        ("one space", format!("{SHA256_ABC} {WINDOWS_ASSET}\n")),
        ("binary marker", format!("{SHA256_ABC} *{WINDOWS_ASSET}\n")),
    ] {
        assert!(manifest_digest(&manifest, WINDOWS_ASSET).is_err(), "{case}");
    }
}

#[test]
fn allows_only_https_redirects_to_github_asset_hosts() {
    for (address, allowed) in [
        (
            "https://release-assets.githubusercontent.com/asset?sig=fixture",
            true,
        ),
        ("https://objects.githubusercontent.com:443/asset", true),
        ("http://release-assets.githubusercontent.com/asset", false),
        ("https://objects.githubusercontent.com:444/asset", false),
        (
            "https://user@release-assets.githubusercontent.com/asset",
            false,
        ),
        ("https://github.com/asset", false),
        (
            "https://release-assets.githubusercontent.com.example.invalid/asset",
            false,
        ),
    ] {
        assert_eq!(
            is_asset_redirect(&url(address)),
            allowed,
            "redirect {address}"
        );
    }
}

#[test]
fn verifies_length_and_digest_without_writing_excess_bytes() {
    let expected = Sha256::digest(b"abc").into();
    let copy_verified = |bytes: &[u8], output: &mut Vec<u8>| {
        let mut verifier = PackageVerifier::new(expected, 3);
        for chunk in bytes.chunks(2) {
            verifier.write(chunk, output)?;
        }
        verifier.finish()
    };
    let mut output = Vec::new();
    copy_verified(b"abc", &mut output).expect("fixture bytes match the size and digest");
    assert_eq!(output.as_slice(), b"abc");

    for input in [&b"ab"[..], &b"abcd"[..], &b"abd"[..]] {
        let mut output = Vec::new();
        assert!(
            copy_verified(input, &mut output).is_err(),
            "bytes {input:?}"
        );
        assert!(output.len() <= 3);
    }
    let mut output = Vec::new();
    let mut verifier = PackageVerifier::new(expected, 3);
    assert!(verifier.write(b"abcd", &mut output).is_err());
    assert!(output.is_empty());
}

#[tokio::test]
#[ignore = "checks the public GitHub release and saves its verified installer without launching it"]
async fn streams_and_verifies_public_release() -> super::UpdateResult<()> {
    let release = latest(&Version::new(0, 0, 0), Some(WINDOWS_SUFFIX))
        .await?
        .ok_or("No public release found")?;
    let package = release
        .package
        .ok_or("No package for the Windows x64 suffix")?;
    let verified = package.download().await?;
    assert_eq!(verified.path, verified.directory.path().join(&package.name));
    assert!((1..=MAX_PACKAGE).contains(&verified.path.metadata()?.len()));
    Ok(())
}

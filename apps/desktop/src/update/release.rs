use release_http::{Client, Response, StatusCode, Url, header::LOCATION, redirect::Policy};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{cmp::Ordering, error::Error, fs::File, io::Write, path::PathBuf, time::Duration};

const REPOSITORY: &str = "https://github.com/HanHan666666/MQTT-Explorer-Rust";
const LATEST: &str = "https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest";
const TAG_PATH: &str = "/HanHan666666/MQTT-Explorer-Rust/releases/tag/v";
const MAX_MANIFEST: usize = 64 * 1024;
const MAX_PACKAGE: u64 = 128 * 1024 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);

pub(super) type UpdateResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

pub(super) struct Release {
    pub version: Version,
    pub page: String,
    pub package: Option<Package>,
}

#[derive(Clone)]
pub(super) struct Package {
    name: String,
    url: String,
    manifest_url: String,
}

pub(super) struct VerifiedDownload {
    pub directory: tempfile::TempDir,
    pub path: PathBuf,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub sha256: [u8; 32],
}

pub(super) async fn check(suffix: Option<&str>) -> UpdateResult<Option<Release>> {
    latest(&Version::parse(env!("CARGO_PKG_VERSION"))?, suffix).await
}

async fn latest(current: &Version, suffix: Option<&str>) -> UpdateResult<Option<Release>> {
    let response = client()?
        .head(LATEST)
        .timeout(CHECK_TIMEOUT)
        .send()
        .await
        .and_then(Response::error_for_status)
        .map_err(release_http::Error::without_url)?;
    if !response.status().is_redirection() {
        return Err("GitHub did not redirect to a release tag".into());
    }
    let url = location(&response).ok_or("GitHub did not return a release tag URL")?;
    release_from_url(&url, current, suffix)
}

fn release_from_url(
    url: &Url,
    current: &Version,
    suffix: Option<&str>,
) -> UpdateResult<Option<Release>> {
    if !is_https(url)
        || url.host_str() != Some("github.com")
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Unexpected GitHub release tag URL".into());
    }
    let version = Version::parse(
        url.path()
            .strip_prefix(TAG_PATH)
            .ok_or("Unexpected GitHub release tag path")?,
    )?;
    if !version.pre.is_empty()
        || !version.build.is_empty()
        || version.cmp_precedence(current) != Ordering::Greater
    {
        return Ok(None);
    }
    let package = suffix.map(|suffix| {
        let name = format!("mqtt-explorer-rust-{version}-{suffix}");
        let base = format!("{REPOSITORY}/releases/download/v{version}");
        let url = format!("{base}/{name}");
        Package {
            name,
            url,
            manifest_url: format!("{base}/SHA256SUMS.txt"),
        }
    });
    Ok(Some(Release {
        page: format!("{REPOSITORY}/releases/tag/v{version}"),
        version,
        package,
    }))
}

fn location(response: &Response) -> Option<Url> {
    Url::parse(response.headers().get(LOCATION)?.to_str().ok()?).ok()
}

fn client() -> UpdateResult<Client> {
    Ok(Client::builder()
        .user_agent(concat!("mqtt-explorer-rust/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(5))
        .referer(false)
        .redirect_policy(Policy::none())
        .build()?)
}

fn is_https(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
}

fn is_asset_redirect(url: &Url) -> bool {
    is_https(url)
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

async fn asset(client: &Client, url: &str) -> UpdateResult<Response> {
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(release_http::Error::without_url)?;
    for _ in 0..2 {
        if !response.status().is_redirection() {
            break;
        }
        let redirect = location(&response)
            .filter(is_asset_redirect)
            .ok_or("Unexpected GitHub asset redirect")?;
        response = client
            .get(redirect)
            .send()
            .await
            .map_err(release_http::Error::without_url)?;
    }
    if response.status() != StatusCode::OK {
        return Err(format!(
            "GitHub did not return the release asset (HTTP {})",
            response.status()
        )
        .into());
    }
    Ok(response)
}

async fn manifest(client: &Client, url: &str) -> UpdateResult<String> {
    let mut response = asset(client, url).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(release_http::Error::without_url)?
    {
        if chunk.len() > MAX_MANIFEST - bytes.len() {
            return Err("The release checksum manifest is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8(bytes)?)
}

fn manifest_digest(manifest: &str, name: &str) -> UpdateResult<[u8; 32]> {
    let mut matches = manifest.lines().filter_map(|line| {
        let (hex, filename) = line.split_once("  ")?;
        (filename == name).then_some(hex)
    });
    let hex = matches
        .next()
        .ok_or("The release has no checksum for this package")?;
    if matches.next().is_some()
        || hex.len() != 64
        || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("The release package has an invalid or ambiguous SHA-256".into());
    }
    let mut decoded = [0; 32];
    for (index, byte) in decoded.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16)?;
    }
    Ok(decoded)
}

impl Package {
    pub async fn download(&self) -> UpdateResult<VerifiedDownload> {
        tokio::time::timeout(DOWNLOAD_TIMEOUT, self.download_package())
            .await
            .map_err(|_| "Timed out downloading the update from GitHub")?
    }

    async fn download_package(&self) -> UpdateResult<VerifiedDownload> {
        let client = client()?;
        let expected = manifest_digest(&manifest(&client, &self.manifest_url).await?, &self.name)?;
        let mut response = asset(&client, &self.url).await?;
        let size = response
            .content_length()
            .filter(|size| (1..=MAX_PACKAGE).contains(size))
            .ok_or("GitHub did not provide a valid update package size")?;
        let mut temp = tempfile::Builder::new();
        temp.prefix("mqtt-explorer-update-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            temp.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let directory = temp.tempdir()?;
        let path = directory.path().join(&self.name);
        let mut file = File::create_new(&path)?;
        let mut verifier = PackageVerifier::new(expected, size);
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(release_http::Error::without_url)?
        {
            verifier.write(&chunk, &mut file)?;
        }
        verifier.finish()?;
        file.sync_all()?;
        Ok(VerifiedDownload {
            directory,
            path,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            sha256: expected,
        })
    }
}

struct PackageVerifier {
    expected: [u8; 32],
    bytes_left: u64,
    hash: Sha256,
}

impl PackageVerifier {
    fn new(expected: [u8; 32], size: u64) -> Self {
        Self {
            expected,
            bytes_left: size,
            hash: Sha256::new(),
        }
    }

    fn write(&mut self, chunk: &[u8], file: &mut impl Write) -> UpdateResult<()> {
        let length = chunk.len() as u64;
        if length > self.bytes_left {
            return Err("The update package exceeded its expected size".into());
        }
        file.write_all(chunk)?;
        self.hash.update(chunk);
        self.bytes_left -= length;
        Ok(())
    }

    fn finish(self) -> UpdateResult<()> {
        if self.bytes_left != 0 {
            return Err("The update package was incomplete".into());
        }
        if self.hash.finalize()[..] != self.expected {
            return Err("The update package did not match its GitHub SHA-256".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

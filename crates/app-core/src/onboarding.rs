use crate::config::{ConfigError, ConfigStore, CredentialVault, MAX_SUBSCRIPTIONS};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use domain::{
    ConnectionId, ConnectionProfile, CredentialReference, ProtocolVersion, QoS, Subscription,
    TlsOptions, TopicFilter, Transport,
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const PUBLIC_BROKER: &str = "test.mosquitto.org";
const MQTT_PORT: u16 = 1883;
const MAX_SETTINGS_BYTES: u64 = 2 * 1024 * 1024;
const MAX_PROFILE_BYTES: usize = 32 * 1024;
const MAX_CERTIFICATE_BYTES: usize = 128 * 1024;

struct ImportProfile {
    profile: ConnectionProfile,
    filters: Vec<Subscription>,
    password: Option<String>,
    tls_files: ElectronTlsFiles,
}

#[derive(Deserialize)]
struct ElectronSettings {
    #[serde(rename = "ConnectionManager_connections")]
    connections: Option<BTreeMap<String, serde_json::Value>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElectronConnection {
    #[serde(rename = "type")]
    kind: String,
    host: String,
    port: Port,
    name: String,
    protocol: String,
    #[serde(default)]
    encryption: bool,
    cert_validation: Option<bool>,
    base_path: Option<String>,
    client_id: Option<String>,
    username: Option<String>,
    password: Option<String>,
    subscriptions: Option<Vec<ElectronSubscription>>,
    #[serde(flatten)]
    tls_files: ElectronTlsFiles,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ElectronTlsFiles {
    self_signed_certificate: Option<EmbeddedFile>,
    client_certificate: Option<EmbeddedFile>,
    client_key: Option<EmbeddedFile>,
}

#[derive(Deserialize)]
struct EmbeddedFile {
    data: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Port {
    Number(u16),
    Text(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ElectronSubscription {
    Filter(String),
    WithQos { topic: String, qos: u8 },
}

pub(crate) fn initialize(
    config: &mut ConfigStore,
    vault: &impl CredentialVault,
    data_dir: &Path,
) -> Result<(), ConfigError> {
    initialize_from(config, vault, data_dir, || {
        let paths = directories::BaseDirs::new()
            .map(|dirs| electron_paths(dirs.config_dir()))
            .unwrap_or_default();
        read_first_settings(&paths)
    })
}

fn initialize_from(
    config: &mut ConfigStore,
    vault: &impl CredentialVault,
    data_dir: &Path,
    load: impl FnOnce() -> Vec<ImportProfile>,
) -> Result<(), ConfigError> {
    if config.desktop_profiles_initialized()? {
        return Ok(());
    }
    let existing = config.profiles()?;
    let mut incoming = load();
    incoming.retain(|entry| {
        !existing
            .iter()
            .any(|profile| same_connection(profile, &entry.profile))
    });
    let mut tls_staging = Vec::new();
    incoming.retain_mut(
        |entry| match entry.tls_files.stage(data_dir, &mut entry.profile) {
            Ok(staging) => {
                tls_staging.extend(staging);
                true
            }
            Err(_) => {
                eprintln!(
                    "Skipped a legacy MQTT Explorer connection with unreadable certificate data."
                );
                false
            }
        },
    );
    if !existing.iter().any(is_public_broker)
        && !incoming
            .iter()
            .any(|entry| entry.password.is_none() && is_public_broker(&entry.profile))
    {
        incoming.push(public_broker()?);
    }
    let mut staged = Vec::new();
    let batch: Vec<_> = incoming.into_iter().map(|mut entry| {
        if let Some(password) = entry.password {
            let reference = CredentialReference(uuid::Uuid::new_v4().to_string());
            if vault.set(&reference, &password).is_ok() {
                entry.profile.password = Some(reference.clone());
                staged.push(reference);
            } else {
                eprintln!("An imported broker password could not be saved; enter it again before connecting.");
            }
        }
        (entry.profile, entry.filters)
    }).collect();
    let result = config.initialize_desktop_profiles(&batch);
    if matches!(result, Ok(true)) {
        for staging in tls_staging {
            staging.keep();
        }
    } else {
        for reference in staged {
            if vault.delete(&reference).is_err() {
                eprintln!(
                    "Could not remove an unused broker credential after profile setup failed."
                );
            }
        }
    }
    result.map(|_| ())
}

fn electron_paths(config_root: &Path) -> [PathBuf; 3] {
    ["mqtt-explorer", "MQTT Explorer", "MQTT-Explorer"]
        .map(|name| config_root.join(name).join("settings.json"))
}

fn read_first_settings(paths: &[PathBuf]) -> Vec<ImportProfile> {
    for path in paths {
        match read_settings(path) {
            Ok(Some(profiles)) if !profiles.is_empty() => return profiles,
            Ok(_) => {}
            Err(_) => eprintln!("Could not read legacy MQTT Explorer connection settings."),
        }
    }
    Vec::new()
}

fn read_settings(path: &Path) -> io::Result<Option<Vec<ImportProfile>>> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > MAX_SETTINGS_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a bounded legacy settings file",
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "legacy settings exceed size limit",
        ));
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let settings: ElectronSettings = serde_json::from_slice(bytes)?;
    let Some(connections) = settings.connections else {
        return Ok(None);
    };
    let profiles = connections
        .into_values()
        .filter_map(|value| {
            let record = serde_json::from_value::<ElectronConnection>(value).ok();
            let profile = record.and_then(ElectronConnection::into_profile);
            if profile.is_none() {
                eprintln!("Skipped an unsupported or invalid legacy MQTT Explorer connection.");
            }
            profile
        })
        .collect();
    Ok(Some(profiles))
}

impl ElectronConnection {
    fn into_profile(self) -> Option<ImportProfile> {
        if self.kind != "mqtt" {
            return None;
        }
        let port = match self.port {
            Port::Number(port) => port,
            Port::Text(text) => text.parse().ok()?,
        };
        if port == 0 {
            return None;
        }
        let host = self.host.trim();
        if host.is_empty() || host.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
            return None;
        }
        let formatted_host;
        let host = if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
            formatted_host = format!("[{ip}]");
            formatted_host.as_str()
        } else {
            host
        };
        let host = url::Host::parse(host).ok()?;
        let tls = TlsOptions {
            ca_certificate: None,
            client_certificate: None,
            client_key: None,
            key_passphrase: None,
        };
        let transport = match (self.protocol.as_str(), self.encryption) {
            ("mqtt", false) => Transport::Tcp {
                host: tcp_host(host),
                port,
            },
            ("mqtt", true) | ("mqtts", _) => Transport::Tls {
                host: tcp_host(host),
                port,
                tls,
            },
            ("ws" | "wss", _) => {
                let encrypted = self.encryption || self.protocol == "wss";
                let scheme = if encrypted { "wss" } else { "ws" };
                let path = self.base_path.as_deref().unwrap_or_default();
                let url = url::Url::parse(&format!("{scheme}://{host}:{port}/{path}")).ok()?;
                if url.fragment().is_some() {
                    return None;
                }
                if encrypted {
                    Transport::SecureWebSocket {
                        url: url.into(),
                        tls,
                    }
                } else {
                    Transport::WebSocket { url: url.into() }
                }
            }
            _ => return None,
        };
        let transport_bytes = match &transport {
            Transport::Tcp { host, .. } | Transport::Tls { host, .. } => host.len(),
            Transport::WebSocket { url } | Transport::SecureWebSocket { url, .. } => url.len(),
        };
        let fields_size = [
            Some(self.name.as_str()),
            self.client_id.as_deref(),
            self.username.as_deref(),
            self.password.as_deref(),
        ]
        .into_iter()
        .flatten()
        .map(str::len)
        .sum::<usize>()
            + transport_bytes;
        if fields_size > MAX_PROFILE_BYTES / 4 {
            return None;
        }
        let name = if self.name.trim().is_empty() {
            self.host
        } else {
            self.name
        };
        let mut profile = profile(name, transport);
        if let Some(client_id) = self.client_id.filter(|value| !value.is_empty()) {
            profile.client_id = client_id;
        }
        profile.validate_certificate = self.cert_validation.unwrap_or(true);
        profile.username = self.username.filter(|value| !value.is_empty());
        let filters = match self.subscriptions {
            Some(filters) => subscriptions(filters)?,
            None => default_filters().ok()?,
        };
        Some(ImportProfile {
            profile,
            filters,
            password: self.password.filter(|value| !value.is_empty()),
            tls_files: self.tls_files,
        })
    }
}

fn tcp_host(host: url::Host<String>) -> String {
    match host {
        url::Host::Ipv6(ip) => ip.to_string(),
        host => host.to_string(),
    }
}

fn subscriptions(filters: Vec<ElectronSubscription>) -> Option<Vec<Subscription>> {
    if filters.len() > MAX_SUBSCRIPTIONS {
        return None;
    }
    let mut subscriptions = BTreeMap::new();
    let mut bytes = 0;
    for subscription in filters {
        let (filter, qos) = match subscription {
            ElectronSubscription::Filter(filter) => (filter, QoS::AtMostOnce),
            ElectronSubscription::WithQos { topic, qos } => (
                topic,
                match qos {
                    0 => QoS::AtMostOnce,
                    1 => QoS::AtLeastOnce,
                    2 => QoS::ExactlyOnce,
                    _ => return None,
                },
            ),
        };
        bytes += filter.len();
        if bytes > MAX_PROFILE_BYTES / 4 {
            return None;
        }
        subscriptions.insert(TopicFilter::new(filter).ok()?, qos);
    }
    Some(
        subscriptions
            .into_iter()
            .map(|(filter, qos)| Subscription { filter, qos })
            .collect(),
    )
}

fn default_filters() -> Result<Vec<Subscription>, ConfigError> {
    ["#", "$SYS/#"]
        .into_iter()
        .map(|filter| {
            let filter = TopicFilter::new(filter)
                .map_err(|_| ConfigError::Settings("invalid default MQTT filter"))?;
            Ok(Subscription {
                filter,
                qos: QoS::AtMostOnce,
            })
        })
        .collect()
}

fn profile(name: String, transport: Transport) -> ConnectionProfile {
    let id = ConnectionId::new();
    ConnectionProfile {
        id,
        name,
        protocol: ProtocolVersion::V311,
        client_id: format!("mxe-{}", &id.0.simple().to_string()[..19]),
        transport,
        validate_certificate: true,
        inactive_tls: None,
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 60,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}

fn same_connection(existing: &ConnectionProfile, imported: &ConnectionProfile) -> bool {
    existing.name == imported.name
        && existing.transport == imported.transport
        && existing.username == imported.username
}

fn is_public_broker(profile: &ConnectionProfile) -> bool {
    profile.username.is_none()
        && profile.password.is_none()
        && profile.proxy.is_none()
        && matches!(&profile.transport, Transport::Tcp { host, port: MQTT_PORT } if host.eq_ignore_ascii_case(PUBLIC_BROKER))
}

fn public_broker() -> Result<ImportProfile, ConfigError> {
    Ok(ImportProfile {
        profile: profile(
            PUBLIC_BROKER.into(),
            Transport::Tcp {
                host: PUBLIC_BROKER.into(),
                port: MQTT_PORT,
            },
        ),
        filters: default_filters()?,
        password: None,
        tls_files: ElectronTlsFiles::default(),
    })
}

impl ElectronTlsFiles {
    fn stage(
        &self,
        data_dir: &Path,
        profile: &mut ConnectionProfile,
    ) -> io::Result<Option<StagedTls>> {
        if self.self_signed_certificate.is_none()
            && self.client_certificate.is_none()
            && self.client_key.is_none()
        {
            return Ok(None);
        }
        let directory = data_dir
            .canonicalize()?
            .join(format!("imported-tls-{}", profile.id.0));
        create_tls_directory(&directory)?;
        let mut staged = StagedTls(Some(directory));
        let tls = TlsOptions {
            ca_certificate: staged.write("ca.pem", self.self_signed_certificate.as_ref())?,
            client_certificate: staged.write("client.pem", self.client_certificate.as_ref())?,
            client_key: staged.write("key.pem", self.client_key.as_ref())?,
            key_passphrase: None,
        };
        match &mut profile.transport {
            Transport::Tls { tls: saved, .. } | Transport::SecureWebSocket { tls: saved, .. } => {
                *saved = tls
            }
            _ => profile.inactive_tls = Some(tls),
        }
        Ok(Some(staged))
    }
}

fn create_tls_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    DirBuilder::new().create(path)
}

struct StagedTls(Option<PathBuf>);

impl StagedTls {
    fn write(
        &mut self,
        name: &str,
        embedded: Option<&EmbeddedFile>,
    ) -> io::Result<Option<PathBuf>> {
        let Some(embedded) = embedded else {
            return Ok(None);
        };
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid embedded TLS file");
        if embedded.data.len() > MAX_CERTIFICATE_BYTES.div_ceil(3) * 4 {
            return Err(invalid());
        }
        let bytes = STANDARD.decode(&embedded.data).map_err(|_| invalid())?;
        if bytes.is_empty() || bytes.len() > MAX_CERTIFICATE_BYTES {
            return Err(invalid());
        }
        let path = self.0.as_ref().ok_or_else(invalid)?.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(Some(path))
    }

    fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for StagedTls {
    fn drop(&mut self) {
        if let Some(directory) = &self.0 {
            for name in ["ca.pem", "client.pem", "key.pem"] {
                if let Err(error) = fs::remove_file(directory.join(name))
                    && error.kind() != io::ErrorKind::NotFound
                {
                    eprintln!("Could not clean up a staged legacy TLS file.");
                }
            }
            if fs::remove_dir(directory).is_err() {
                eprintln!("Could not remove a staged legacy TLS directory.");
            }
        }
    }
}

#[cfg(test)]
mod tests;

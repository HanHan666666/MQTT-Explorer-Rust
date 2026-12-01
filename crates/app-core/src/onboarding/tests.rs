use super::*;
use crate::config::VaultError;
use archive_sqlite::repository::{ArchiveRecord, PayloadLookup, Repository};
use bytes::Bytes;
use domain::{MessageId, MessageMeta, PayloadState, TopicId, TopicName};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, time::SystemTime};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path =
            std::env::temp_dir().join(format!("mqtt-profile-setup-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[derive(Default)]
struct TestVault(Mutex<HashMap<String, String>>);

impl CredentialVault for TestVault {
    fn set(&self, reference: &CredentialReference, password: &str) -> Result<(), VaultError> {
        self.0
            .lock()
            .unwrap()
            .insert(reference.0.clone(), password.into());
        Ok(())
    }

    fn get(&self, reference: &CredentialReference) -> Result<Option<String>, VaultError> {
        Ok(self.0.lock().unwrap().get(&reference.0).cloned())
    }

    fn delete(&self, reference: &CredentialReference) -> Result<(), VaultError> {
        self.0.lock().unwrap().remove(&reference.0);
        Ok(())
    }
}

fn legacy(name: &str, host: &str) -> Value {
    json!({
        "type": "mqtt", "protocol": "mqtt", "encryption": false,
        "certValidation": true, "host": host, "port": 1883,
        "name": name, "clientId": "fixture-classic", "subscriptions": ["#", "$SYS/#"]
    })
}

fn settings_file(parent: &Path, connections: Value) -> (PathBuf, Vec<u8>) {
    let path = electron_paths(parent)[0].clone();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let content = serde_json::to_vec(
        &json!({ "ConnectionManager_connections": connections, "Settings": { "theme": "light" }}),
    )
    .unwrap();
    fs::write(&path, &content).unwrap();
    (path, content)
}

#[test]
fn imports_connection_settings_and_credentials_without_touching_source() {
    let scratch = Scratch::new();
    let mut secure = legacy("Office", "2001:db8::1");
    secure["port"] = json!("9443");
    secure["protocol"] = json!("ws");
    secure["basePath"] = json!("mqtt?transport=1");
    secure["encryption"] = json!(true);
    secure["certValidation"] = json!(false);
    secure["username"] = json!("sample-user");
    secure["password"] = json!("test-password");
    secure["subscriptions"] = json!(["devices/+", "devices/+"]);
    secure["selfSignedCertificate"] =
        json!({ "name": "unused", "data": STANDARD.encode(b"fixture CA\0") });
    secure["clientKey"] =
        json!({ "name": "../../not-a-path", "data": STANDARD.encode(b"fixture key\0") });
    let (source, original) = settings_file(
        &scratch.0,
        json!({
            "office": secure, "mosquitto": legacy(PUBLIC_BROKER, PUBLIC_BROKER),
            "broken": { "type": "mqtt", "port": 99999 }
        }),
    );
    let config_path = scratch.0.join("config.sqlite");
    let mut config = ConfigStore::open(&config_path).unwrap();
    let vault = TestVault::default();
    initialize_from(&mut config, &vault, &scratch.0, || {
        read_first_settings(&electron_paths(&scratch.0))
    })
    .unwrap();
    drop(config);
    let config = ConfigStore::open(&config_path).unwrap();
    let profiles = config.profiles().unwrap();
    assert_eq!(profiles.len(), 2);
    assert_eq!(
        profiles
            .iter()
            .filter(|profile| is_public_broker(profile))
            .count(),
        1
    );
    let office = profiles
        .iter()
        .find(|profile| profile.name == "Office")
        .unwrap();
    assert_eq!(office.protocol, ProtocolVersion::V311);
    assert_eq!(office.client_id, "fixture-classic");
    assert_eq!(office.username.as_deref(), Some("sample-user"));
    assert!(!office.validate_certificate);
    assert_eq!(
        vault
            .get(office.password.as_ref().unwrap())
            .unwrap()
            .as_deref(),
        Some("test-password")
    );
    let Transport::SecureWebSocket { url, tls } = &office.transport else {
        panic!("expected WSS")
    };
    assert_eq!(url, "wss://[2001:db8::1]:9443/mqtt?transport=1");
    assert_eq!(
        fs::read(tls.ca_certificate.as_ref().unwrap()).unwrap(),
        b"fixture CA\0"
    );
    let key = tls.client_key.as_ref().unwrap();
    assert!(key.starts_with(scratch.0.canonicalize().unwrap()));
    assert_eq!(fs::read(key).unwrap(), b"fixture key\0");
    let subscriptions = config.subscriptions(office.id).unwrap();
    assert_eq!(subscriptions.len(), 1);
    assert_eq!(subscriptions[0].filter.as_str(), "devices/+");
    assert_eq!(fs::read(source).unwrap(), original);
    assert!(
        !fs::read(config_path)
            .unwrap()
            .windows(b"test-password".len())
            .any(|window| window == b"test-password")
    );
}

#[test]
fn imports_upstream_qos_profiles_alongside_older_string_subscriptions() {
    let scratch = Scratch::new();
    let mut beta = legacy("Beta broker", "beta.invalid");
    beta["configVersion"] = json!(1);
    beta["subscriptions"] = json!([
        {"topic": "a/#", "qos": 0},
        {"topic": "b/+", "qos": 1},
        {"topic": "c", "qos": 0},
        {"topic": "c", "qos": 2}
    ]);
    let mut invalid = beta.clone();
    invalid["name"] = json!("Invalid QoS");
    invalid["subscriptions"][0]["qos"] = json!(3);
    let (source, original) = settings_file(
        &scratch.0,
        json!({
            "old": legacy("Old broker", "old.invalid"), "beta": beta, "invalid": invalid
        }),
    );
    let path = scratch.0.join("config.sqlite");
    let mut config = ConfigStore::open(&path).unwrap();
    initialize_from(&mut config, &TestVault::default(), &scratch.0, || {
        read_first_settings(&electron_paths(&scratch.0))
    })
    .unwrap();
    drop(config);

    let config = ConfigStore::open(path).unwrap();
    let profiles = config.profiles().unwrap();
    assert_eq!(profiles.len(), 3);
    let filters = |name| {
        let profile = profiles
            .iter()
            .find(|profile| profile.name == name)
            .unwrap();
        config
            .subscriptions(profile.id)
            .unwrap()
            .into_iter()
            .map(|subscription| (subscription.filter.as_str().to_owned(), subscription.qos))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        filters("Old broker"),
        [
            ("#".into(), QoS::AtMostOnce),
            ("$SYS/#".into(), QoS::AtMostOnce)
        ]
    );
    assert_eq!(
        filters("Beta broker"),
        [
            ("a/#".into(), QoS::AtMostOnce),
            ("b/+".into(), QoS::AtLeastOnce),
            ("c".into(), QoS::ExactlyOnce)
        ]
    );
    assert_eq!(fs::read(source).unwrap(), original);
}

#[test]
fn falls_back_to_another_upstream_folder_when_first_file_has_no_usable_profiles() {
    let scratch = Scratch::new();
    settings_file(&scratch.0, json!({"empty-profile": {"host": ""}}));
    let alternate = scratch.0.join("MQTT Explorer").join("settings.json");
    fs::create_dir(alternate.parent().unwrap()).unwrap();
    fs::write(
        &alternate,
        serde_json::to_vec(&json!({
            "ConnectionManager_connections": {"valid": legacy("Alternate", "alternate.invalid")}
        }))
        .unwrap(),
    )
    .unwrap();

    let paths = electron_paths(&scratch.0);
    assert!(paths.contains(&scratch.0.join("MQTT-Explorer").join("settings.json")));
    let profiles = read_first_settings(&paths);
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0].profile.name, "Alternate");
}

#[test]
fn no_source_still_seeds_once_even_after_deleting_profiles() {
    let scratch = Scratch::new();
    let config_path = scratch.0.join("config.sqlite");
    let mut config = ConfigStore::open(&config_path).unwrap();
    let vault = TestVault::default();
    initialize_from(&mut config, &vault, &scratch.0, Vec::new).unwrap();
    let profiles = config.profiles().unwrap();
    let [example] = profiles.as_slice() else {
        panic!("expected one preset")
    };
    assert!(is_public_broker(example));
    assert_eq!(example.name, PUBLIC_BROKER);
    assert_eq!(example.protocol, ProtocolVersion::V311);
    assert_eq!(example.client_id.len(), 23);
    assert_eq!(
        config.subscriptions(example.id).unwrap(),
        default_filters().unwrap()
    );
    config.delete_profile(example.id).unwrap();
    drop(config);
    let (source, _) = settings_file(
        &scratch.0,
        json!({ "later": legacy("Later", "later.invalid") }),
    );
    let mut config = ConfigStore::open(config_path).unwrap();
    initialize_from(&mut config, &vault, &scratch.0, || {
        panic!("completed setup did not read the legacy store")
    })
    .unwrap();
    assert!(config.profiles().unwrap().is_empty());
    let fresh = Scratch::new();
    let mut fresh_config = ConfigStore::open(fresh.0.join("config.sqlite")).unwrap();
    initialize_from(&mut fresh_config, &vault, &fresh.0, || {
        read_first_settings(&[source])
    })
    .unwrap();
    let profiles = fresh_config.profiles().unwrap();
    assert_eq!(profiles.len(), 2);
    assert!(profiles.iter().any(|profile| profile.name == "Later"));
}

#[test]
fn refused_write_keeps_profiles_and_history_and_allows_retry_after_reopen() {
    let scratch = Scratch::new();
    let config_path = scratch.0.join("config.sqlite");
    let history_path = scratch.0.join("history.sqlite");
    let mut config = ConfigStore::open(&config_path).unwrap();
    let vault = TestVault::default();
    let mut original = public_broker().unwrap().profile;
    original.name = "Edited existing broker".into();
    original.client_id = "rust-edited-client".into();
    let unrelated = profile(
        "Unrelated".into(),
        Transport::Tcp {
            host: "unrelated.invalid".into(),
            port: MQTT_PORT,
        },
    );
    config.upsert_profile(&original).unwrap();
    let saved_filters = [Subscription {
        filter: TopicFilter::new("rust/edited/#").unwrap(),
        qos: QoS::AtLeastOnce,
    }];
    config
        .set_subscriptions(original.id, &saved_filters)
        .unwrap();
    config.upsert_profile(&unrelated).unwrap();
    let mut archive = Repository::open(&history_path).unwrap();
    let records = [
        (&original, &b"\0\xffaffected"[..]),
        (&unrelated, &b"\x80unrelated"[..]),
    ]
    .map(|(profile, payload)| ArchiveRecord {
        topic: TopicName::new("fixture/data").unwrap(),
        payload: Bytes::from_static(payload),
        meta: MessageMeta {
            id: MessageId::new(),
            connection_id: profile.id,
            topic_id: TopicId(1),
            received_at: SystemTime::UNIX_EPOCH,
            qos: QoS::AtMostOnce,
            retain: false,
            duplicate: false,
            payload_len: payload.len() as u64,
            properties: None,
            payload_state: PayloadState::PendingArchive,
        },
    });
    archive.append_batch(&records).unwrap();
    drop(archive);
    let mut incoming = legacy("New", "new.invalid");
    incoming["password"] = json!("staged-password");
    incoming["clientKey"] = json!({ "data": STANDARD.encode(b"staged-key") });
    let (source, _) = settings_file(
        &scratch.0,
        json!({ "incoming": incoming, "existing": legacy(&original.name, PUBLIC_BROKER) }),
    );
    let refusal = rusqlite::Connection::open(&config_path).unwrap();
    refusal.execute_batch("CREATE TRIGGER deny_import BEFORE INSERT ON subscriptions BEGIN SELECT RAISE(ABORT, 'fixture refusal'); END;").unwrap();
    let load = || read_first_settings(std::slice::from_ref(&source));
    assert!(initialize_from(&mut config, &vault, &scratch.0, load).is_err());
    drop(config);
    let mut reopened = ConfigStore::open(&config_path).unwrap();
    assert!(!reopened.desktop_profiles_initialized().unwrap());
    assert_eq!(reopened.profiles().unwrap().len(), 2);
    for profile in [&original, &unrelated] {
        assert_eq!(
            reopened.profile(profile.id).unwrap().as_ref(),
            Some(profile)
        );
    }
    let archive = Repository::open(history_path).unwrap();
    for record in &records {
        let PayloadLookup::Present(payload) = archive.payload(record.meta.id).unwrap() else {
            panic!("payload missing after refusal")
        };
        assert_eq!(payload.as_ref(), record.payload.as_ref());
    }
    assert!(vault.0.lock().unwrap().is_empty());
    assert!(!fs::read_dir(&scratch.0).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("imported-tls-")
    }));
    refusal.execute_batch("DROP TRIGGER deny_import;").unwrap();
    initialize_from(&mut reopened, &vault, &scratch.0, load).unwrap();
    assert!(reopened.desktop_profiles_initialized().unwrap());
    let profiles = reopened.profiles().unwrap();
    assert_eq!(profiles.len(), 3);
    assert!(profiles.iter().any(|profile| profile.name == "New"));
    assert_eq!(
        reopened.profile(original.id).unwrap(),
        Some(original.clone())
    );
    assert_eq!(reopened.subscriptions(original.id).unwrap(), saved_filters);
}

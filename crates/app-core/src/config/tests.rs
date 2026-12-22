use super::subscriptions::subscription_identity;
use super::*;
use domain::ProtocolVersion;
use std::{collections::HashMap, sync::Mutex};

#[derive(Default)]
struct MockVault(Mutex<HashMap<String, String>>);
impl CredentialVault for MockVault {
    fn set(&self, reference: &CredentialReference, secret: &str) -> Result<(), VaultError> {
        self.0
            .lock()
            .unwrap()
            .insert(reference.0.clone(), secret.to_owned());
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
fn profile() -> ConnectionProfile {
    ConnectionProfile {
        id: ConnectionId::new(),
        name: "local".into(),
        protocol: ProtocolVersion::V5,
        client_id: "client".into(),
        transport: Transport::WebSocket {
            url: "ws://localhost:8080/mqtt".into(),
        },
        username: Some("user".into()),
        password: Some(CredentialReference("profile-password-reference".into())),
        proxy: None,
        keep_alive_seconds: 30,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    }
}
#[test]
fn ownership_journal_refusal_identity_and_profile_deletion_survive_reopen() {
    let path = std::env::temp_dir().join(format!("mqtt-journal-{}.db", uuid::Uuid::new_v4()));
    let p = profile();
    let other = profile();
    let old = session_manager::JournalSubscription {
        filter: TopicFilter::new("old/#").unwrap(),
        qos: QoS::AtLeastOnce,
        confirmed: false,
    };
    let confirmed = session_manager::JournalSubscription {
        filter: TopicFilter::new("confirmed").unwrap(),
        qos: QoS::ExactlyOnce,
        confirmed: true,
    };
    let unrelated = session_manager::JournalSubscription {
        filter: TopicFilter::new("other").unwrap(),
        qos: QoS::AtMostOnce,
        confirmed: true,
    };
    {
        let mut store = ConfigStore::open(&path).unwrap();
        store.upsert_profile(&p).unwrap();
        store.upsert_profile(&other).unwrap();
        let journal = store.subscription_journal(&p).unwrap();
        let other_journal = store.subscription_journal(&other).unwrap();
        assert_eq!(journal.load_owned().unwrap(), None);
        journal.save_owned(&[]).unwrap();
        assert_eq!(journal.load_owned().unwrap(), Some(vec![]));
        journal
            .save_owned(&[old.clone(), confirmed.clone()])
            .unwrap();
        other_journal
            .save_owned(std::slice::from_ref(&unrelated))
            .unwrap();
        assert!(journal.save_owned(&[old.clone(), old.clone()]).is_err());
        store.connection.execute_batch("CREATE TRIGGER refuse_ownership BEFORE UPDATE ON subscription_ownership BEGIN SELECT RAISE(ABORT,'refused'); END;").unwrap();
        assert!(journal.save_owned(&[]).is_err());
    }
    {
        let mut store = ConfigStore::open(&path).unwrap();
        let journal = store.subscription_journal(&p).unwrap();
        assert_eq!(
            journal.load_owned().unwrap(),
            Some(vec![old.clone(), confirmed])
        );
        assert_eq!(
            store
                .subscription_journal(&other)
                .unwrap()
                .load_owned()
                .unwrap(),
            Some(vec![unrelated.clone()])
        );
        store
            .connection
            .execute_batch("DROP TRIGGER refuse_ownership")
            .unwrap();
        let mut changed = p.clone();
        changed.client_id = "different-client".into();
        store.upsert_profile(&changed).unwrap();
        assert_eq!(
            store
                .subscription_journal(&changed)
                .unwrap()
                .load_owned()
                .unwrap(),
            None
        );
        assert!(journal.save_owned(&[]).is_err());
        for change in [
            {
                let mut q = p.clone();
                q.username = Some("different".into());
                q
            },
            {
                let mut q = p.clone();
                q.protocol = ProtocolVersion::V311;
                q
            },
            {
                let mut q = p.clone();
                q.transport = Transport::Tcp {
                    host: "different".into(),
                    port: 1883,
                };
                q
            },
        ] {
            assert_ne!(
                subscription_identity(&p).unwrap(),
                subscription_identity(&change).unwrap()
            );
        }
        store.delete_profile(p.id).unwrap();
    }
    {
        let store = ConfigStore::open(&path).unwrap();
        let count: i64 = store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM subscription_ownership WHERE profile_id=?1",
                [p.id.0.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        assert_eq!(
            store
                .subscription_journal(&other)
                .unwrap()
                .load_owned()
                .unwrap(),
            Some(vec![unrelated])
        );
    }
    std::fs::remove_file(path).unwrap();
}
#[test]
fn profile_subscription_settings_and_mock_vault_round_trip() {
    let path = std::env::temp_dir().join(format!("mqtt-config-{}.db", uuid::Uuid::new_v4()));
    let p = profile();
    let reference = p.password.as_ref().unwrap();
    let vault = MockVault::default();
    let secret = "sensitive-fixture-value-not-a-reference";
    vault.set(reference, secret).unwrap();
    {
        let mut store = ConfigStore::open(&path).unwrap();
        store.upsert_profile(&p).unwrap();
        let sub = Subscription {
            filter: TopicFilter::new("a/+").unwrap(),
            qos: QoS::AtLeastOnce,
        };
        store
            .set_subscriptions(p.id, std::slice::from_ref(&sub))
            .unwrap();
        let settings = AppSettings {
            theme: ThemeMode::Dark,
            ..Default::default()
        };
        store.set_settings(&settings).unwrap();
        assert_eq!(store.profile(p.id).unwrap(), Some(p.clone()));
        assert_eq!(store.profiles().unwrap(), vec![p.clone()]);
        assert_eq!(store.subscriptions(p.id).unwrap(), vec![sub]);
        assert_eq!(store.settings().unwrap(), settings);
    }
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        !bytes
            .windows(secret.len())
            .any(|window| window == secret.as_bytes())
    );
    let mut store = ConfigStore::open(&path).unwrap();
    assert_eq!(vault.get(reference).unwrap().as_deref(), Some(secret));
    assert!(store.delete_profile(p.id).unwrap());
    assert!(store.subscriptions(p.id).unwrap().is_empty());
    vault.delete(reference).unwrap();
    assert_eq!(vault.get(reference).unwrap(), None);
    drop(store);
    let _ = std::fs::remove_file(path);
}
#[test]
fn invalid_settings_and_websocket_credentials_are_rejected() {
    let mut store = ConfigStore::open(":memory:").unwrap();
    let settings = AppSettings {
        hot_bytes: 1,
        ..Default::default()
    };
    assert!(matches!(
        store.set_settings(&settings),
        Err(ConfigError::Settings(_))
    ));
    assert_eq!(store.settings().unwrap(), AppSettings::default());
    let mut p = profile();
    p.transport = Transport::WebSocket {
        url: "ws://user:secret@localhost/mqtt".into(),
    };
    assert!(matches!(
        store.upsert_profile(&p),
        Err(ConfigError::WebSocketUrl)
    ));
    assert!(store.profiles().unwrap().is_empty());
}
#[test]
fn legacy_settings_receive_ui_defaults() {
    let store = ConfigStore::open(":memory:").unwrap();
    let legacy = r#"{"hot_bytes":268435456,"archive_bytes":2147483648,"max_payload_bytes":16777216,"metadata_count":1000000,"read_cache_bytes":33554432,"theme":"Dark"}"#;
    store
        .connection
        .execute("INSERT INTO settings(id,json) VALUES (1,?1)", [legacy])
        .unwrap();
    let saved = store.settings().unwrap();
    assert_eq!(saved.value_view_mode, ValueViewMode::Diff);
    assert_eq!(
        saved,
        AppSettings {
            theme: ThemeMode::Dark,
            time_format: TimeFormat::System,
            ..Default::default()
        }
    );
}
#[test]
fn value_view_mode_survives_reopen_and_merges_with_other_edits() {
    let path = std::env::temp_dir().join(format!("mqtt-value-view-{}.db", uuid::Uuid::new_v4()));
    let mut store = ConfigStore::open(&path).unwrap();
    let base = store.settings().unwrap();
    let edited = AppSettings {
        value_view_mode: ValueViewMode::Preview,
        ..base.clone()
    };
    let current = AppSettings {
        show_activity: false,
        ..base.clone()
    };
    let merged = current.merge_preferences(&base, &edited).unwrap();
    store.set_settings(&merged).unwrap();
    drop(store);
    {
        let mut reopened = ConfigStore::open(&path).unwrap();
        let saved = reopened.settings().unwrap();
        assert_eq!(saved.value_view_mode, ValueViewMode::Preview);
        assert!(!saved.show_activity);
        reopened
            .set_settings(&AppSettings {
                value_view_mode: ValueViewMode::Diff,
                ..saved
            })
            .unwrap();
    }
    assert_eq!(
        ConfigStore::open(&path)
            .unwrap()
            .settings()
            .unwrap()
            .value_view_mode,
        ValueViewMode::Diff
    );
    std::fs::remove_file(path).unwrap();
}
#[test]
fn saved_time_format_names_remain_compatible() {
    for (stored, format) in [
        ("English", TimeFormat::English),
        ("ISO8601", TimeFormat::ISO8601),
        ("UtcEpoch", TimeFormat::UtcEpoch),
    ] {
        let stored = serde_json::Value::String(stored.into());
        assert_eq!(
            serde_json::from_value::<TimeFormat>(stored.clone()).unwrap(),
            format
        );
        assert_eq!(serde_json::to_value(format).unwrap(), stored);
    }
}
#[test]
fn external_diff_preference_survives_reopen_and_merges_with_other_edits() {
    let path = std::env::temp_dir().join(format!("mqtt-config-diff-{}.db", uuid::Uuid::new_v4()));
    let mut store = ConfigStore::open(&path).unwrap();
    let base = store.settings().unwrap();
    let preference = ExternalDiffPreference {
        tool: "idea".into(),
        executable: Some(PathBuf::from("/custom install/idea")),
    };
    let edited = AppSettings {
        external_diff: Some(preference.clone()),
        ..base.clone()
    };
    let current = AppSettings {
        quick_preview: true,
        ..base.clone()
    };
    let merged = current.merge_preferences(&base, &edited).unwrap();
    store.set_settings(&merged).unwrap();
    drop(store);
    let saved = ConfigStore::open(&path).unwrap().settings().unwrap();
    assert_eq!(saved.external_diff, Some(preference));
    assert!(saved.quick_preview);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn ui_settings_round_trip_and_expand_limit_is_validated() {
    let mut store = ConfigStore::open(":memory:").unwrap();
    for (order, time_format) in [
        (TopicOrder::Default, TimeFormat::English),
        (TopicOrder::Alphabetical, TimeFormat::ISO8601),
        (TopicOrder::Messages, TimeFormat::UtcEpoch),
        (TopicOrder::Topics, TimeFormat::Chinese),
    ] {
        let settings = AppSettings {
            auto_expand_limit: 1_000_000,
            topic_order: order,
            show_activity: false,
            quick_preview: true,
            time_format,
            ..Default::default()
        };
        store.set_settings(&settings).unwrap();
        assert_eq!(store.settings().unwrap(), settings);
    }
    let saved = store.settings().unwrap();
    let invalid = AppSettings {
        auto_expand_limit: 1_000_001,
        ..saved.clone()
    };
    assert!(matches!(
        store.set_settings(&invalid),
        Err(ConfigError::Settings(_))
    ));
    assert_eq!(store.settings().unwrap(), saved);
    let zero = AppSettings {
        auto_expand_limit: 0,
        ..saved
    };
    store.set_settings(&zero).unwrap();
    assert_eq!(store.settings().unwrap(), zero);
}
#[test]
fn saved_charts_round_trip_and_validation_preserves_previous_settings() {
    let mut store = ConfigStore::open(":memory:").unwrap();
    let chart = SavedChart {
        connection_id: ConnectionId::new(),
        topic: "sensors/temperature".into(),
        path: Some("reading.value".into()),
        compression: decoder::Compression::Codec(decoder::Codec::Lz4Block),
        interpolation: ChartInterpolation::StepAfter,
        color: Some(0x12_3456),
        y_min: Some(-10.0),
        y_max: Some(100.0),
        time_range_seconds: Some(15 * 60),
        width: ChartWidth::Medium,
    };
    let mut settings = AppSettings {
        saved_charts: vec![chart.clone()],
        ..Default::default()
    };
    store.set_settings(&settings).unwrap();
    assert_eq!(store.settings().unwrap(), settings);
    for invalid in [
        SavedChart {
            topic: "bad/+".into(),
            ..chart.clone()
        },
        SavedChart {
            path: Some("x".repeat(513)),
            ..chart.clone()
        },
        SavedChart {
            color: Some(0x100_0000),
            ..chart.clone()
        },
        SavedChart {
            y_min: Some(f64::NAN),
            ..chart.clone()
        },
        SavedChart {
            y_min: Some(100.0),
            ..chart.clone()
        },
        SavedChart {
            time_range_seconds: Some(0),
            ..chart.clone()
        },
        SavedChart {
            time_range_seconds: Some(MAX_CHART_TIME_RANGE_SECONDS + 1),
            ..chart.clone()
        },
    ] {
        settings.saved_charts = vec![invalid];
        assert!(matches!(
            store.set_settings(&settings),
            Err(ConfigError::Settings(_))
        ));
        assert_eq!(store.settings().unwrap().saved_charts, vec![chart.clone()]);
    }
    settings.saved_charts = vec![chart.clone(); 65];
    assert!(matches!(
        store.set_settings(&settings),
        Err(ConfigError::Settings(_))
    ));
    assert_eq!(store.settings().unwrap().saved_charts, vec![chart]);
}

#[test]
fn older_saved_charts_default_to_all_times_and_auto_decode() {
    let chart: SavedChart = serde_json::from_value(serde_json::json!({
        "connection_id": ConnectionId::new(),
        "topic": "fixture/temperature",
        "interpolation": "Curve",
        "width": "Auto"
    }))
    .unwrap();
    assert_eq!(chart.time_range_seconds, None);
    assert_eq!(chart.compression, decoder::Compression::Auto);
    let encoded = serde_json::to_value(chart).unwrap();
    assert!(encoded.get("time_range_seconds").is_none());
    assert!(encoded.get("compression").is_none());
}
#[test]
fn deleting_profile_atomically_removes_only_its_saved_charts_after_reopen() {
    let path = std::env::temp_dir().join(format!("mqtt-config-charts-{}.db", uuid::Uuid::new_v4()));
    let deleted = profile();
    let retained = profile();
    let chart = |connection_id| SavedChart {
        connection_id,
        topic: "sensor/value".into(),
        path: None,
        compression: decoder::Compression::Auto,
        interpolation: ChartInterpolation::Curve,
        color: None,
        y_min: None,
        y_max: None,
        time_range_seconds: None,
        width: ChartWidth::Auto,
    };
    {
        let mut store = ConfigStore::open(&path).unwrap();
        store.upsert_profile(&deleted).unwrap();
        store.upsert_profile(&retained).unwrap();
        let settings = AppSettings {
            saved_charts: vec![chart(deleted.id), chart(retained.id), chart(deleted.id)],
            ..Default::default()
        };
        store.set_settings(&settings).unwrap();
        assert!(!store.delete_profile(ConnectionId::new()).unwrap());
        assert_eq!(store.settings().unwrap(), settings);
        assert!(store.delete_profile(deleted.id).unwrap());
    }
    {
        let store = ConfigStore::open(&path).unwrap();
        assert!(store.profile(deleted.id).unwrap().is_none());
        assert_eq!(store.profile(retained.id).unwrap(), Some(retained.clone()));
        assert_eq!(
            store.settings().unwrap().saved_charts,
            vec![chart(retained.id)]
        );
    }
    let _ = std::fs::remove_file(path);
}
#[test]
fn invalid_settings_roll_back_profile_deletion() {
    let mut store = ConfigStore::open(":memory:").unwrap();
    let p = profile();
    store.upsert_profile(&p).unwrap();
    store
        .connection
        .execute(
            "INSERT INTO settings(id,json) VALUES (1,?1)",
            ["invalid json"],
        )
        .unwrap();
    assert!(matches!(
        store.delete_profile(p.id),
        Err(ConfigError::Data(_))
    ));
    assert_eq!(store.profile(p.id).unwrap(), Some(p));
}
#[test]
fn will_payload_limit_is_enforced_before_saving() {
    let mut store = ConfigStore::open(":memory:").unwrap();
    let mut p = profile();
    p.will = Some(domain::WillConfig {
        topic: domain::TopicName::new("status").unwrap(),
        payload: "x".repeat(16 * 1024),
        qos: QoS::AtLeastOnce,
        retain: false,
    });
    store.upsert_profile(&p).unwrap();
    let saved = p.clone();
    p.will.as_mut().unwrap().payload.push('x');
    assert!(matches!(
        store.upsert_profile(&p),
        Err(ConfigError::Settings(_))
    ));
    assert_eq!(store.profile(p.id).unwrap(), Some(saved));
}
#[test]
fn future_schema_is_rejected() {
    let path = std::env::temp_dir().join(format!("mqtt-config-future-{}.db", uuid::Uuid::new_v4()));
    {
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", 2).unwrap();
    }
    assert!(matches!(
        ConfigStore::open(&path),
        Err(ConfigError::SchemaVersion(2))
    ));
    let _ = std::fs::remove_file(path);
}
#[test]
fn oversized_profile_and_subscription_set_leave_previous_values_unchanged() {
    let mut store = ConfigStore::open(":memory:").unwrap();
    let mut p = profile();
    store.upsert_profile(&p).unwrap();
    let original = p.clone();
    p.name = "x".repeat(MAX_JSON_BYTES);
    assert!(matches!(store.upsert_profile(&p), Err(ConfigError::Limit)));
    assert_eq!(store.profile(p.id).unwrap(), Some(original));
    let old = Subscription {
        filter: TopicFilter::new("a").unwrap(),
        qos: QoS::AtMostOnce,
    };
    store
        .set_subscriptions(p.id, std::slice::from_ref(&old))
        .unwrap();
    let huge = Subscription {
        filter: TopicFilter::new("a".repeat(60_000)).unwrap(),
        qos: QoS::AtMostOnce,
    };
    assert!(matches!(
        store.set_subscriptions(p.id, &[huge.clone(), huge]),
        Err(ConfigError::Limit)
    ));
    assert_eq!(store.subscriptions(p.id).unwrap(), vec![old]);
    let invalid = AppSettings {
        metadata_count: 1_000_001,
        ..Default::default()
    };
    assert!(matches!(
        store.set_settings(&invalid),
        Err(ConfigError::Settings(_))
    ));
}

use app_core::{
    CoreError, CoreHandle,
    config::{ConfigError, ConfigStore},
};
use domain::{
    ConnectionId, ConnectionProfile, ProtocolVersion, QoS, Subscription, TopicFilter, Transport,
};

#[test]
fn subscription_limit_preserves_saved_filters() {
    let dir =
        std::env::temp_dir().join(format!("mqtt-subscription-limit-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let profile = ConnectionProfile {
        id: ConnectionId::new(),
        name: "limit test".into(),
        protocol: ProtocolVersion::V311,
        client_id: "limit-test".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port: 1883,
        },
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 30,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    };
    let subscriptions: Vec<_> = (0..1_000)
        .map(|i| Subscription {
            filter: TopicFilter::new(format!("s/{i}")).unwrap(),
            qos: QoS::AtMostOnce,
        })
        .collect();
    let extra = Subscription {
        filter: TopicFilter::new("extra").unwrap(),
        qos: QoS::AtMostOnce,
    };
    {
        let mut store = ConfigStore::open(dir.join("config.sqlite")).unwrap();
        store.upsert_profile(&profile).unwrap();
        store.set_subscriptions(profile.id, &subscriptions).unwrap();
        let mut too_many = subscriptions.clone();
        too_many.push(extra.clone());
        assert!(matches!(
            store.set_subscriptions(profile.id, &too_many),
            Err(ConfigError::Limit)
        ));
        assert_eq!(store.subscriptions(profile.id).unwrap().len(), 1_000);
    }
    let core = CoreHandle::open(dir.clone()).unwrap();
    futures_lite::future::block_on(async {
        assert_eq!(core.subscriptions(profile.id).await.unwrap().len(), 1_000);
        assert!(matches!(
            core.subscriptions(ConnectionId::new()).await,
            Err(CoreError::NotFound)
        ));
        assert!(matches!(
            core.subscribe(profile.id, extra.filter, extra.qos).await,
            Err(CoreError::Configuration)
        ));
        // Replacing an existing filter is still allowed at capacity.
        core.subscribe(
            profile.id,
            subscriptions[0].filter.clone(),
            QoS::AtLeastOnce,
        )
        .await
        .unwrap();
        let saved = core.subscriptions(profile.id).await.unwrap();
        assert!(
            saved
                .iter()
                .any(|s| { s.filter == subscriptions[0].filter && s.qos == QoS::AtLeastOnce })
        );
        core.unsubscribe(profile.id, subscriptions[1].filter.clone())
            .await
            .unwrap();
        core.shutdown().await.unwrap();
    });
    // A fresh worker reads the desired filters from configuration while offline.
    let core = CoreHandle::open(dir.clone()).unwrap();
    futures_lite::future::block_on(async {
        let saved = core.subscriptions(profile.id).await.unwrap();
        assert_eq!(saved.len(), 999);
        assert!(
            saved
                .iter()
                .any(|s| { s.filter == subscriptions[0].filter && s.qos == QoS::AtLeastOnce })
        );
        assert!(!saved.iter().any(|s| s.filter == subscriptions[1].filter));
        core.shutdown().await.unwrap();
    });
    let store = ConfigStore::open(dir.join("config.sqlite")).unwrap();
    let saved = store.subscriptions(profile.id).unwrap();
    assert_eq!(saved.len(), 999);
    assert!(
        saved
            .iter()
            .any(|s| s.filter == subscriptions[0].filter && s.qos == QoS::AtLeastOnce)
    );
    assert!(!saved.iter().any(|s| s.filter.as_str() == "extra"));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn replace_subscriptions_is_atomic_and_survives_reopen() {
    let dir = std::env::temp_dir().join(format!(
        "mqtt-subscription-replace-{}",
        uuid::Uuid::new_v4()
    ));
    let profile = ConnectionProfile {
        id: ConnectionId::new(),
        name: "replace test".into(),
        protocol: ProtocolVersion::V311,
        client_id: "replace-test".into(),
        transport: Transport::Tcp {
            host: "127.0.0.1".into(),
            port: 1883,
        },
        username: None,
        password: None,
        proxy: None,
        keep_alive_seconds: 30,
        validate_certificate: true,
        inactive_tls: None,
        clean_start: true,
        session_expiry_seconds: None,
        will: None,
    };
    let sub = |filter: &str, qos| Subscription {
        filter: TopicFilter::new(filter).unwrap(),
        qos,
    };
    let original = vec![sub("old/+", QoS::AtMostOnce)];
    let replacement = vec![
        sub("new/#", QoS::AtLeastOnce),
        sub("status", QoS::AtMostOnce),
    ];
    let core = CoreHandle::open(dir.clone()).unwrap();
    core.upsert_profile_with_password(profile.clone(), None)
        .await
        .unwrap();
    core.replace_subscriptions(profile.id, original.clone())
        .await
        .unwrap();
    // Duplicate filters fail at the database constraint after deletion, rolling
    // the entire transaction back to the prior set.
    assert!(matches!(
        core.replace_subscriptions(profile.id, vec![original[0].clone(), original[0].clone()])
            .await,
        Err(CoreError::Configuration)
    ));
    assert_eq!(core.subscriptions(profile.id).await.unwrap(), original);
    let too_many = vec![sub("extra", QoS::AtMostOnce); 1_001];
    assert!(matches!(
        core.replace_subscriptions(profile.id, too_many).await,
        Err(CoreError::Configuration)
    ));
    let oversized = vec![
        sub(&"x".repeat(60_000), QoS::AtMostOnce),
        sub(&"y".repeat(60_000), QoS::AtMostOnce),
    ];
    assert!(matches!(
        core.replace_subscriptions(profile.id, oversized).await,
        Err(CoreError::Configuration)
    ));
    assert_eq!(core.subscriptions(profile.id).await.unwrap(), original);
    assert!(matches!(
        core.replace_subscriptions(ConnectionId::new(), replacement.clone())
            .await,
        Err(CoreError::NotFound)
    ));
    core.replace_subscriptions(profile.id, replacement.clone())
        .await
        .unwrap();
    core.connect(profile.id).await.unwrap();
    core.replace_subscriptions(profile.id, original.clone())
        .await
        .unwrap();
    assert_eq!(core.subscriptions(profile.id).await.unwrap(), original);
    assert!(
        core.snapshot(Some(profile.id), None, String::new())
            .await
            .unwrap()
            .connections
            .iter()
            .any(|connection| connection.id == profile.id)
    );
    core.shutdown().await.unwrap();
    let reopened = CoreHandle::open(dir.clone()).unwrap();
    assert_eq!(reopened.subscriptions(profile.id).await.unwrap(), original);
    reopened
        .replace_subscriptions(profile.id, Vec::new())
        .await
        .unwrap();
    assert!(reopened.subscriptions(profile.id).await.unwrap().is_empty());
    reopened.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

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

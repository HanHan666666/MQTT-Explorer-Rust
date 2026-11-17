use domain::{ConnectionProfile, QoS, TopicName, WillConfig};

#[test]
fn old_profiles_load_without_will_and_new_profiles_round_trip() {
    let old = r#"{"id":"00000000-0000-0000-0000-000000000001","name":"test","protocol":"V311","client_id":"test","transport":{"Tcp":{"host":"localhost","port":1883}},"username":null,"password":null,"proxy":null,"keep_alive_seconds":30,"clean_start":true,"session_expiry_seconds":null}"#;
    let mut profile: ConnectionProfile = serde_json::from_str(old).unwrap();
    assert!(profile.will.is_none());
    profile.will = Some(WillConfig {
        topic: TopicName::new("status").unwrap(),
        payload: "offline".into(),
        qos: QoS::AtLeastOnce,
        retain: true,
    });
    let encoded = serde_json::to_string(&profile).unwrap();
    assert_eq!(
        serde_json::from_str::<ConnectionProfile>(&encoded).unwrap(),
        profile
    );
}

use bytes::Bytes;
use domain::{ConnectionId, IncomingMessage, MessageId, QoS, TopicError, TopicFilter, TopicName};

#[test]
fn topic_names_preserve_utf8_and_empty_levels() {
    for value in ["/", "a//b/", "设备/温度", " Mixed /Case ", "$SYS/status"] {
        let name = TopicName::new(value).unwrap();
        assert_eq!(name.as_str(), value);
        let json = serde_json::to_string(&name).unwrap();
        assert_eq!(serde_json::from_str::<TopicName>(&json).unwrap(), name);
    }
    assert_eq!(TopicName::new(""), Err(TopicError::Empty));
    assert_eq!(TopicName::new("a\0b"), Err(TopicError::Null));
    assert_eq!(TopicName::new("a/+"), Err(TopicError::WildcardInName));
    assert_eq!(TopicName::new("a/#"), Err(TopicError::WildcardInName));
    assert!(TopicName::new("a".repeat(65_535)).is_ok());
    assert_eq!(TopicName::new("a".repeat(65_536)), Err(TopicError::TooLong));
    assert_eq!(TopicName::new("é".repeat(32_768)), Err(TopicError::TooLong));
    assert!(serde_json::from_str::<TopicName>(r#""a/+""#).is_err());
}

#[test]
fn filters_validate_wildcard_levels_and_shared_groups() {
    for value in [
        "#",
        "+",
        "/+/",
        "a//+/#",
        "$SYS/#",
        "$share/group/+/状态",
        "$share/g//",
    ] {
        let filter = TopicFilter::new(value).unwrap();
        assert_eq!(filter.as_str(), value);
        assert_eq!(
            serde_json::from_str::<TopicFilter>(&serde_json::to_string(&filter).unwrap()).unwrap(),
            filter
        );
    }
    assert_eq!(
        TopicFilter::new("$share/group/+/状态")
            .unwrap()
            .effective_filter(),
        "+/状态"
    );
    for value in ["a#", "a/+b", "a/#/b", "##", "+#", "a/##"] {
        assert_eq!(TopicFilter::new(value), Err(TopicError::InvalidWildcard));
    }
    for value in [
        "$share/",
        "$share/group",
        "$share//a",
        "$share/+/a",
        "$share/g/",
        "$share/#/a",
    ] {
        assert_eq!(
            TopicFilter::new(value),
            Err(TopicError::InvalidSharedSubscription)
        );
    }
    assert_eq!(TopicFilter::new(""), Err(TopicError::Empty));
    assert_eq!(TopicFilter::new("a\0b"), Err(TopicError::Null));
    assert_eq!(
        TopicFilter::new("x".repeat(65_536)),
        Err(TopicError::TooLong)
    );
    assert!(serde_json::from_str::<TopicFilter>(r#""a/#/b""#).is_err());
}

#[test]
fn identifiers_round_trip_and_binary_message_remains_exact() {
    let first = MessageId::new();
    assert_ne!(first, MessageId::new());
    assert_ne!(ConnectionId::new(), ConnectionId::new());
    assert_eq!(
        serde_json::from_str::<MessageId>(&serde_json::to_string(&first).unwrap()).unwrap(),
        first
    );
    let input = IncomingMessage {
        topic: TopicName::new("/a//b").unwrap(),
        payload: Bytes::from_static(&[0, 255, 1]),
        qos: QoS::AtLeastOnce,
        retain: false,
        duplicate: false,
        properties: None,
    };
    assert_eq!(input.payload.as_ref(), &[0, 255, 1]);
    assert_eq!(input.topic.as_str(), "/a//b");
}

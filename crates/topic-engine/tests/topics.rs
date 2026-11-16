use domain::{MessageId, TopicFilter, TopicName};
use topic_engine::{Error, Limits, TopicTrie, VisibleRowIndex, matches_filter};

fn trie(nodes: usize, segments: usize, bytes: usize) -> TopicTrie {
    TopicTrie::new(Limits {
        max_nodes: nodes,
        max_segments: segments,
        max_segment_bytes: bytes,
    })
    .unwrap()
}
fn record(t: &mut TopicTrie, topic: &str) -> domain::TopicId {
    t.record(&TopicName::new(topic).unwrap(), MessageId::new())
        .unwrap()
}

#[test]
fn mqtt_filter_semantics_preserve_levels_and_system_namespace() {
    for (filter, topic, expected) in [
        ("a/+", "a/", true),
        ("a/+", "a", false),
        ("a/#", "a", true),
        ("a/#", "a//b", true),
        ("+/a", "/a", true),
        ("#", "$SYS/x", false),
        ("+/x", "$SYS/x", false),
        ("$SYS/#", "$SYS/x", true),
        ("a/+/b", "a//b", true),
        ("a/b", "A/b", false),
        ("温度/+", "温度/室内", true),
        ("$share/group/a/+", "a/b", true),
        ("$share/group/#", "$SYS/x", false),
    ] {
        assert_eq!(
            matches_filter(&TopicFilter::new(filter).unwrap(), topic),
            expected,
            "{filter} vs {topic}"
        );
    }
}

#[test]
fn limits_reject_atomically_and_interner_reuses_segments() {
    let mut t = trie(5, 3, 4);
    let id = record(&mut t, "a/b");
    let stats = t.stats();
    let rejected = t.record(&TopicName::new("a/c/d").unwrap(), MessageId::new());
    assert!(rejected.is_err());
    assert_eq!(t.stats(), stats);
    assert_eq!(t.find(&TopicName::new("a/b").unwrap()), Some(id));
    let repeated = record(&mut t, "b/a");
    assert_ne!(id, repeated);
    assert_eq!(t.stats().segment_count, 2);
    assert_eq!(t.stats().segment_bytes, 2);
    let mut byte_limited = trie(20, 20, 4);
    record(&mut byte_limited, "a/b");
    let before = byte_limited.stats();
    assert_eq!(
        byte_limited.record(&TopicName::new("a/xyz").unwrap(), MessageId::new()),
        Err(Error::SegmentBytesLimit)
    );
    assert_eq!(byte_limited.stats(), before);
}

#[test]
fn aggregate_visible_rows_and_selection_survive_collapse_and_refresh() {
    let mut t = trie(100, 100, 1000);
    let leaf = record(&mut t, "a/b/c");
    let sibling = record(&mut t, "a/b/d");
    record(&mut t, "z");
    let mut view = VisibleRowIndex::new(&t);
    let a = view.rows()[0].id;
    assert_eq!(t.get(a).unwrap().subtree_message_count, 2);
    view.expand(&t, a).unwrap();
    let b = view.rows()[1].id;
    view.expand(&t, b).unwrap();
    assert!(view.viewport(2, 2).iter().any(|r| r.id == leaf));
    view.collapse(a).unwrap();
    assert!(view.is_expanded(b));
    assert!(!view.rows().iter().any(|r| r.id == leaf));
    view.expand(&t, a).unwrap();
    assert!(view.rows().iter().any(|r| r.id == leaf));
    record(&mut t, "a/b/e");
    view.refresh(&t).unwrap();
    assert!(view.rows().iter().any(|r| r.id == sibling));
    assert_eq!(t.topic(leaf).as_deref(), Some("a/b/c"));
    assert_eq!(t.find(&TopicName::new("a/b/c").unwrap()), Some(leaf));
}

#[test]
fn one_hundred_thousand_topics_remain_searchable() {
    let mut t = trie(100_010, 100_010, 1_000_000);
    for i in 0..100_000 {
        record(&mut t, &format!("devices/{i:05}"));
    }
    assert_eq!(
        t.matching(&TopicFilter::new("devices/+").unwrap()).len(),
        100_000
    );
    let view = VisibleRowIndex::new(&t);
    assert_eq!(view.rows().len(), 1);
    assert_eq!(view.viewport(0, 20).len(), 1);
}

#[test]
fn visible_index_rejects_another_trie_even_when_ids_overlap() {
    let mut a = trie(20, 20, 100);
    let mut b = trie(20, 20, 100);
    let first = record(&mut a, "a/b");
    record(&mut b, "x/y");
    let mut view = VisibleRowIndex::new(&a);
    assert_eq!(view.expand(&b, first), Err(Error::WrongTrie));
    assert_eq!(view.refresh(&b), Err(Error::WrongTrie));
}

#[test]
fn receive_time_and_direct_counts_are_distinct_from_subtree_counts() {
    let mut t = trie(20, 20, 100);
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(42);
    let a = t
        .record_at(&TopicName::new("a").unwrap(), MessageId::new(), at)
        .unwrap();
    let later = at + std::time::Duration::from_secs(1);
    t.record_at(&TopicName::new("a/b").unwrap(), MessageId::new(), later)
        .unwrap();
    let meta = t.get(a).unwrap();
    assert_eq!(meta.direct_message_count, 1);
    assert_eq!(meta.subtree_message_count, 2);
    assert_eq!(meta.last_received_at, Some(later));
}

// Compare generated level combinations against an independent recursive matcher.
proptest::proptest! {
    #[test]
    fn generated_filters_agree_with_reference(
        filter_parts in proptest::collection::vec(proptest::sample::select(vec!["a", "b", "", "+", "$SYS"]), 1..5),
        topic_parts in proptest::collection::vec(proptest::sample::select(vec!["a", "b", "", "$SYS"]), 1..5),
        tail_hash in proptest::bool::ANY,
    ) {
        fn reference(filter: &[&str], topic: &[&str]) -> bool {
            match filter.split_first() {
                None => topic.is_empty(),
                Some((&"#", _)) => true,
                Some((&head, rest)) => match topic.split_first() {
                    Some((&value, remaining)) if head == "+" || head == value => reference(rest, remaining),
                    _ => false,
                },
            }
        }
        let topic = topic_parts.join("/");
        proptest::prop_assume!(!topic.is_empty());
        let mut effective = filter_parts;
        if tail_hash { effective.push("#"); }
        let filter = effective.join("/");
        proptest::prop_assume!(!filter.is_empty());
        let expected = !(topic.starts_with('$') && !filter.starts_with('$')) && reference(&effective, &topic_parts);
        let parsed = TopicFilter::new(filter).unwrap();
        proptest::prop_assert_eq!(matches_filter(&parsed, &topic), expected);
    }
}

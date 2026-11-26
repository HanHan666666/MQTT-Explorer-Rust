use domain::{MessageId, TopicFilter, TopicName};
use topic_engine::{Error, Limits, RowOrder, TopicTrie, VisibleRowIndex, matches_filter};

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
fn direct_latest_excludes_descendants_and_survives_hydration_and_ensure() {
    use std::time::{Duration, SystemTime};
    let mut t = trie(100, 100, 1000);
    let parent_topic = TopicName::new("a").unwrap();
    let child_topic = TopicName::new("a/b").unwrap();
    let one = MessageId::new();
    let two = MessageId::new();
    let (first, tied) = if one.0 < two.0 {
        (one, two)
    } else {
        (two, one)
    };
    let child_message = MessageId::new();
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
    let parent = t.record_at(&parent_topic, first, at).unwrap();
    let child = t
        .record_at(&child_topic, child_message, at + Duration::from_secs(1))
        .unwrap();
    assert_eq!(t.get(parent).unwrap().direct_latest_message, Some(first));
    assert_eq!(t.get(parent).unwrap().latest_message, Some(child_message));
    t.record_existing(parent, tied, at, true).unwrap();
    assert_eq!(t.get(parent).unwrap().direct_latest_message, Some(tied));
    assert_eq!(t.get(parent).unwrap().direct_last_received_at, Some(at));
    t.ensure(&TopicName::new("a/b/c").unwrap()).unwrap();
    assert_eq!(t.get(parent).unwrap().direct_latest_message, Some(tied));
    assert_eq!(
        t.get(child).unwrap().direct_latest_message,
        Some(child_message)
    );
    t.reset_message_aggregates();
    assert_eq!(t.get(parent).unwrap().direct_latest_message, None);
    t.add_message_aggregate(
        child,
        4,
        Some((child_message, at + Duration::from_secs(1), true)),
    )
    .unwrap();
    t.add_message_aggregate(parent, 2, Some((tied, at, true)))
        .unwrap();
    t.add_message_aggregate(parent, 1, Some((first, at, true)))
        .unwrap();
    let meta = t.get(parent).unwrap();
    assert_eq!(meta.direct_message_count, 3);
    assert_eq!(meta.direct_latest_message, Some(tied));
    assert_eq!(meta.direct_last_received_at, Some(at));
    assert_eq!(meta.latest_message, Some(child_message));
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
fn maximum_length_deep_path_can_be_revealed_iteratively() {
    // The reported path repeats the same one-character segment at the MQTT
    // UTF-8 field limit. Looking it up must retain every level.
    let mut t = trie(100_001, 100_000, 8 * 1024 * 1024);
    let path = "a/".repeat(32_767) + "a";
    let leaf = record(&mut t, &path);
    let mut view = VisibleRowIndex::new(&t);
    assert_eq!(view.rows().len(), 1);
    let index = view.reveal(&t, leaf).unwrap();
    assert_eq!(index, 32_767);
    assert_eq!(view.rows()[index].depth, 32_767);
    assert_eq!(t.topic(leaf).as_deref(), Some(path.as_str()));
    assert_eq!(t.find(&TopicName::new(path).unwrap()), Some(leaf));
}

#[test]
fn repeated_leaf_labels_resolve_by_path_and_only_reveal_the_requested_branch() {
    let mut t = trie(100, 100, 1000);
    let living = record(&mut t, "livingroom/lamps/lamp");
    let kitchen = record(&mut t, "kitchen/lamps/lamp");
    let mut view = VisibleRowIndex::new(&t);
    let index = view.reveal(&t, kitchen).unwrap();
    assert_ne!(living, kitchen);
    assert_eq!(view.rows()[index].id, kitchen);
    assert!(!view.rows().iter().any(|row| row.id == living));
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

#[test]
fn aggregate_hydration_preserves_paths_and_selects_latest_across_topics() {
    let mut t = trie(30, 30, 100);
    let a = t.ensure(&TopicName::new("a").unwrap()).unwrap();
    let child = t.ensure(&TopicName::new("a/b").unwrap()).unwrap();
    let z = t.ensure(&TopicName::new("z").unwrap()).unwrap();
    let newer = MessageId::new();
    let older = MessageId::new();
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(100);
    t.add_message_aggregate(child, 3, Some((newer, at, true)))
        .unwrap();
    t.add_message_aggregate(
        a,
        2,
        Some((older, at - std::time::Duration::from_secs(1), true)),
    )
    .unwrap();
    t.add_message_aggregate(z, 4, None).unwrap();
    let meta = t.get(a).unwrap();
    assert_eq!(meta.direct_message_count, 2);
    assert_eq!(meta.subtree_message_count, 5);
    assert_eq!(meta.latest_message, Some(newer));
    assert_eq!(meta.last_received_at, Some(at));
    let mut view = VisibleRowIndex::new(&t);
    view.expand(&t, a).unwrap();
    view.set_order(&t, RowOrder::Messages).unwrap();
    assert_eq!(view.rows()[0].id, a);
    t.reset_message_aggregates();
    assert_eq!(t.find(&TopicName::new("a/b").unwrap()), Some(child));
    assert_eq!(t.get(a).unwrap().subtree_message_count, 0);
    assert_eq!(t.get(a).unwrap().last_received_at, None);
    assert!(view.is_expanded(a));
    t.add_message_aggregate(child, 1, Some((older, at, true)))
        .unwrap();
    t.add_message_aggregate(z, u64::MAX, Some((newer, at, true)))
        .unwrap();
    t.add_message_aggregate(z, 1, None).unwrap();
    assert_eq!(t.get(z).unwrap().direct_message_count, u64::MAX);
    view.refresh(&t).unwrap();
    assert_eq!(view.rows()[0].id, z);
    assert!(view.is_expanded(a));
    assert_eq!(
        t.add_message_aggregate(domain::TopicId(999), 1, None),
        Err(Error::UnknownTopic)
    );
}

#[test]
fn topic_counts_follow_latest_nonempty_values_even_when_updates_arrive_out_of_order() {
    use std::time::{Duration, UNIX_EPOCH};
    let mut tree = trie(30, 30, 100);
    let at = UNIX_EPOCH + Duration::from_secs(100);
    let branch = tree
        .record_at(&TopicName::new("site").unwrap(), MessageId::new(), at)
        .unwrap();
    let sensor = tree
        .record_at(
            &TopicName::new("site/area/sensor").unwrap(),
            MessageId::new(),
            at,
        )
        .unwrap();
    let area = tree.ensure(&TopicName::new("site/area").unwrap()).unwrap();
    assert_eq!(tree.get(branch).unwrap().subtree_topics_with_payload, 2);
    assert_eq!(tree.get(area).unwrap().subtree_topics_with_payload, 1);

    tree.record_existing(sensor, MessageId::new(), at + Duration::from_secs(2), false)
        .unwrap();
    tree.record_existing(sensor, MessageId::new(), at + Duration::from_secs(1), true)
        .unwrap();
    let summary = tree.get(branch).unwrap();
    assert_eq!(
        (
            summary.subtree_topics_with_payload,
            summary.subtree_message_count
        ),
        (1, 4)
    );
    assert_eq!(tree.get(area).unwrap().subtree_topics_with_payload, 0);

    tree.record_existing(sensor, MessageId::new(), at + Duration::from_secs(3), true)
        .unwrap();
    let summary = tree.get(branch).unwrap();
    assert_eq!(
        (
            summary.subtree_topics_with_payload,
            summary.subtree_message_count
        ),
        (2, 5)
    );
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

#[test]
fn sibling_orders_preserve_hierarchy_and_empty_levels() {
    let mut t = trie(100, 100, 1000);
    record(&mut t, "z/b");
    record(&mut t, "z/a");
    record(&mut t, "a//child");
    record(&mut t, "a/x");
    record(&mut t, "a/x");
    record(&mut t, "m");
    let mut view = VisibleRowIndex::new(&t);
    let z = view.rows()[0].id;
    let a = view.rows()[1].id;
    view.expand(&t, z).unwrap();
    view.expand(&t, a).unwrap();
    let names = |v: &VisibleRowIndex| {
        v.rows()
            .iter()
            .map(|r| (t.topic(r.id).unwrap(), r.depth))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&view),
        vec![
            ("z".into(), 0),
            ("z/b".into(), 1),
            ("z/a".into(), 1),
            ("a".into(), 0),
            ("a/".into(), 1),
            ("a/x".into(), 1),
            ("m".into(), 0)
        ]
    );
    view.set_order(&t, RowOrder::Alphabetical).unwrap();
    assert_eq!(
        names(&view),
        vec![
            ("a".into(), 0),
            ("a/".into(), 1),
            ("a/x".into(), 1),
            ("m".into(), 0),
            ("z".into(), 0),
            ("z/a".into(), 1),
            ("z/b".into(), 1)
        ]
    );
    view.set_order(&t, RowOrder::Messages).unwrap();
    assert_eq!(
        names(&view)[..3],
        [("a".into(), 0), ("a/x".into(), 1), ("a/".into(), 1)]
    );
    assert_eq!(t.get(a).unwrap().subtree_topics_with_payload, 2);
    view.set_order(&t, RowOrder::Topics).unwrap();
    assert_eq!(
        names(&view)[..3],
        [("z".into(), 0), ("z/b".into(), 1), ("z/a".into(), 1)]
    );
    view.set_order(&t, RowOrder::Default).unwrap();
    assert_eq!(names(&view)[0].0, "z");
}

#[test]
fn automatic_expansion_preserves_manual_choices_and_considers_new_branches() {
    let mut t = trie(100, 100, 1000);
    record(&mut t, "a/b/c");
    record(&mut t, "wide/one");
    record(&mut t, "wide/two");
    let mut view = VisibleRowIndex::new(&t);
    let a = view.rows()[0].id;
    let wide = view.rows()[1].id;
    view.auto_expand(&t, 1).unwrap();
    assert!(view.is_expanded(a));
    assert!(!view.is_expanded(wide));
    let b = view.rows()[1].id;
    assert!(view.is_expanded(b));
    view.collapse(a).unwrap();
    record(&mut t, "a/b/c/d");
    view.auto_expand(&t, 1).unwrap();
    assert!(!view.is_expanded(a));
    view.expand(&t, a).unwrap();
    let c = view
        .rows()
        .iter()
        .find(|r| t.topic(r.id).as_deref() == Some("a/b/c"))
        .unwrap()
        .id;
    assert!(view.is_expanded(c));
    view.reset_auto_expansion();
    view.auto_expand(&t, 2).unwrap();
    assert!(view.is_expanded(a));
    assert!(view.is_expanded(wide));
}

#[test]
fn ordering_and_auto_expansion_reject_other_tries_without_mutation() {
    let mut a = trie(20, 20, 100);
    let mut b = trie(20, 20, 100);
    record(&mut a, "z/child");
    record(&mut a, "a/child");
    record(&mut b, "x/y");
    let mut view = VisibleRowIndex::new(&a);
    assert_eq!(
        view.set_order(&b, RowOrder::Alphabetical),
        Err(Error::WrongTrie)
    );
    assert_eq!(view.auto_expand(&b, 5), Err(Error::WrongTrie));
    view.refresh(&a).unwrap();
    assert_eq!(toplevel(&a, &view), vec!["z", "a"]);
    assert!(view.rows().iter().all(|r| r.depth == 0));
}

fn toplevel(t: &TopicTrie, v: &VisibleRowIndex) -> Vec<String> {
    v.rows()
        .iter()
        .filter(|r| r.depth == 0)
        .map(|r| t.topic(r.id).unwrap())
        .collect()
}

use domain::{MessageId, TopicFilter, TopicName};
use std::{error::Error, time::Instant};
use topic_engine::{Limits, TopicTrie, VisibleRowIndex};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 2 {
        return Err("usage: topic-bench <topic-count:1-100000>".into());
    }
    let count: usize = args[1].parse()?;
    if !(1..=100_000).contains(&count) {
        return Err("topic-count must be between 1 and 100000".into());
    }
    let mut trie = TopicTrie::new(Limits {
        max_nodes: count + 2,
        max_segments: count + 1,
        max_segment_bytes: count * 20 + 7,
    })?;
    let start = Instant::now();
    for i in 0..count {
        trie.record(
            &TopicName::new(format!("devices/{i:05}"))?,
            MessageId::new(),
        )?;
    }
    let insert_seconds = start.elapsed().as_secs_f64();
    let start = Instant::now();
    let found = trie.matching(&TopicFilter::new("devices/+")?).len();
    let search_seconds = start.elapsed().as_secs_f64();
    let start = Instant::now();
    let mut rows = VisibleRowIndex::new(&trie);
    let root = rows.rows()[0].id;
    rows.expand(&trie, root)?;
    let expand_seconds = start.elapsed().as_secs_f64();
    let stats = trie.stats();
    println!(
        "{}",
        serde_json::json!({"topic_count": count, "matches": found, "insert_seconds": insert_seconds, "search_seconds": search_seconds, "expand_seconds": expand_seconds, "visible_rows": rows.rows().len(), "nodes_including_root": stats.node_count, "interned_segments": stats.segment_count, "logical_segment_bytes": stats.segment_bytes})
    );
    Ok(())
}

# Windows topic engine measurement — 2026-11-16

A single local Windows release-mode run used the synthetic topic benchmark:

```text
cargo run --release -p topic-engine --bin topic-bench -- 100000
```

The workload inserts 100,000 distinct topics of the form devices/00000 through devices/99999, including UUID generation, scans the devices/+ filter, then expands the devices row. The measured result was:

```json
{"topic_count":100000,"matches":100000,"insert_seconds":0.0512798,"search_seconds":0.0119246,"expand_seconds":0.0024929,"visible_rows":100001,"nodes_including_root":100002,"interned_segments":100001,"logical_segment_bytes":500007}
```

This is one machine and one run of a synthetic in-memory core workload, not a comparison to the original client. Hardware, storage, warm-up and repeated-run variability were not captured in this record. It does not measure RSS, UI rendering, frame rate, network throughput or long-running stability. The segment byte count excludes node, hash table, reference count and allocator overhead.

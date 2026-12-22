use super::*;

pub async fn watch(
    core: &CoreHandle,
    connection: ConnectionId,
    filter: domain::TopicFilter,
    count: usize,
    timeout_ms: u64,
) -> Result<Value, Error> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    let mut receiver = core.agent_events.subscribe();
    let (profiles, subscriptions) = tokio::time::timeout_at(deadline, async {
        let profiles = connections(core).await?;
        let subscriptions = core.subscriptions(connection).await?;
        Ok::<_, Error>((profiles, subscriptions))
    })
    .await
    .map_err(|_| {
        Error::new(
            Code::Busy,
            "The connection state was not available before the watch deadline.",
        )
    })??;
    if !profiles
        .iter()
        .any(|profile| profile.id == connection && profile.state == "connected")
    {
        return Err(Error::new(
            Code::Connection,
            "The profile is not connected.",
        ));
    }
    let (subscriptions, subscription_coverage) = watch_scope(&filter, &subscriptions);
    let mut rows = Vec::new();
    let mut skipped: u64 = 0;
    let mut response_bytes = 0;
    while rows.len() < count {
        match tokio::time::timeout_at(deadline, receiver.recv()).await {
            Ok(Ok(record))
                if record.connection_id == connection
                    && topic_engine::matches_filter(&filter, &record.topic) =>
            {
                let preview = async {
                    match core.payload(record.message_id).await? {
                        PayloadLookup::Present(payload) => {
                            present(&record, payload, Decode::Auto, 1024, Some(&core.decoder)).await
                        }
                        _ => Ok(json!(record)),
                    }
                };
                let Ok(row) = tokio::time::timeout_at(deadline, preview).await else {
                    break;
                };
                let row = row?;
                if !push_row(&mut rows, &mut response_bytes, row) {
                    skipped = skipped.saturating_add(1);
                    break;
                }
            }
            Ok(Ok(_)) => {}
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(count))) => {
                skipped = skipped.saturating_add(count)
            }
            _ => break,
        }
    }
    Ok(
        json!({"timed_out": tokio::time::Instant::now() >= deadline, "skipped": skipped, "messages": rows,
        "configured_subscriptions": subscriptions, "subscription_coverage": subscription_coverage}),
    )
}

fn watch_scope(
    filter: &domain::TopicFilter,
    subscriptions: &[domain::Subscription],
) -> (Value, &'static str) {
    let mut filters = Vec::new();
    let mut covered = false;
    let mut used = 0;
    for subscription in subscriptions {
        covered |= covers_filter(&subscription.filter, filter);
        let row = json!(subscription);
        let size = row.to_string().len() + 1;
        if size <= (4096_usize).saturating_sub(used) {
            used += size;
            filters.push(row);
        }
    }
    let truncated = filters.len() < subscriptions.len();
    let status = if covered {
        "covered_by_configured_filter"
    } else {
        "not_covered_by_single_configured_filter"
    };
    (
        json!({"filters": filters, "truncated": truncated, "total": subscriptions.len()}),
        status,
    )
}

fn covers_filter(configured: &domain::TopicFilter, requested: &domain::TopicFilter) -> bool {
    let configured = configured.effective_filter();
    let requested = requested.effective_filter();
    if configured.starts_with('$') != requested.starts_with('$') {
        return false;
    }
    let mut configured = configured.split('/');
    let mut requested = requested.split('/');
    loop {
        match (configured.next(), requested.next()) {
            (Some("#"), _) | (None, None) => return true,
            (Some("+"), Some(level)) if level != "#" => {}
            (Some(left), Some(right)) if left == right => {}
            _ => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::{Subscription, TopicFilter};

    #[test]
    fn watch_reports_configured_coverage_even_when_filter_list_is_truncated() {
        let first = Subscription {
            filter: TopicFilter::new(format!("devices/{}", "a".repeat(4096))).unwrap(),
            qos: QoS::AtMostOnce,
        };
        let broad = Subscription {
            filter: TopicFilter::new("$share/group/devices/+/status/#").unwrap(),
            qos: QoS::AtLeastOnce,
        };
        let watch = first.filter.clone();
        let subscriptions = [first, broad];
        let (configured, coverage) = watch_scope(&watch, &subscriptions);
        assert_eq!(coverage, "covered_by_configured_filter");
        assert_eq!(configured["total"], 2);
        assert_eq!(configured["truncated"], true);
        assert_eq!(configured["filters"].as_array().unwrap().len(), 1);

        let unrestricted = TopicFilter::new("#").unwrap();
        let system = TopicFilter::new("$SYS/#").unwrap();
        assert!(!covers_filter(&unrestricted, &system));
        assert!(covers_filter(&system, &system));
        let parent = TopicFilter::new("devices/a/status").unwrap();
        assert!(covers_filter(&subscriptions[1].filter, &parent));
        let all_devices = TopicFilter::new("devices/#").unwrap();
        for configured in [&subscriptions[..], &[]] {
            assert_eq!(
                watch_scope(&all_devices, configured).1,
                "not_covered_by_single_configured_filter"
            );
        }
    }
}

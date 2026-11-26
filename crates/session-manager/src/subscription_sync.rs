//! Reconcile only the filters this client could have installed on the broker.

use super::*;

pub(super) type Filters = BTreeMap<TopicFilter, QoS>;

pub(super) enum Update {
    Reconnect {
        session_present: bool,
        desired: Filters,
    },
    Clean,
    Subscribe(Subscription),
    Unsubscribe(TopicFilter),
}

pub(super) struct SyncWork {
    pub(super) task: JoinHandle<Result<(), Error>>,
    cancel: watch::Sender<bool>,
}

impl SyncWork {
    pub(super) fn start(
        client: mqtt::Client,
        journal: Arc<dyn SubscriptionJournal>,
        update: Update,
        limit: usize,
    ) -> Self {
        let (cancel, stop) = watch::channel(false);
        Self {
            task: tokio::spawn(apply(client, journal, update, limit, stop)),
            cancel,
        }
    }

    pub(super) async fn finish(self) {
        self.cancel.send_replace(true);
        // A disk write already in progress must finish before another attempt
        // can load or update this journal. Network waits are cancellable.
        let _ = self.task.await;
    }
}

struct Ownership {
    journal: Arc<dyn SubscriptionJournal>,
    filters: BTreeMap<TopicFilter, JournalSubscription>,
    limit: usize,
}

impl Ownership {
    async fn load(journal: Arc<dyn SubscriptionJournal>, limit: usize) -> Result<Self, Error> {
        let reader = journal.clone();
        let entries = tokio::task::spawn_blocking(move || reader.load())
            .await
            .map_err(|_| Error::SubscriptionJournal)?
            .map_err(|_| Error::SubscriptionJournal)?
            .unwrap_or_default();
        if entries.len() > limit {
            return Err(Error::SubscriptionLimit);
        }
        Ok(Self {
            journal,
            filters: entries.into_iter().map(|e| (e.filter.clone(), e)).collect(),
            limit,
        })
    }

    async fn save(&self) -> Result<(), Error> {
        let entries: Vec<_> = self.filters.values().cloned().collect();
        let journal = self.journal.clone();
        tokio::task::spawn_blocking(move || journal.save(&entries))
            .await
            .map_err(|_| Error::SubscriptionJournal)?
            .map_err(|_| Error::SubscriptionJournal)
    }

    async fn add(
        &mut self,
        client: &mqtt::Client,
        filter: TopicFilter,
        qos: QoS,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(), Error> {
        if !self.filters.contains_key(&filter) && self.filters.len() >= self.limit {
            return Err(Error::SubscriptionLimit);
        }
        // Record intent before sending. If the process exits before SUBACK or
        // before the next commit, the filter stays eligible for reconciliation.
        let previous = self.filters.insert(
            filter.clone(),
            JournalSubscription {
                filter: filter.clone(),
                qos,
                confirmed: false,
            },
        );
        self.save().await?;
        let outcome = wait_for_reply(
            stop,
            client.subscribe_confirmed_v311(filter.as_str(), adapter_qos(qos)),
        )
        .await?;
        match outcome {
            mqtt::SubscriptionOutcome::Accepted => {
                if let Some(entry) = self.filters.get_mut(&filter) {
                    entry.confirmed = true;
                }
                self.save().await
            }
            mqtt::SubscriptionOutcome::Rejected => {
                if let Some(previous) = previous {
                    self.filters.insert(filter, previous);
                } else {
                    self.filters.remove(&filter);
                }
                self.save().await?;
                Err(Error::SubscriptionRejected)
            }
        }
    }

    async fn remove(
        &mut self,
        client: &mqtt::Client,
        filter: &TopicFilter,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<(), Error> {
        wait_for_reply(stop, client.unsubscribe_confirmed_v311(filter.as_str())).await?;
        if self.filters.remove(filter).is_some() {
            self.save().await?;
        }
        Ok(())
    }
}

async fn wait_for_reply<T>(
    stop: &mut watch::Receiver<bool>,
    request: impl std::future::Future<Output = Result<T, mqtt::Error>>,
) -> Result<T, Error> {
    tokio::select! {
        biased;
        _ = stop.changed() => Err(Error::Disconnected),
        reply = timeout(Duration::from_secs(5), request) => match reply {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(_)) | Err(_) => Err(Error::SubscriptionUnconfirmed),
        },
    }
}

async fn apply(
    client: mqtt::Client,
    journal: Arc<dyn SubscriptionJournal>,
    update: Update,
    limit: usize,
    mut stop: watch::Receiver<bool>,
) -> Result<(), Error> {
    match update {
        Update::Clean => match Ownership::load(journal, limit).await {
            Ok(mut owned) if !owned.filters.is_empty() => {
                owned.filters.clear();
                owned.save().await
            }
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        },
        Update::Reconnect {
            session_present,
            desired,
        } => {
            let mut owned = Ownership::load(journal, limit).await?;
            if !session_present && !owned.filters.is_empty() {
                // A fresh session cannot contain old broker subscriptions.
                owned.filters.clear();
                owned.save().await?;
            }
            let obsolete: Vec<_> = owned
                .filters
                .keys()
                .filter(|filter| !desired.contains_key(*filter))
                .cloned()
                .collect();
            for filter in obsolete {
                owned.remove(&client, &filter, &mut stop).await?;
            }
            let mut rejected = false;
            for (filter, qos) in desired {
                if owned
                    .filters
                    .get(&filter)
                    .is_some_and(|entry| entry.confirmed && entry.qos == qos)
                {
                    continue;
                }
                match owned.add(&client, filter, qos, &mut stop).await {
                    Ok(()) => (),
                    Err(Error::SubscriptionRejected) => rejected = true,
                    Err(error) => return Err(error),
                }
            }
            if rejected {
                Err(Error::SubscriptionRejected)
            } else {
                Ok(())
            }
        }
        Update::Subscribe(sub) => {
            Ownership::load(journal, limit)
                .await?
                .add(&client, sub.filter, sub.qos, &mut stop)
                .await
        }
        Update::Unsubscribe(filter) => {
            Ownership::load(journal, limit)
                .await?
                .remove(&client, &filter, &mut stop)
                .await
        }
    }
}

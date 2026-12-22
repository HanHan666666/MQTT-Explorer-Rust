use super::*;

impl Worker {
    pub(super) fn run(
        &mut self,
        mut rx: mpsc::Receiver<Request>,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) -> Option<(Reply<()>, Result<(), CoreError>)> {
        loop {
            let request = self.runtime.block_on(async {
                tokio::select! { value=rx.recv()=>value, _=stop.changed()=>None }
            });
            let Some(request) = request else {
                for h in self.handles.values() {
                    h.stop();
                }
                let _ = self.flush_on_drop();
                return None;
            };
            match request {
                Request::Profiles(tx) => {
                    let _ = tx.send(self.config.profiles().map_err(|_| CoreError::Configuration));
                }
                Request::AgentCatalog(tx) => {
                    let result =
                        self.config
                            .profiles()
                            .map_err(|_| CoreError::Storage)
                            .map(|profiles| {
                                profiles
                                    .iter()
                                    .map(|profile| {
                                        let state = self
                                            .handles
                                            .get(&profile.id)
                                            .map(|handle| handle.status.borrow().state);
                                        crate::agent::Connection::new(profile, state)
                                    })
                                    .collect()
                            });
                    let _ = tx.send(result);
                }
                Request::AgentTarget(id, tx) => {
                    let _ = tx.send(self.agent_target(id));
                }
                Request::AgentHistory(connection, topic, bounds, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.agent_history(connection, &topic, bounds));
                    }
                }
                Request::AgentTopics(connection, prefix, after, limit, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.agent_topics(connection, &prefix, &after, limit));
                    }
                }
                Request::AgentMessage(id, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.agent_message(id));
                    }
                }
                Request::Upsert(profile, password, edit, tx) => {
                    let result = save_profile(
                        &mut self.config,
                        &OsCredentialVault,
                        profile,
                        password.as_deref(),
                        edit.as_deref(),
                    );
                    if let Ok(profile) = &result {
                        self.profile_revisions
                            .insert(profile.id, uuid::Uuid::new_v4());
                    }
                    let _ = tx.send(result);
                }
                Request::Delete(id, tx) => {
                    let _ = tx.send(self.delete_profile(id));
                }
                Request::Settings(tx) => {
                    let _ = tx.send(Ok(self.settings.clone()));
                }
                Request::SetSettings(base, edited, tx) => {
                    let _ = tx.send(self.update_settings(base, edited));
                }
                Request::Connect(id, interactive, target, tx) => {
                    if tx.is_closed() && target.is_some() {
                        continue;
                    }
                    let result = self
                        .check_agent_target(id, target.as_ref())
                        .and_then(|()| self.connect(id, interactive));
                    let _ = tx.send(result);
                }
                Request::Disconnect(id, target, tx) => {
                    if tx.is_closed() && target.is_some() {
                        continue;
                    }
                    if let Err(error) = self.check_agent_target(id, target.as_ref()) {
                        let _ = tx.send(Err(error));
                        continue;
                    }
                    self.generations.remove(&id);
                    self.connected_profiles.remove(&id);
                    let result = if self.handles.remove(&id).is_some() {
                        // Preserve the actor's graceful-DISCONNECT result. A
                        // failed send can trigger the configured Last Will, so
                        // reporting success here would mislead the operator.
                        self.runtime
                            .block_on(self.sessions.stop(id))
                            .map_err(|_| CoreError::Connection)
                    } else {
                        Err(CoreError::NotFound)
                    };
                    let _ = tx.send(result);
                }
                Request::Subscriptions(id, tx) => {
                    let result = (|| {
                        self.config
                            .profile(id)
                            .map_err(|_| CoreError::Configuration)?
                            .ok_or(CoreError::NotFound)?;
                        // ConfigStore bounds the count and total serialized bytes.
                        self.config
                            .subscriptions(id)
                            .map_err(|_| CoreError::Configuration)
                    })();
                    let _ = tx.send(result);
                }
                Request::ReplaceSubscriptions(id, subscriptions, tx) => {
                    let result = (|| {
                        self.config
                            .profile(id)
                            .map_err(|_| CoreError::Configuration)?
                            .ok_or(CoreError::NotFound)?;
                        self.config
                            .set_subscriptions(id, &subscriptions)
                            .map_err(|_| CoreError::Configuration)
                    })();
                    let _ = tx.send(result);
                }
                Request::Subscribe(id, sub, permit, tx) => {
                    let result = (|| {
                        let mut subscriptions = self
                            .config
                            .subscriptions(id)
                            .map_err(|_| CoreError::Configuration)?;
                        if subscriptions.len() >= crate::config::MAX_SUBSCRIPTIONS
                            && !subscriptions.iter().any(|v| v.filter == sub.filter)
                        {
                            return Err(CoreError::Configuration);
                        }
                        subscriptions.retain(|v| v.filter != sub.filter);
                        subscriptions.push(sub.clone());
                        self.config
                            .set_subscriptions(id, &subscriptions)
                            .map_err(|_| CoreError::Configuration)?;
                        Ok::<_, CoreError>(())
                    })();
                    if let Err(e) = result {
                        let _ = tx.send(Err(e));
                    } else if let Some(h) = self.handles.get(&id).cloned() {
                        self.runtime.spawn(async move {
                            let _permit = permit;
                            let _ =
                                tx.send(h.subscribe(sub).await.map_err(CoreError::FilterUpdate));
                        });
                    } else {
                        let _ = tx.send(Ok(()));
                    }
                }
                Request::Unsubscribe(id, filter, permit, tx) => {
                    let result = (|| {
                        let mut subscriptions = self
                            .config
                            .subscriptions(id)
                            .map_err(|_| CoreError::Configuration)?;
                        subscriptions.retain(|v| v.filter != filter);
                        self.config
                            .set_subscriptions(id, &subscriptions)
                            .map_err(|_| CoreError::Configuration)?;
                        Ok::<_, CoreError>(())
                    })();
                    if let Err(e) = result {
                        let _ = tx.send(Err(e));
                    } else if let Some(h) = self.handles.get(&id).cloned() {
                        self.runtime.spawn(async move {
                            let _permit = permit;
                            let _ = tx
                                .send(h.unsubscribe(filter).await.map_err(CoreError::FilterUpdate));
                        });
                    } else {
                        let _ = tx.send(Ok(()));
                    }
                }
                Request::Publish(
                    id,
                    topic,
                    payload,
                    qos,
                    retain,
                    properties,
                    permit,
                    task_permit,
                    target,
                    tx,
                ) => {
                    if tx.is_closed() && target.is_some() {
                        continue;
                    }
                    if let Err(error) = self.check_agent_target(id, target.as_ref()) {
                        let _ = tx.send(Err(error));
                        continue;
                    }
                    if let Some(h) = self.handles.get(&id).cloned() {
                        self.runtime.spawn(async move {
                            let _permit = permit;
                            let _task_permit = task_permit;
                            let _ = tx.send(
                                h.publish_tracked(topic, payload, qos, retain, properties)
                                    .await
                                    .map_err(|_| CoreError::PublishQueue),
                            );
                        });
                    } else {
                        let _ = tx.send(Err(CoreError::NotFound));
                    }
                }
                Request::Snapshot(window, id, topic, search, start, include_history, tx) => {
                    if tx.is_closed() {
                        continue;
                    }
                    let result = id
                        .map_or(Ok(()), |id| self.prepare_topic_trie(id))
                        .and_then(|_| {
                            self.snapshot(&window, id, topic, &search, start, include_history)
                        });
                    let _ = tx.send(result);
                }
                Request::TopicWindow(window, id, search, start, tx) => {
                    let result = self
                        .prepare_topic_trie(id)
                        .and_then(|_| self.topic_rows(&window, Some(id), &search, start));
                    let _ = tx.send(result);
                }
                Request::RevealTopic(window, id, topic, tx) => {
                    let result = (|| {
                        self.prepare_topic_trie(id)?;
                        self.prepare_browse_view(&window, id)?;
                        let trie = self.tries.get(&id).ok_or(CoreError::NotFound)?;
                        let view = self
                            .visible
                            .get_mut(&(*window, id))
                            .ok_or(CoreError::Storage)?;
                        let index = view
                            .rows
                            .reveal(trie, topic)
                            .map_err(|_| CoreError::NotFound)?;
                        let start = index.saturating_sub(TOPIC_WINDOW_SIZE / 2);
                        self.topic_rows(&window, Some(id), "", start)
                            .map(|rows| (index, rows))
                    })();
                    let _ = tx.send(result);
                }
                Request::Expand(window, id, topic, expanded, tx) => {
                    let _ = tx.send(self.set_topic_expanded(&window, id, topic, Some(expanded)));
                }
                Request::ExpandAndRead(window, id, topic, expanded, start, search, queued, tx) => {
                    let handling = queued.map(|at| (at.elapsed(), Instant::now()));
                    let changed = if search.is_empty() {
                        self.set_topic_expanded(&window, id, topic, expanded)
                    } else {
                        self.searches
                            .get_mut(window.as_ref())
                            .map(|(_, state)| state)
                            .filter(|state| state.connection == id && state.query == search)
                            .ok_or(CoreError::NotFound)
                            .and_then(|state| state.expand(topic, expanded))
                    };
                    let index = handling.map(|(_, at)| at.elapsed());
                    let result =
                        changed.and_then(|_| self.topic_rows(&window, Some(id), &search, start));
                    if let Some(((queue, at), index)) = handling.zip(index) {
                        let (rows, total) =
                            result.as_ref().map_or((0, 0), |r| (r.rows.len(), r.total));
                        eprintln!(
                            "topic-perf expand queue_us={} index_us={} page_us={} rows={rows} total={total}",
                            queue.as_micros(),
                            index.as_micros(),
                            at.elapsed().saturating_sub(index).as_micros()
                        );
                    }
                    let _ = tx.send(result);
                }
                Request::TopicId(id, topic, tx) => {
                    let result = (|| {
                        if !self.tries.contains_key(&id) {
                            self.restore(id)?;
                        }
                        self.tries
                            .get(&id)
                            .and_then(|trie| trie.find(&topic))
                            .ok_or(CoreError::NotFound)
                    })();
                    let _ = tx.send(result);
                }
                Request::TopicNode(id, path, tx) => {
                    let result = self.prepare_topic_trie(id).and_then(|_| {
                        self.tries
                            .get(&id)
                            .and_then(|trie| trie.find_node(&path))
                            .ok_or(CoreError::NotFound)
                    });
                    let _ = tx.send(result);
                }
                Request::History(id, topic, cursor, limit, tx) => {
                    let result = self.history(id, topic, cursor.as_ref(), limit);
                    let _ = tx.send(result);
                }
                Request::TopicHead(id, topic, generation, tx) => {
                    // Fast traversal can cancel requests before they leave the queue.
                    if !tx.is_closed() {
                        let result = if generation == self.history_generation {
                            self.history(id, topic, None, 2)
                        } else {
                            Err(CoreError::NotFound)
                        };
                        let _ = tx.send(result);
                    }
                }
                Request::ExportPage(id, topic, cursor, tx) => {
                    let result = if !self.tries.contains_key(&id) {
                        self.restore(id)
                            .and_then(|_| self.export_page(id, topic, cursor.as_ref()))
                    } else {
                        self.export_page(id, topic, cursor.as_ref())
                    };
                    let _ = tx.send(result);
                }
                Request::Payload(id, tx) => {
                    if tx.is_closed() {
                        continue;
                    }
                    let result = if let Some(bytes) = self
                        .hot
                        .hot_payload(id)
                        .or_else(|| self.hot.cached_read(id))
                    {
                        Ok(PayloadLookup::Present(bytes))
                    } else {
                        self.archive.payload(id).map_err(|_| CoreError::Storage)
                    };
                    let _ = tx.send(result);
                }
                Request::MessagePreviews(ids, tx) => {
                    let _ = tx.send(self.message_previews(&ids));
                }
                Request::ListPreviewInputs(keys, size, tx) => {
                    if !tx.is_closed() {
                        let _ = tx.send(self.list_preview_inputs(&keys, size));
                    }
                }
                Request::Ingest(id, generation, envelope, tx) => {
                    let result = if self.generations.get(&id) == Some(&generation) {
                        self.ingest(id, envelope)
                    } else {
                        (false, envelope)
                    };
                    let _ = tx.send(result);
                }
                Request::Clear(id, tx) => {
                    if self.export_slot.available_permits() == 0 {
                        let _ = tx.send(Err(CoreError::Busy));
                        continue;
                    }
                    let result = self
                        .archive
                        .clear_connection(id)
                        .map_err(|_| CoreError::Storage)
                        .and_then(|_| {
                            self.hot
                                .clear_connection(id)
                                .map(|_| ())
                                .map_err(|_| CoreError::Storage)
                        });
                    if result.is_ok() {
                        self.tries.remove(&id);
                        self.clear_tree_views(id);
                        self.pending_hydration.remove(&id);
                        self.agent_generation = uuid::Uuid::new_v4();
                    }
                    let _ = tx.send(result);
                }
                Request::ClearAllHistory(tx) => {
                    let result = self.clear_all_history();
                    if result.is_ok() {
                        self.agent_generation = uuid::Uuid::new_v4();
                    }
                    let _ = tx.send(result);
                }
                Request::Flush(tx) => {
                    let result = self.flush_all();
                    let _ = tx.send(result);
                }
                Request::Shutdown(progress, tx) => {
                    if self.export_slot.available_permits() == 0 {
                        let _ = tx.send(Err(CoreError::Busy));
                        continue;
                    }
                    for h in self.handles.values() {
                        h.stop();
                    }
                    // A relay submitted behind this request has not been
                    // accepted or acknowledged. Do not add it to the archive
                    // after taking the final flush boundary.
                    self.generations.clear();
                    let total = self.hot.unarchived_count();
                    let report = |remaining| {
                        if let Some(progress) = &progress {
                            let _ = progress.send(Some(ShutdownProgress {
                                saved: total - remaining,
                                total,
                            }));
                        }
                    };
                    report(total);
                    match self.flush_all_reporting(report) {
                        Ok(()) => return Some((tx, Ok(()))),
                        Err(error) => {
                            // The user still needs the worker to read or export
                            // pending bytes, repair storage and retry the close.
                            let _ = tx.send(Err(error));
                        }
                    }
                }
            }
        }
    }
}

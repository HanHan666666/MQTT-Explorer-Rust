use super::*;

impl Worker {
    pub(super) fn connect(&mut self, id: ConnectionId, interactive: bool) -> Result<(), CoreError> {
        if self
            .handles
            .get(&id)
            .is_some_and(|handle| handle.status.borrow().state != State::Stopped)
        {
            return Ok(());
        }
        let profile = self
            .config
            .profile(id)
            .map_err(|_| CoreError::Configuration)?
            .ok_or(CoreError::NotFound)?;
        if !self.tries.contains_key(&id) {
            self.restore(id)?;
        }
        let vault = OsCredentialVault;
        let password = profile
            .password
            .as_ref()
            .map(|r| {
                vault
                    .get(r)
                    .map_err(|_| CoreError::Credential)?
                    .ok_or(CoreError::Credential)
            })
            .transpose()?;
        let proxy_password = profile
            .proxy
            .as_ref()
            .and_then(|p| p.password.as_ref())
            .map(|r| {
                vault
                    .get(r)
                    .map_err(|_| CoreError::Credential)?
                    .ok_or(CoreError::Credential)
            })
            .transpose()?;
        fn read(path: &Option<PathBuf>) -> Result<Option<Vec<u8>>, CoreError> {
            path.as_ref()
                .map(|p| {
                    let mut file = std::fs::File::open(p).map_err(|_| CoreError::Credential)?;
                    let mut buf = Vec::new();
                    use std::io::Read;
                    file.by_ref()
                        .take(1024 * 1024 + 1)
                        .read_to_end(&mut buf)
                        .map_err(|_| CoreError::Credential)?;
                    if buf.len() > 1024 * 1024 {
                        return Err(CoreError::Credential);
                    }
                    Ok(buf)
                })
                .transpose()
        }
        let tls = match &profile.transport {
            Transport::Tls { tls, .. } | Transport::SecureWebSocket { tls, .. } => Some(tls),
            _ => None,
        };
        let secret = SecretConnectOptions {
            password,
            proxy_password,
            ca_pem: read(&tls.and_then(|t| t.ca_certificate.clone()))?,
            client_certificate_pem: read(&tls.and_then(|t| t.client_certificate.clone()))?,
            client_key_pem: read(&tls.and_then(|t| t.client_key.clone()))?,
        };
        let max = usize::try_from(self.settings.max_payload_bytes)
            .map_err(|_| CoreError::Configuration)?;
        let nz = |n| NonZeroUsize::new(n).unwrap();
        let limits = session_manager::Limits {
            commands: nz(64),
            // Allow a short SQLite stall without disconnecting a fast QoS 0
            // stream. The incoming byte budget still bounds variable-size
            // data independently of the slot count.
            messages: nz(8192),
            // Leave room for several small publishes in flight. A budget of
            // only two maximum-size payloads also means two tiny messages
            // when users lower the per-message limit, causing avoidable QoS 0
            // drops before the ingestion worker can drain a short burst.
            payload_bytes: nz(max.saturating_mul(2).max(4 * 1024 * 1024)),
            max_subscriptions: nz(1000),
            max_payload_bytes: nz(max),
            mqtt_requests: nz(64),
            max_packet_bytes: nz(max + 65536),
            retry_initial: Duration::from_secs(1),
            retry_max: Duration::from_secs(30),
        };
        let subscriptions = self
            .config
            .subscriptions(id)
            .map_err(|_| CoreError::Configuration)?;
        let journal = Arc::new(
            self.config
                .subscription_journal(&profile)
                .map_err(|_| CoreError::Configuration)?,
        );
        let connected_profile = profile.clone();
        let (handle, mut incoming) = {
            let _guard = self.runtime.enter();
            if interactive {
                self.sessions
                    .start_interactive(profile, secret, limits, subscriptions, journal)
            } else {
                self.sessions.start_with_subscription_journal(
                    profile,
                    secret,
                    limits,
                    subscriptions,
                    journal,
                )
            }
            .map_err(|_| CoreError::Connection)?
        };
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        self.generations.insert(id, generation);
        self.handles.insert(id, handle);
        self.connected_profiles.insert(id, connected_profile);
        let sender = self.sender.clone();
        self.runtime.spawn(async move {
            while let Some(envelope) = incoming.recv().await {
                let (tx, rx) = oneshot::channel();
                let Some(sender) = sender.upgrade() else {
                    break;
                };
                if sender
                    .send(Request::Ingest(id, generation, envelope, tx))
                    .await
                    .is_err()
                {
                    break;
                }
                drop(sender);
                match rx.await {
                    Ok((true, envelope)) => {
                        let _ = envelope.acknowledge().await;
                    }
                    Ok((false, envelope)) => envelope.reject(),
                    Err(_) => break,
                }
            }
        });
        Ok(())
    }
    pub(super) fn delete_profile(&mut self, id: ConnectionId) -> Result<(), CoreError> {
        if self.export_slot.available_permits() == 0 {
            return Err(CoreError::Busy);
        }
        self.generations.remove(&id);
        self.connected_profiles.remove(&id);
        if self.handles.remove(&id).is_some() {
            let _ = self.runtime.block_on(self.sessions.stop(id));
        }
        self.flush_all()?;
        let (tx, _) = self
            .config
            .begin_profile_deletion(id)
            .map_err(|_| CoreError::Configuration)?;
        Repository::clear_attached_connection(&tx, id).map_err(|_| CoreError::Storage)?;
        tx.commit().map_err(|_| CoreError::Storage)?;
        self.settings
            .saved_charts
            .retain(|chart| chart.connection_id != id);
        self.preferences = Arc::new(self.settings.clone());
        self.hot
            .clear_connection(id)
            .map_err(|_| CoreError::Storage)?;
        self.tries.remove(&id);
        self.clear_tree_views(id);
        self.pending_hydration.remove(&id);
        self.received.remove(&id);
        self.profile_revisions.remove(&id);
        self.agent_generation = uuid::Uuid::new_v4();
        Ok(())
    }
}

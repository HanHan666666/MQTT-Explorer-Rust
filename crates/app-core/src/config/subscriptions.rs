use super::*;

// Only broker-session identity is included: never put secrets, key paths, or
// credentials in the journal. JSON preserves field boundaries without hashes.
pub(super) fn subscription_identity(profile: &ConnectionProfile) -> Result<String, ConfigError> {
    let endpoint = match &profile.transport {
        Transport::Tcp { host, port } => ("tcp", host.as_str(), Some(*port)),
        Transport::Tls { host, port, .. } => ("tls", host.as_str(), Some(*port)),
        Transport::WebSocket { url } => ("ws", url.as_str(), None),
        Transport::SecureWebSocket { url, .. } => ("wss", url.as_str(), None),
    };
    bounded_json(&(
        profile.id,
        &profile.protocol,
        &profile.client_id,
        &profile.username,
        endpoint,
    ))
}

pub(crate) struct SubscriptionOwnershipJournal {
    path: PathBuf,
    id: ConnectionId,
    identity: String,
}

impl SubscriptionOwnershipJournal {
    fn connection(&self) -> Result<Connection, ConfigError> {
        let connection = Connection::open_with_flags(
            &self.path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        Ok(connection)
    }

    pub(super) fn load_owned(
        &self,
    ) -> Result<Option<Vec<session_manager::JournalSubscription>>, ConfigError> {
        let connection = self.connection()?;
        let json: Option<String> = connection.query_row(
            "SELECT subscriptions FROM subscription_ownership WHERE profile_id=?1 AND identity=?2",
            params![self.id.0.to_string(), self.identity],
            |row| row.get(0),
        ).optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        let subscriptions: Vec<(TopicFilter, QoS, bool)> = bounded_parse(&json)?;
        if subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(ConfigError::Limit);
        }
        let mut filters = std::collections::HashSet::with_capacity(subscriptions.len());
        if subscriptions
            .iter()
            .any(|(filter, _, _)| !filters.insert(filter))
        {
            return Err(ConfigError::Settings("duplicate journal filter"));
        }
        Ok(Some(
            subscriptions
                .into_iter()
                .map(
                    |(filter, qos, confirmed)| session_manager::JournalSubscription {
                        filter,
                        qos,
                        confirmed,
                    },
                )
                .collect(),
        ))
    }

    pub(super) fn save_owned(
        &self,
        subscriptions: &[session_manager::JournalSubscription],
    ) -> Result<(), ConfigError> {
        if subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(ConfigError::Limit);
        }
        let mut filters = std::collections::HashSet::with_capacity(subscriptions.len());
        if subscriptions
            .iter()
            .any(|entry| !filters.insert(&entry.filter))
        {
            return Err(ConfigError::Settings("duplicate journal filter"));
        }
        let entries: Vec<_> = subscriptions
            .iter()
            .map(|entry| (&entry.filter, entry.qos, entry.confirmed))
            .collect();
        let json = bounded_json(&entries)?;
        let mut connection = self.connection()?;
        let tx = connection.transaction()?;
        let profile_json: Option<String> = tx
            .query_row(
                "SELECT json FROM profiles WHERE id=?1",
                [self.id.0.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let profile: ConnectionProfile =
            bounded_parse(&profile_json.ok_or(ConfigError::ProfileNotFound)?)?;
        if subscription_identity(&profile)? != self.identity {
            return Err(ConfigError::Settings("connection identity changed"));
        }
        tx.execute(
            "INSERT INTO subscription_ownership(profile_id,identity,subscriptions) VALUES (?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET identity=excluded.identity,subscriptions=excluded.subscriptions",
            params![self.id.0.to_string(), self.identity, json],
        )?;
        tx.commit()?;
        Ok(())
    }
}

impl session_manager::SubscriptionJournal for SubscriptionOwnershipJournal {
    fn load(
        &self,
    ) -> Result<
        Option<Vec<session_manager::JournalSubscription>>,
        session_manager::SubscriptionJournalError,
    > {
        self.load_owned()
            .map_err(|_| session_manager::SubscriptionJournalError)
    }

    fn save(
        &self,
        subscriptions: &[session_manager::JournalSubscription],
    ) -> Result<(), session_manager::SubscriptionJournalError> {
        self.save_owned(subscriptions)
            .map_err(|_| session_manager::SubscriptionJournalError)
    }
}

impl ConfigStore {
    pub(crate) fn subscription_journal(
        &self,
        profile: &ConnectionProfile,
    ) -> Result<SubscriptionOwnershipJournal, ConfigError> {
        Ok(SubscriptionOwnershipJournal {
            path: self.path.clone(),
            id: profile.id,
            identity: subscription_identity(profile)?,
        })
    }

    pub fn set_subscriptions(
        &mut self,
        id: ConnectionId,
        subscriptions: &[Subscription],
    ) -> Result<(), ConfigError> {
        let tx = self.connection.transaction()?;
        Self::write_subscriptions(&tx, id, subscriptions)?;
        tx.commit()?;
        Ok(())
    }
    pub(super) fn write_subscriptions(
        tx: &rusqlite::Transaction<'_>,
        id: ConnectionId,
        subscriptions: &[Subscription],
    ) -> Result<(), ConfigError> {
        if subscriptions.len() > MAX_SUBSCRIPTIONS {
            return Err(ConfigError::Limit);
        }
        let mut encoded = Vec::with_capacity(subscriptions.len());
        let mut total = 0usize;
        for sub in subscriptions {
            let json = bounded_json(sub)?;
            total = total.checked_add(json.len()).ok_or(ConfigError::Limit)?;
            if total > MAX_JSON_BYTES {
                return Err(ConfigError::Limit);
            }
            encoded.push(json);
        }
        let id = id.0.to_string();
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",
            [&id],
            |r| r.get(0),
        )?;
        if !exists {
            return Err(ConfigError::ProfileNotFound);
        }
        tx.execute("DELETE FROM subscriptions WHERE profile_id=?1", [&id])?;
        for (sub, json) in subscriptions.iter().zip(encoded) {
            tx.execute(
                "INSERT INTO subscriptions(profile_id,filter,json) VALUES (?1,?2,?3)",
                params![id, sub.filter.as_str(), json],
            )?;
        }
        Ok(())
    }
    pub fn subscriptions(&self, id: ConnectionId) -> Result<Vec<Subscription>, ConfigError> {
        let mut stmt = self.connection.prepare(
            "SELECT json FROM subscriptions WHERE profile_id=?1 ORDER BY filter LIMIT ?2",
        )?;
        let rows = stmt.query_map(
            params![id.0.to_string(), (MAX_SUBSCRIPTIONS + 1) as i64],
            |r| r.get::<_, String>(0),
        )?;
        let mut result = Vec::new();
        let mut total = 0usize;
        for row in rows {
            if result.len() == MAX_SUBSCRIPTIONS {
                return Err(ConfigError::Limit);
            }
            let json = row?;
            total = total.checked_add(json.len()).ok_or(ConfigError::Limit)?;
            if total > MAX_JSON_BYTES {
                return Err(ConfigError::Limit);
            }
            result.push(bounded_parse(&json)?);
        }
        Ok(result)
    }
}

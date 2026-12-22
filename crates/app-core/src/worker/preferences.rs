use super::*;

impl Worker {
    pub(super) fn update_settings(
        &mut self,
        base: Option<AppSettings>,
        edited: AppSettings,
    ) -> Result<AppSettings, CoreError> {
        let settings = match base {
            Some(base) => self
                .settings
                .merge_preferences(&base, &edited)
                .ok_or(CoreError::PreferenceConflict)?,
            None => edited,
        };
        settings.validate().map_err(|_| CoreError::Configuration)?;
        // A queued settings update may have been prepared before
        // profile deletion. Reject it before changing storage or
        // stopping sessions, so orphan charts cannot be restored.
        for chart in &settings.saved_charts {
            self.config
                .profile(chart.connection_id)
                .map_err(|_| CoreError::Configuration)?
                .ok_or(CoreError::Configuration)?;
        }
        // Visual preferences update while the existing broker
        // sessions and hot-store contents continue untouched.
        let replacement = if settings.hot_bytes == self.settings.hot_bytes
            && settings.max_payload_bytes == self.settings.max_payload_bytes
            && settings.metadata_count == self.settings.metadata_count
            && settings.read_cache_bytes == self.settings.read_cache_bytes
        {
            None
        } else {
            Some(self.prepare_store_replacement(&settings)?)
        };
        self.config
            .set_settings(&settings)
            .map_err(|_| CoreError::Configuration)?;
        if let Some(store) = replacement {
            self.hot = store;
        }
        let previous = std::mem::replace(&mut self.settings, settings);
        self.apply_tree_settings(&previous);
        self.preferences = Arc::new(self.settings.clone());
        Ok(self.settings.clone())
    }

    fn prepare_store_replacement(&mut self, settings: &AppSettings) -> Result<HotStore, CoreError> {
        let replacement = Self::hot_store(self.memory_profile, settings)?;
        // Signal all sessions before waiting for each one, and
        // reject any relays queued by those generations.
        self.generations.clear();
        self.connected_profiles.clear();
        for handle in self.handles.values() {
            handle.stop();
        }
        let ids: Vec<_> = self.handles.drain().map(|(id, _)| id).collect();
        for id in ids {
            let _ = self.runtime.block_on(self.sessions.stop(id));
        }
        self.flush_all()?;
        Ok(replacement)
    }
}

use super::{ConnectionId, CoreError, State, Worker};

impl Worker {
    pub(super) fn agent_target(&self, id: ConnectionId) -> Result<crate::agent::Target, CoreError> {
        if !self.settings.agent_enabled
            || self.settings.agent_permission != agent_api::Permission::Confirm
        {
            return Err(CoreError::AgentDenied);
        }
        let profile = self
            .config
            .profile(id)
            .map_err(|_| CoreError::Storage)?
            .ok_or(CoreError::NotFound)?;
        let active = self
            .handles
            .get(&id)
            .is_some_and(|handle| handle.status.borrow().state != State::Stopped);
        if active && self.connected_profiles.get(&id) != Some(&profile) {
            return Err(CoreError::AgentDenied);
        }
        Ok(crate::agent::Target {
            profile: Box::new(profile),
            session: self.generations.get(&id).copied().filter(|_| active),
            revision: self.profile_revisions.get(&id).copied(),
        })
    }

    pub(super) fn check_agent_target(
        &self,
        id: ConnectionId,
        approved: Option<&crate::agent::Target>,
    ) -> Result<(), CoreError> {
        if let Some(approved) = approved
            && &self.agent_target(id)? != approved
        {
            return Err(CoreError::AgentDenied);
        }
        Ok(())
    }
}

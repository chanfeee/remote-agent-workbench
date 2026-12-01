use super::*;
use remote_codex_adapter::thread::{Creation, OpenSource};
use remote_codex_protocol::Fault;

impl LocalRuntime {
    pub(crate) async fn create_from_frontend(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<(Arc<Self>, Value)> {
        self.create_bound(method, params, false).await
    }

    pub(crate) async fn side(&self) -> Result<Arc<Self>> {
        if self.temporary || self.persisted_session_id().is_none() {
            return Err(ClientError::Argument(
                "A side chat needs a saved parent chat.",
            ));
        }
        Ok(self
            .create_bound("thread/fork", &Value::Null, true)
            .await?
            .0)
    }

    async fn create_bound(
        &self,
        method: &str,
        params: &Value,
        side: bool,
    ) -> Result<(Arc<Self>, Value)> {
        let _goal = self.goal_gate.lock().await;
        let _turn = self.turn_gate.lock().await;
        if self.closed.borrow().is_some() || *self.lease.revoked.borrow() {
            return Err(
                Fault::new("SESSION_CLOSED", "session control is no longer available").into(),
            );
        }
        self.recovery.ready()?;
        let source = self.current()?;
        source.bridge.check()?;
        self.recipe.mcp.check(&self.remote).await?;
        let (busy, settings) = {
            let intent = self
                .intent
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?;
            (
                intent.active.is_some()
                    || intent.goal.as_ref().is_some_and(|goal| {
                        goal.status == remote_codex_core::goals::GoalStatus::Active
                    }),
                intent.settings.clone(),
            )
        };
        if busy && !side {
            return Err(Fault::new(
                "TURN_ACTIVE",
                "Stop the current turn and pause its goal before starting or forking a session.",
            )
            .into());
        }
        let creation = if side {
            Creation::side(
                source.native.binding(),
                source.permissions.full_access(),
                &settings,
            )?
        } else {
            Creation::prepare(
                method,
                params,
                source.native.binding(),
                source.permissions.full_access(),
            )?
        };
        let mut recipe = self.recipe.clone();
        if side {
            recipe.store = self
                .store
                .temporary_session_store(&self.remote.server)
                .await?;
        }
        let mcp = self.recipe.resolve_mcp(&self.binding.environment_id)?;
        let workspace_lock = crate::workspace_lock::WorkspaceLock::acquire(
            &self.store.directory,
            &self.binding.server_id,
            Some(&self.recipe.cwd),
            false,
        )?;
        let recovery = Arc::new(Recovery::new(
            recipe.store.clone(),
            self.binding.server_id.clone(),
        ));
        let mut generation = recipe
            .open(
                self.remote.clone(),
                OpenSource::Frontend(&creation),
                mcp,
                recovery.clone(),
                &|_| {},
                Some(&source.skills),
            )
            .await?;
        let id = generation.native.binding().session.id.clone();
        if side && generation.native.bootstrap()["thread"]["ephemeral"] != true {
            generation.close().await;
            return Err(ClientError::Argument(
                "Codex did not confirm a temporary side chat.",
            ));
        }
        // A fork accepts only a sandbox mode. Reapply and confirm any finer-grained
        // live restrictions before making the temporary thread available for input.
        if side
            && generation.native.settings_snapshot()["sandboxPolicy"] != settings["sandboxPolicy"]
            && let Err(error) = generation
                .native
                .restore_settings(&settings, source.permissions.full_access())
                .await
        {
            generation.close().await;
            return Err(error.into());
        }
        let response = generation.native.bootstrap();
        let side_store = recipe.store.clone();
        let ready = Self::from_generation(
            &side_store, self.remote.clone(), recipe, generation, recovery,
            (None, workspace_lock), creation.is_fork(),
        ).await.map_err(|error| Fault::unknown(&format!(
            "Codex created thread {id}, but its remote binding could not be prepared: {error}. The source session was kept; do not repeat creation automatically."
        )))?;
        if self.closed.borrow().is_some()
            || *self.lease.revoked.borrow()
            || self.current()?.bridge.channel != source.bridge.channel
        {
            ready.shutdown().await;
            return Err(Fault::unknown(&format!("Thread {id} was created, but the source connection changed before attachment. Resume the saved thread explicitly.")).into());
        }
        Ok((ready, response))
    }
}

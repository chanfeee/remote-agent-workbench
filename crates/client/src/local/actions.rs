use super::{LocalRuntime, route};
use crate::Result;
use remote_codex_adapter::{
    events,
    thread::action::{Action, turn_id, validate_response},
};
use remote_codex_core::session::{ApprovalDecision, ReviewTarget, SessionEvent, SessionSettings};
use std::{ffi::OsString, sync::atomic::Ordering};

impl LocalRuntime {
    pub(crate) async fn disconnect(&self) -> Result<()> {
        let mut closed = self.closed.subscribe();
        let mut revoked = self.lease.revoked.clone();
        self.ensure_session_control()?;
        tokio::select! {
            result = self.recovery.disconnect() => result,
            _ = closed.changed() => self.ensure_session_control(),
            _ = revoked.changed() => self.ensure_session_control(),
        }
    }

    pub(crate) fn reconnect(&self) -> Result<()> {
        self.ensure_session_control()?;
        self.recovery.reconnect()
    }

    pub(super) fn ensure_session_control(&self) -> Result<()> {
        if self.summary_live() {
            Ok(())
        } else {
            Err(remote_codex_protocol::Fault::new(
                "SESSION_CLOSED",
                "session control is no longer available",
            )
            .into())
        }
    }

    pub(crate) fn snapshot(&self) -> Result<remote_codex_core::desktop::SessionSnapshot> {
        let generation = self.current()?;
        let intent = self
            .intent
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?;
        let pending = generation
            .pending_requests
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?
            .events()
            .filter_map(|event| events::session_event(event, &self.binding.session.id))
            .collect();
        Ok(remote_codex_core::desktop::SessionSnapshot {
            status: intent.status.clone(),
            current_turn: intent.current_turn.clone(),
            goal: intent.goal.clone(),
            plan: intent.plan.clone(),
            settings: remote_codex_adapter::desktop::settings(&intent.settings),
            environment: self.recovery.state.borrow().clone(),
            turn: intent.active.clone(),
            pending,
            closed: self.closed.borrow().is_some(),
        })
    }
    pub(crate) fn interact(
        &self,
        id: &str,
        answer: remote_codex_core::desktop::InteractionAnswer,
    ) -> Result<()> {
        let generation = self.current()?;
        let request = generation
            .pending_requests
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?
            .event(id)
            .cloned()
            .ok_or(crate::ClientError::Argument(
                "This interaction is no longer pending.",
            ))?;
        self.respond(remote_codex_adapter::interactions::answer(
            &request, answer,
        )?)
    }
    pub(crate) fn current_settings(&self) -> Result<remote_codex_core::desktop::ConfirmedSettings> {
        let intent = self
            .intent
            .lock()
            .map_err(|_| crate::ClientError::RemoteResponse)?;
        Ok(remote_codex_adapter::desktop::settings(&intent.settings))
    }
    pub(crate) async fn models(&self) -> Result<Vec<remote_codex_core::desktop::ModelOption>> {
        Ok(self.current()?.native.models().await?)
    }
    pub(crate) async fn memory(&self, enabled: Option<bool>) -> Result<bool> {
        let generation = self.current()?;
        if !generation.native.memory_available().await? {
            return Ok(false);
        }
        if let Some(enabled) = enabled {
            self.recovery.ready()?;
            if self.closed.borrow().is_some()
                || *self.lease.revoked.borrow()
                || self.current()?.generation_id != generation.generation_id
            {
                return Err(crate::ClientError::Argument(
                    "Session control changed before updating memories.",
                ));
            }
            generation.native.set_memory(enabled).await?;
        }
        Ok(true)
    }
    pub(crate) async fn mcp_status(&self) -> Result<Vec<remote_codex_core::desktop::McpStatus>> {
        Ok(self.current()?.native.mcp_status().await?)
    }
    pub(super) async fn action(&self, mut action: Action) -> Result<serde_json::Value> {
        let started = super::telemetry::start();
        let _pending = if matches!(
            &action,
            Action::Message {
                expected_turn: None,
                ..
            }
        ) {
            self.recover_for_message().await?
        } else {
            None
        };
        let generation = self.current()?;
        if let Action::Message {
            references,
            reference_context,
            ..
        } = &mut action
        {
            self.validate_references(&generation, references).await?;
            *reference_context = self.reference_context(&generation, references).await?;
        }
        let response_kind = action.response_kind();
        let prepared = generation.native.prepare_action(
            action,
            self.has_history.load(Ordering::Acquire),
            generation.skills.mappings(),
        )?;
        let response = route::execute(self, &generation, prepared, started).await?;
        validate_response(response_kind, &response, &self.binding.session.id)?;
        Ok(response)
    }

    pub(crate) async fn compact(&self) -> Result<()> {
        self.action(Action::Compact).await?;
        Ok(())
    }

    pub(crate) async fn review(&self, target: ReviewTarget) -> Result<()> {
        self.action(Action::Review(target)).await?;
        Ok(())
    }

    pub(crate) fn events(&self) -> tokio::sync::broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    pub(super) async fn submit_recovery(
        &self,
        text: String,
        interrupted_turn: &str,
    ) -> Result<String> {
        let started = super::telemetry::start();
        let generation = self.current()?;
        let prepared = generation.native.prepare_action(
            Action::Submit(text),
            self.has_history.load(Ordering::Acquire),
            generation.skills.mappings(),
        )?;
        Ok(turn_id(
            &route::execute_recovery(self, &generation, prepared, interrupted_turn, started)
                .await?,
        )?)
    }

    pub(crate) async fn message(
        &self,
        text: String,
        client_id: String,
        expected_turn: Option<String>,
        references: Vec<remote_codex_core::composer::ComposerReference>,
    ) -> Result<remote_codex_core::status::Submission> {
        let response = self
            .action(Action::Message {
                text,
                client_id: client_id.clone(),
                references,
                reference_context: Vec::new(),
                expected_turn,
            })
            .await?;
        let turn_id = match response["turnId"].as_str() {
            Some(turn) => turn.to_owned(),
            None => turn_id(&response)?,
        };
        let sent_at = match self
            .store
            .message_time(&self.binding.session.id, &client_id)
            .await
        {
            Ok(value) => value,
            Err(_) => {
                // Submission already succeeded. A display metadata read must never invite replay.
                let _ = self.events.send(SessionEvent::Warning {
                    message: "Message submitted; its timestamp is temporarily unavailable.".into(),
                });
                None
            }
        };
        Ok(remote_codex_core::status::Submission { turn_id, sent_at })
    }

    pub(crate) async fn settings(&self, settings: SessionSettings) -> Result<()> {
        if settings.mode.is_some() {
            self.change_mode(settings).await?;
        } else {
            let _gate = self.goal_gate.lock().await;
            self.action(Action::Settings(settings)).await?;
        }
        Ok(())
    }

    pub(crate) async fn interrupt(&self, turn: &str) -> Result<()> {
        self.ensure_session_control()?;
        self.cancel_continuation(turn)?;
        if self.recovery.ready().is_err() {
            let _ = self.current()?.native.queue_interrupt(turn);
            return Ok(());
        }
        self.pause_goal().await?;
        self.action(Action::Interrupt(turn.into())).await?;
        Ok(())
    }

    pub(crate) fn approve(&self, id: &str, decision: ApprovalDecision) -> Result<()> {
        self.respond(events::approval_response(id, decision)?)
    }

    pub(crate) fn frontend(
        &self,
        program: &remote_codex_adapter::program::Launch,
        endpoint: &str,
        token: Option<&str>,
        arguments: &[OsString],
    ) -> Result<std::process::Command> {
        Ok(self
            .current()?
            .native
            .frontend(program, endpoint, token, arguments)?)
    }
}

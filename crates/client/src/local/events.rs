use super::{Generation, LocalRuntime};
use crate::{ClientError, Result};
use remote_codex_adapter::events::{self, Notice};
use remote_codex_core::session::{EnvironmentState, SessionEvent};
use remote_codex_protocol::Fault;
use serde_json::Value;
use std::sync::{Arc, Weak};
use tokio::sync::broadcast::{Receiver, error::RecvError};

pub(super) fn start(runtime: &Arc<LocalRuntime>) -> Result<()> {
    let generation = runtime.current()?;
    {
        let mut intent = runtime
            .intent
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        intent.agent_effort = generation
            .native
            .configured_agent_effort()
            .map(str::to_owned);
        intent.observe_settings(generation.native.settings_snapshot());
    }
    super::usage::start(runtime)?;
    let owner = Arc::downgrade(runtime);
    let task = tokio::spawn(pump(
        owner,
        generation,
        runtime.lease.revoked.clone(),
        runtime.closed.subscribe(),
    ));
    let status = tokio::spawn(super::status::monitor(
        Arc::downgrade(runtime),
        runtime.recovery.state.subscribe(),
    ));
    let summary = tokio::spawn(runtime.summary.clone().run(
        Arc::downgrade(runtime),
        runtime.closed.subscribe(),
        runtime.lease.revoked.clone(),
    ));
    runtime
        .event_task
        .lock()
        .map_err(|_| ClientError::RemoteResponse)?
        .extend([task, status, summary]);
    Ok(())
}

async fn pump(
    owner: Weak<LocalRuntime>,
    mut generation: Arc<Generation>,
    mut revoked: tokio::sync::watch::Receiver<bool>,
    mut closed: tokio::sync::watch::Receiver<Option<Option<String>>>,
) {
    let result = async {
        let mut input = generation.native.take_events()?;
        let mut finished = generation.bridge.finished.clone();
        let mut shell_updates = generation.bridge.shell_updates.subscribe();
        let mut commands = super::shell_changes::RecentCommands::default();
        let mut review_turn = super::review::ReviewTurn::default();
        let mut ingress = super::telemetry::EventIngress::default();
        loop {
            let started = super::telemetry::start();
            let incoming = tokio::select! {
                update = shell_updates.recv() => {
                    let Some(runtime) = owner.upgrade() else { return Ok(()); };
                    match update {
                        Ok((thread, item)) if thread == runtime.binding.session.id => {
                            commands.refresh(&runtime, Some(&item)).await;
                        }
                        Err(RecvError::Lagged(_)) => commands.refresh(&runtime, None).await,
                        _ => {}
                    }
                    continue;
                }
                event = recv_native(&mut input, |skipped| {
                    if let Some(runtime) = owner.upgrade()
                        && runtime.summary_live()
                    {
                        report_lag(&runtime, generation.generation_id, skipped);
                    }
                }) => Some(event?),
                _ = bridge_finished(&mut finished) => None,
                _ = revoked.changed() => return if *revoked.borrow() {Err(ClientError::Argument("session control moved to another frontend"))} else {Ok(())},
                _ = closed.changed() => return Ok(()),
            };
            let Some(runtime) = owner.upgrade() else { return Ok(()); };
            if runtime.closed.borrow().is_some() || *revoked.borrow() { return Ok(()); }
            let needs_rebuild = incoming.is_none() || (incoming.as_ref().is_some_and(|v| v["method"] == "remoteCodex/engineClosed") && runtime.recovery.ready().is_err());
            if needs_rebuild {
                if generation.bridge.reattachment_pending() {
                    // A local engine exit cannot establish that the remote work
                    // has stopped. Leave its fate to an explicit user decision.
                    return Err(Fault::unknown("The local connection closed before the original execution could be reattached. Check Jobs and its output before reopening this conversation.").into());
                }
                let reason = finished.borrow().clone().unwrap_or_else(|| Fault::new("EXECUTION_LOST", "execution environment disconnected"));
                generation = tokio::select! {
                    restored = runtime.rebuild(&generation, reason) => restored?,
                    _ = revoked.changed() => return Ok(()),
                    _ = closed.changed() => return Ok(()),
                };
                input = generation.native.take_events()?;
                finished = generation.bridge.finished.clone();
                shell_updates = generation.bridge.shell_updates.subscribe();
                commands = Default::default();
                review_turn = Default::default();
                ingress = super::telemetry::EventIngress::default();
                tokio::select! {
                    biased;
                    _ = revoked.changed() => return Ok(()),
                    _ = closed.changed() => return Ok(()),
                    _ = bridge_finished(&mut finished) => continue,
                    result = runtime.recovery.wait_for_transport_ready() => result?,
                }
                runtime.continue_interrupted(true).await?;
                runtime.recovery.finish_rebuild()?;
                if !matches!(*runtime.recovery.state.borrow(), EnvironmentState::ActionRequired { .. }) {
                    super::usage::start(&runtime)?;
                }
                continue;
            }
            let Some(event) = incoming else { continue; };
            ingress.observe(generation.generation_id, &runtime.binding.session.id, &event, started);
            if !process(&runtime, &generation, event, &mut commands, &mut review_turn).await? { return Ok(()); }
        }
    }.await;
    if let Some(runtime) = owner.upgrade() {
        let reason = result.err().map(|error: ClientError| error.to_string());
        let _ = runtime.events.send(SessionEvent::Closed {
            reason: reason.clone(),
        });
        runtime.closed.send_replace(Some(reason));
        runtime.shutdown().await;
    }
}

// Observe a fault already recorded during generation handoff as well as new ones.
async fn bridge_finished(finished: &mut tokio::sync::watch::Receiver<Option<Fault>>) {
    let _ = finished.wait_for(Option::is_some).await;
}

async fn recv_native(input: &mut Receiver<Value>, mut lagged: impl FnMut(u64)) -> Result<Value> {
    loop {
        match input.recv().await {
            Ok(event) => return Ok(event),
            Err(RecvError::Lagged(skipped)) => lagged(skipped),
            Err(RecvError::Closed) => return Err(ClientError::RemoteResponse),
        }
    }
}

fn report_lag(runtime: &LocalRuntime, generation: u64, skipped: u64) {
    super::telemetry::lag(generation, &runtime.binding.session.id, skipped);
    runtime.mark_summary_dirty();
    let message = format!(
        "Missed {skipped} native session events. Session metadata is refreshing. Reload session history to reconcile the view."
    );
    runtime.announce(&message);
    let _ = runtime.events.send(SessionEvent::Warning { message });
}

async fn process(
    runtime: &LocalRuntime,
    generation: &Generation,
    mut event: Value,
    commands: &mut super::shell_changes::RecentCommands,
    review_turn: &mut super::review::ReviewTurn,
) -> Result<bool> {
    if let Some(reply) = generation.native.goal_attachment_response(&event).await {
        generation.native.send(reply)?;
        return Ok(true);
    }
    if let Some(reply) = super::recovery::handle(runtime, &event).await {
        generation.native.send(reply)?;
        return Ok(true);
    }
    if let Some(id) = event.get("id")
        && let Some(thread) = events::thread_id(&event)
    {
        let scope = generation
            .permissions
            .contains(thread)
            .await
            .and_then(|allowed| {
                if allowed {
                    Ok(())
                } else {
                    Err(Fault::new(
                        "INVALID_SESSION_THREAD",
                        "this request does not belong to the bound session",
                    ))
                }
            });
        if let Err(error) = scope {
            generation
                .native
                .send(remote_codex_adapter::thread::response(
                    id.clone(),
                    Err(error),
                ))?;
            return Ok(true);
        }
    }
    let notice = events::notice(&mut event, runtime.binding.execution_mode == "sandboxed")?;
    generation
        .approvals
        .observe(
            &notice,
            &runtime.binding,
            &generation.bridge.channel,
            &generation.permissions,
        )
        .await?;
    let command_approval = matches!(notice, Notice::Approval(_));
    match notice {
        Notice::Permissions {
            thread,
            full_access,
        } if thread == runtime.binding.session.id => {
            generation.permissions.observe(&thread, full_access)?;
            runtime
                .intent
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?
                .observe_settings(event["params"]["threadSettings"].clone());
        }
        Notice::Closed(Some(error)) => return Err(error.into()),
        Notice::Closed(None) => return Ok(false),
        _ => {}
    }
    if event.get("id").is_some() {
        generation
            .pending_requests
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .record(generation.generation_id, &mut event, command_approval)?;
    }
    if event["method"] == "serverRequest/resolved" {
        generation
            .pending_requests
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .resolve(generation.generation_id, &mut event);
    }
    let owns_thread = events::thread_id(&event) == Some(&runtime.binding.session.id);
    let mut projected_event = event.clone();
    review_turn.project(&mut projected_event, &runtime.binding.session.id);
    let method = event["method"].as_str().unwrap_or_default();
    if owns_thread
        && method == "thread/settings/updated"
        && !super::denials::reviewer_enabled(runtime)?
    {
        generation
            .denials
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .clear();
    }
    if owns_thread
        && method == "item/autoApprovalReview/completed"
        && super::denials::reviewer_enabled(runtime)?
        && let Some(denial) = super::denials::completed_denial(
            &event,
            &runtime.binding.session.id,
            super::denials::received_at_ms(),
        )
    {
        generation
            .denials
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?
            .observe(denial);
    }
    let completed = owns_thread && event["method"] == "turn/completed";
    if let Some(mut public) = events::session_event(&projected_event, &runtime.binding.session.id) {
        if owns_thread && let SessionEvent::ToolChanged { item, turn_id } = &mut public {
            commands.observe(runtime, turn_id, item).await;
        }
        {
            let mut intent = runtime
                .intent
                .lock()
                .map_err(|_| ClientError::RemoteResponse)?;
            intent.observe(&public);
            // Serialize live usage publication with background restoration.
            let _ = runtime.events.send(public);
        }
    }
    let summary_needed = owns_thread && (completed || event_summary_needed(&event));
    let _ = runtime.native_events.send(event);
    if summary_needed {
        runtime.mark_summary_dirty();
    }
    if completed && runtime.recovery.ready().is_ok() {
        runtime.continue_interrupted(false).await?;
        restore_goal(runtime).await;
    }
    Ok(true)
}

pub(super) async fn restore_goal(runtime: &LocalRuntime) {
    if let Err(error) = runtime.restore_goal().await {
        let message = format!(
            "Goal recovery was not confirmed: {error}. Check the goal status before resuming."
        );
        runtime.announce(&message);
        let _ = runtime.events.send(SessionEvent::Warning { message });
    }
}

impl LocalRuntime {
    pub(super) fn finish_disconnected_turn(&self, error: Option<&str>) -> Result<bool> {
        let mut intent = self
            .intent
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        let Some(turn) = intent
            .current_turn
            .as_ref()
            .filter(|turn| turn.status == "inProgress")
        else {
            return Ok(false);
        };
        let event = match error {
            Some(message) => events::failed(&self.binding.session.id, &turn.id, message),
            None => events::interrupted(&self.binding.session.id, &turn.id),
        };
        if let Some(public) = events::public_event(&event) {
            intent.observe(&public);
            let _ = self.events.send(public);
        }
        let _ = self.native_events.send(event);
        let public = SessionEvent::ActivityChanged {
            activity: "idle".into(),
            active_flags: Vec::new(),
        };
        intent.observe(&public);
        let _ = self.events.send(public);
        Ok(true)
    }
}

fn event_summary_needed(event: &Value) -> bool {
    event["method"] == "thread/name/updated"
        || (event["method"] == "item/completed" && event["params"]["item"]["type"] == "userMessage")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn native_lag_reports_skipped_events_and_keeps_draining() -> Result<()> {
        let (sender, mut input) = tokio::sync::broadcast::channel(2);
        for value in 0..4 {
            let _ = sender.send(json!(value));
        }
        drop(sender);
        let mut skipped = 0;
        assert_eq!(
            recv_native(&mut input, |count| skipped += count).await?,
            json!(2)
        );
        assert_eq!(skipped, 2);
        assert_eq!(recv_native(&mut input, |_| {}).await?, json!(3));
        assert!(matches!(
            recv_native(&mut input, |_| {}).await,
            Err(ClientError::RemoteResponse)
        ));
        Ok(())
    }
}

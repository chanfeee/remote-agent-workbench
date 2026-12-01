use super::LocalRuntime;
use crate::ClientError;
use remote_codex_adapter::{
    engine::trace::Turn,
    thread::{OperationKind, Prepared, Thread},
};
use remote_codex_protocol::Fault;
use serde_json::Value;
use std::{sync::atomic::Ordering, time::Instant};

pub(super) async fn request(
    runtime: &LocalRuntime,
    method: &str,
    params: Value,
) -> Result<Value, Fault> {
    let started = (method == "turn/start")
        .then(super::telemetry::start)
        .flatten();
    if runtime.closed.borrow().is_some() {
        return Err(Fault::new(
            "SESSION_CLOSED",
            "session control is no longer available",
        ));
    }
    if *runtime.lease.revoked.borrow() {
        return Err(Fault::new(
            "LEASE_REVOKED",
            "session control moved to another frontend",
        ));
    }
    let generation = runtime.current().map_err(ClientError::into_fault)?;
    let is_descendant = if Thread::allows_descendant(method)
        && let Some(target) = params["threadId"].as_str()
        && target != runtime.binding.session.id
    {
        generation.permissions.contains(target).await?
    } else {
        false
    };
    let interrupted = if method == "turn/interrupt" && !is_descendant {
        params["turnId"].as_str().map(str::to_owned)
    } else {
        None
    };
    let plan_change =
        method == "thread/settings/update" && params["collaborationMode"]["mode"] == "plan";
    let prepared = generation.native.prepare_with_scope(
        method,
        params,
        runtime.has_history.load(Ordering::Acquire),
        generation.skills.mappings(),
        is_descendant,
    )?;
    // Serialize explicit goal controls with automatic suspension and recovery.
    let goal_change = matches!(method, "thread/goal/set" | "thread/goal/clear");
    let _goal = if goal_change {
        Some(runtime.goal_gate.lock().await)
    } else {
        None
    };
    if method == "turn/start" {
        runtime
            .retry_for_message()
            .map_err(ClientError::into_fault)?;
    }
    if goal_change
        && matches!(&prepared, Prepared::Operation(operation) if operation.kind == OperationKind::GoalControl)
    {
        runtime
            .intent
            .lock()
            .map_err(|_| Fault::new("SESSION_STATE", "Session state unavailable"))?
            .resume_goal = None;
    }
    if plan_change {
        runtime
            .pause_goal()
            .await
            .map_err(ClientError::into_fault)?;
    }
    if let Some(turn) = interrupted {
        runtime
            .cancel_continuation(&turn)
            .map_err(ClientError::into_fault)?;
        if runtime.recovery.ready().is_err() {
            let _ = generation.native.queue_interrupt(&turn);
            return Ok(serde_json::json!({}));
        }
        runtime
            .pause_goal()
            .await
            .map_err(ClientError::into_fault)?;
    }
    let result = execute(runtime, &generation, prepared, started).await;
    if goal_change && result.is_ok() {
        runtime
            .intent
            .lock()
            .map_err(|_| Fault::new("SESSION_STATE", "Session state unavailable"))?
            .resume_goal = None;
    }
    result
}

pub(super) async fn execute(
    runtime: &LocalRuntime,
    generation: &super::Generation,
    prepared: Prepared,
    started: Option<Instant>,
) -> Result<Value, Fault> {
    dispatch(runtime, generation, prepared, None, started).await
}

pub(super) async fn execute_recovery(
    runtime: &LocalRuntime,
    generation: &super::Generation,
    prepared: Prepared,
    interrupted_turn: &str,
    started: Option<Instant>,
) -> Result<Value, Fault> {
    dispatch(
        runtime,
        generation,
        prepared,
        Some(interrupted_turn),
        started,
    )
    .await
}

async fn dispatch(
    runtime: &LocalRuntime,
    generation: &super::Generation,
    prepared: Prepared,
    recovery_turn: Option<&str>,
    started: Option<Instant>,
) -> Result<Value, Fault> {
    if *runtime.lease.revoked.borrow() || runtime.closed.borrow().is_some() {
        return Err(Fault::new(
            "SESSION_CLOSED",
            "session control is no longer available",
        ));
    }
    if runtime
        .current()
        .map_err(ClientError::into_fault)?
        .generation_id
        != generation.generation_id
    {
        return Err(Fault::new(
            "STALE_GENERATION",
            "request belongs to a previous execution environment",
        ));
    }
    let operation = match prepared {
        Prepared::Immediate(value) => return Ok(value),
        Prepared::Operation(operation) => operation,
    };
    let _turn = if matches!(
        operation.kind,
        OperationKind::Turn
            | OperationKind::Steer
            | OperationKind::SessionCommand
            | OperationKind::GoalStart
            | OperationKind::GoalDefine
    ) {
        Some(runtime.turn_gate.lock().await)
    } else {
        None
    };
    if *runtime.lease.revoked.borrow()
        || runtime.closed.borrow().is_some()
        || runtime
            .current()
            .map_err(ClientError::into_fault)?
            .generation_id
            != generation.generation_id
    {
        return Err(Fault::new(
            "SESSION_CLOSED",
            "session control changed before dispatch",
        ));
    }
    if let Some(turn) = recovery_turn
        && runtime
            .intent
            .lock()
            .map_err(|_| Fault::new("SESSION_STATE", "session state unavailable"))?
            .is_cancelled(turn)
    {
        return Err(Fault::new(
            "RECOVERY_CANCELLED",
            "automatic continuation was cancelled",
        ));
    }
    if operation.kind == OperationKind::SessionCommand {
        let intent = runtime
            .intent
            .lock()
            .map_err(|_| Fault::new("SESSION_STATE", "session state unavailable"))?;
        let active_goal = intent
            .goal
            .as_ref()
            .is_some_and(|goal| goal.status == remote_codex_core::goals::GoalStatus::Active);
        if intent.active.is_some() || active_goal {
            return Err(Fault::new(
                "TURN_ACTIVE",
                "Stop the current turn and pause its goal before compacting or reviewing this session.",
            ));
        }
    }
    let ticket = match operation.kind {
        OperationKind::Turn
        | OperationKind::Steer
        | OperationKind::GoalStart
        | OperationKind::GoalDefine => {
            if operation.kind != OperationKind::GoalDefine
                && !(recovery_turn.is_some()
                    && !runtime.recovery.manually_disconnected()
                    && matches!(
                        *runtime.recovery.state.borrow(),
                        remote_codex_core::session::EnvironmentState::Recovering { .. }
                    ))
            {
                runtime.recovery.ready().map_err(ClientError::into_fault)?;
            }
            if operation.kind != OperationKind::GoalDefine {
                generation.bridge.check().map_err(ClientError::into_fault)?;
            }
            generation
                .native
                .validate_execution(&operation, generation.permissions.full_access())?;
            if !runtime.has_history.load(Ordering::Acquire) {
                runtime
                    .store
                    .save_session(generation.native.binding())
                    .await
                    .map_err(|_| {
                        Fault::new(
                            "SESSION_STORAGE",
                            "could not persist session binding; no turn was submitted",
                        )
                    })?;
                runtime.has_history.store(true, Ordering::Release);
            }
            None
        }
        OperationKind::Settings(full) => {
            runtime.recovery.ready().map_err(ClientError::into_fault)?;
            generation.permissions.begin(
                full,
                runtime
                    .remote
                    .identity
                    .capabilities
                    .iter()
                    .any(|c| c == remote_codex_protocol::SESSION_PERMISSIONS_CAPABILITY),
            )?
        }
        OperationKind::SessionCommand => {
            runtime.recovery.ready().map_err(ClientError::into_fault)?;
            generation.bridge.check().map_err(ClientError::into_fault)?;
            if !runtime.has_history.load(Ordering::Acquire) {
                runtime
                    .store
                    .save_session(generation.native.binding())
                    .await
                    .map_err(|_| {
                        Fault::new(
                            "SESSION_STORAGE",
                            "could not persist session binding; no session action was submitted",
                        )
                    })?;
                runtime.has_history.store(true, Ordering::Release);
            }
            None
        }
        OperationKind::Read | OperationKind::GoalControl => None,
    };
    if let Some(id) = operation.client_message_id() {
        runtime
            .store
            .remember_message(&runtime.binding.session.id, id, super::status::now())
            .await
            .map_err(ClientError::into_fault)?;
    }
    if operation.kind == OperationKind::Turn
        && runtime
            .intent
            .lock()
            .map_err(|_| Fault::new("SESSION_STATE", "session state unavailable"))?
            .pending_message
            .as_ref()
            .is_some_and(|pending| *pending.borrow())
    {
        return Err(Fault::new(
            "MESSAGE_CANCELLED",
            "Message cancelled before submission.",
        ));
    }
    let trace = started
        .filter(|_| operation.kind == OperationKind::Turn)
        .map(|started| {
            Turn::new(
                started,
                generation.generation_id,
                operation.client_message_id(),
                &runtime.binding.session.id,
            )
        });
    let result = generation.native.execute_traced(operation, trace).await;
    if let Some(ticket) = ticket {
        generation
            .permissions
            .acknowledge(&ticket, result.is_ok())?;
        if result.is_ok() {
            generation.permissions.confirmed(&ticket).await?;
        }
    }
    result
}

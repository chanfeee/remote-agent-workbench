use super::{
    Execution, Input,
    operations::{ActiveJobs, Operations},
};
use crate::{Result, config::Runtime, storage::Store};
use remote_codex_adapter::executor::{Executor, ExecutorInput};
use serde_json::{Value, json};
use std::{
    sync::{Weak, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

pub(super) async fn run(
    identity: (&str, &str),
    mut runtime: Runtime,
    mut updates: tokio::sync::watch::Receiver<crate::profiles::LiveSettings>,
    store: Store,
    mut backend: Executor,
    (mut input, mut stopping, jobs, mut transport): (
        mpsc::Receiver<Input>,
        watch::Receiver<()>,
        ActiveJobs,
        watch::Receiver<Option<tokio::time::Instant>>,
    ),
    handle: &Weak<Execution>,
) {
    let (id, profile) = identity;
    let mut operations = Operations::new(jobs);
    let mut grace_settings = updates.clone();
    let mut foreground_expired = false;
    let owns_epoch = |epoch| {
        handle
            .upgrade()
            .is_some_and(|handle| handle.epoch.load(Ordering::Acquire) == epoch)
    };
    let mut touched = Instant::now();
    let mut attached = true;
    let mut detached = false;
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    loop {
        let result: Result<()> = tokio::select! {
            _ = stopping.changed() => break,
            command = input.recv() => match command {
                Some(Input::Execute { operation, message, replay, approval, permissions }) => {
                    touched = Instant::now();
                    tokio::select! {
                        biased;
                        _ = stopping.changed() => break,
                        _ = wait_for_foreground_grace(handle, &mut transport, &mut grace_settings) => {
                            foreground_expired = true;
                            break;
                        }
                        result = operations.dispatch(
                            (id, profile),
                            &runtime,
                            &store,
                            &mut backend,
                            (&operation, replay, approval.as_deref(), permissions.as_deref()),
                            message,
                        ) => result,
                    }
                }
                Some(Input::Touch(epoch)) if owns_epoch(epoch) => {
                    attached = true;
                    detached = false;
                    touched = Instant::now();
                    Ok(())
                }
                Some(Input::Detached(epoch)) if owns_epoch(epoch) => {
                    attached = false;
                    detached = true;
                    touched = Instant::now();
                    terminate(&store, &mut backend, id, true).await
                }
                Some(Input::RetireIdle) => {
                    if detached && operations.idle()
                        && store.running_processes(id, false).await.is_ok_and(|jobs| jobs.is_empty())
                    {
                        break;
                    }
                    Ok(())
                }
                Some(Input::Disconnected(epoch)) if owns_epoch(epoch) => {
                    attached = false;
                    touched = Instant::now();
                    Ok(())
                }
                Some(Input::Touch(_) | Input::Detached(_) | Input::Disconnected(_)) => Ok(()),
                None => break,
            },
            output = backend.next() => match output {
                Some(Ok(value)) => tokio::select! {
                    biased;
                    _ = stopping.changed() => break,
                    _ = wait_for_foreground_grace(handle, &mut transport, &mut grace_settings) => {
                        foreground_expired = true;
                        break;
                    }
                    result = collect(id, &store, &mut operations, &mut backend, &input, value) => result,
                },
                _ => break,
            },
            update = updates.changed() => {
                if update.is_err() {
                    break;
                }
                let latest = *updates.borrow_and_update();
                runtime.background = latest.background;
                runtime.grace = latest.grace;
                Ok(())
            },
            _ = timer.tick() => {
                if attached && touched.elapsed() > Duration::from_secs(15) {
                    attached = false;
                    touched = Instant::now();
                    let _ = terminate(&store, &mut backend, id, true).await;
                }
                if !attached && !runtime.background
                    && touched.elapsed() > Duration::from_secs(runtime.grace)
                {
                    break;
                }
                if !attached && touched.elapsed() > Duration::from_secs(15) {
                    let _ = terminate(&store, &mut backend, id, true).await;
                }
                if !attached && runtime.background && touched.elapsed() > Duration::from_secs(60)
                    && store.active_jobs(id).await.is_ok_and(|count| count == 0)
                {
                    break;
                }
                Ok(())
            }
        };
        if result.is_err() {
            break;
        }
        if let Some(handle) = handle.upgrade() {
            handle.changed.notify_waiters();
        }
    }
    if foreground_expired && !operations.has_jobs().await {
        // The backend has no running jobs to terminate. Do not keep it alive
        // while acquiring the database lock to record its retirement.
        backend.shutdown().await;
        if let Some(handle) = handle.upgrade() {
            handle.changed.notify_waiters();
        }
        let _ = store.mark_channel_lost(id).await;
        return;
    }
    let _ = terminate(&store, &mut backend, id, false).await;
    let deadline = tokio::time::sleep(Duration::from_secs(2));
    tokio::pin!(deadline);
    loop {
        if store
            .running_processes(id, false)
            .await
            .is_ok_and(|jobs| jobs.is_empty())
        {
            break;
        }
        tokio::select! {
            _ = &mut deadline => break,
            message = backend.next() => match message {
                Some(Ok(value)) => {
                    tokio::select! {
                        _ = &mut deadline => break,
                        _ = collect(id, &store, &mut operations, &mut backend, &input, value) => {},
                    }
                }
                _ => break,
            }
        }
    }
    backend.shutdown().await;
    let _ = store.mark_channel_lost(id).await;
}

async fn wait_for_foreground_grace(
    handle: &Weak<Execution>,
    transport: &mut watch::Receiver<Option<tokio::time::Instant>>,
    settings: &mut watch::Receiver<crate::profiles::LiveSettings>,
) {
    loop {
        let disconnected = *transport.borrow_and_update();
        let policy = *settings.borrow_and_update();
        let deadline = disconnected
            .filter(|_| !policy.background)
            .map(|since| since + Duration::from_secs(policy.grace));
        tokio::select! {
            biased;
            update = transport.changed() => if update.is_err() { return; },
            update = settings.changed() => if update.is_err() { return; },
            _ = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending().await,
                }
            } => {
                if let (Some(handle), Some(disconnected)) = (handle.upgrade(), disconnected)
                    && handle.expire_foreground(disconnected) {
                    return;
                }
            },
        }
    }
}

async fn collect(
    channel: &str,
    store: &Store,
    operations: &mut Operations,
    backend: &mut Executor,
    input: &mpsc::Receiver<Input>,
    value: Value,
) -> Result<()> {
    if value["method"] != "process/output" {
        return operations.collect(channel, store, value).await;
    }
    let mut batch = vec![value];
    let following = loop {
        if batch.len() == 32 || !input.is_empty() {
            break None;
        }
        // Drain ready output only. The outer select interleaves commands and output.
        match tokio::select! {
            biased;
            message = backend.next() => message,
            _ = std::future::ready(()) => None,
        } {
            Some(Ok(value)) if value["method"] == "process/output" => batch.push(value),
            other => break other,
        }
    };
    if let Some(Ok(value)) = &following {
        operations.note_exit(value).await;
    }
    operations.collect_output(channel, store, &batch).await?;
    if let Some(message) = following {
        operations.collect(channel, store, message?).await?;
    }
    Ok(())
}

async fn terminate(
    store: &Store,
    backend: &mut Executor,
    channel: &str,
    mcp_only: bool,
) -> Result<()> {
    for process in store.running_processes(channel, mcp_only).await? {
        terminate_process(&backend.input(), &process, "cleanup").await?;
    }
    Ok(())
}

pub(super) async fn terminate_process(
    backend: &ExecutorInput,
    process: &str,
    reason: &str,
) -> Result<()> {
    backend
        .send(&json!({
            "id": format!("{reason}-{}", uuid::Uuid::new_v4()),
            "method": "process/terminate",
            "params": {"processId": process}
        }))
        .await
}

use crate::{ClientError, remote::configuration::ConfigureFailure};
use std::{
    future::Future,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::{sync::watch, task::JoinHandle};

#[derive(Default)]
pub(super) struct ConfigSync(Arc<Mutex<SyncState>>);

#[derive(Default)]
pub(super) struct SyncState {
    running: Option<Running>,
    rejected: Option<i64>,
}

struct Running {
    requested: i64,
    task: JoinHandle<()>,
    result: ConfigSyncWaiter,
}

#[derive(Clone)]
pub(super) struct Outcome {
    pub(super) revision: i64,
    pub(super) result: std::result::Result<(), Arc<ClientError>>,
}

#[derive(Clone)]
pub(super) struct ConfigSyncWaiter {
    result: watch::Receiver<Option<Outcome>>,
    pending_notified: Arc<AtomicBool>,
}

impl ConfigSyncWaiter {
    pub(super) async fn settled(mut self) -> Option<Outcome> {
        self.result.wait_for(Option::is_some).await.ok()?.clone()
    }

    pub(super) fn claim_notice(&self) -> bool {
        !self.pending_notified.swap(true, Ordering::Relaxed)
    }
}

impl ConfigSync {
    pub(super) fn lock(&self) -> MutexGuard<'_, SyncState> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Drop for ConfigSync {
    fn drop(&mut self) {
        drop(self.lock().cancel());
    }
}

impl SyncState {
    pub(super) fn start<F, T>(
        &mut self,
        owner: &ConfigSync,
        revision: i64,
        explicit: bool,
        apply: F,
    ) -> Option<ConfigSyncWaiter>
    where
        F: Fn() -> T + Send + 'static,
        T: Future<Output = std::result::Result<i64, ConfigureFailure>> + Send,
    {
        if let Some(running) = &mut self.running {
            running.requested = running.requested.max(revision);
            return Some(running.result.clone());
        }
        if !explicit && self.rejected == Some(revision) {
            return None;
        }
        let weak = Arc::downgrade(&owner.0);
        let (complete, result) = watch::channel(None);
        let result = ConfigSyncWaiter {
            result,
            pending_notified: Arc::default(),
        };
        let task = tokio::spawn(async move {
            loop {
                let outcome = apply().await;
                let Some(state) = weak.upgrade() else {
                    return;
                };
                let mut state = state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let Some(running) = &state.running else {
                    return;
                };
                let settled = match &outcome {
                    Ok(applied) => Some(*applied),
                    Err(failure) => failure.revision,
                };
                if settled.is_some_and(|revision| running.requested > revision) {
                    continue;
                }
                let revision = settled.unwrap_or(running.requested);
                state.rejected = outcome
                    .as_ref()
                    .err()
                    .filter(|failure| {
                        matches!(
                            failure.error.code(),
                            "REVISION_CONFLICT" | "INVALID_CONFIG" | "REMOTE_IDENTITY_CHANGED"
                        )
                    })
                    .and_then(|failure| failure.revision);
                state.running.take();
                complete.send_replace(Some(Outcome {
                    revision,
                    result: outcome
                        .map(|_| ())
                        .map_err(|failure| Arc::new(failure.error)),
                }));
                return;
            }
        });
        self.running = Some(Running {
            requested: revision,
            task,
            result: result.clone(),
        });
        Some(result)
    }

    pub(super) fn cancel(&mut self) -> Option<JoinHandle<()>> {
        let task = self.running.take()?.task;
        task.abort();
        Some(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Result;
    use tokio::sync::Notify;

    #[tokio::test]
    async fn concurrent_saves_share_one_worker_until_the_latest_revision_is_applied() -> Result<()>
    {
        let owner = ConfigSync::default();
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let first = owner.lock().start(&owner, 1, true, {
            let (entered, release, calls) = (entered.clone(), release.clone(), calls.clone());
            move || {
                let (entered, release, calls) = (entered.clone(), release.clone(), calls.clone());
                async move {
                    let attempt = calls.fetch_add(1, Ordering::Relaxed);
                    if attempt == 0 {
                        entered.notify_one();
                        release.notified().await;
                        return Err(ConfigureFailure {
                            revision: Some(1),
                            error: ClientError::RevisionConflict,
                        });
                    }
                    Ok(2)
                }
            }
        });
        let first = first.ok_or(ClientError::RemoteResponse)?;
        entered.notified().await;
        let second = owner
            .lock()
            .start(&owner, 2, true, || async { Ok(42) })
            .ok_or(ClientError::RemoteResponse)?;
        release.notify_one();
        assert!(matches!(
            first.settled().await,
            Some(Outcome {
                revision: 2,
                result: Ok(())
            })
        ));
        assert!(matches!(
            second.settled().await,
            Some(Outcome {
                revision: 2,
                result: Ok(())
            })
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_releases_waiters_without_acknowledging_the_revision() -> Result<()> {
        let owner = ConfigSync::default();
        let waiter = owner
            .lock()
            .start(&owner, 1, true, std::future::pending)
            .ok_or(ClientError::RemoteResponse)?;
        let task = owner.lock().cancel();
        assert!(task.is_some());
        if let Some(task) = task {
            assert!(task.await.is_err());
        }
        assert!(waiter.settled().await.is_none());
        Ok(())
    }

    #[tokio::test]
    async fn passive_settings_open_does_not_retry_a_rejected_revision() -> Result<()> {
        let owner = ConfigSync::default();
        let first = owner
            .lock()
            .start(&owner, 3, true, || async {
                Err(ConfigureFailure {
                    revision: Some(3),
                    error: ClientError::RevisionConflict,
                })
            })
            .ok_or(ClientError::RemoteResponse)?;
        assert!(
            matches!(first.settled().await, Some(Outcome { revision: 3, result: Err(error) }) if error.code() == "REVISION_CONFLICT")
        );
        assert!(
            owner
                .lock()
                .start(&owner, 3, false, || async { Ok(3) })
                .is_none()
        );
        let newer = owner
            .lock()
            .start(&owner, 4, false, || async { Ok(4) })
            .ok_or(ClientError::RemoteResponse)?;
        assert!(matches!(
            newer.settled().await,
            Some(Outcome {
                revision: 4,
                result: Ok(())
            })
        ));
        Ok(())
    }
}

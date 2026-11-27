use super::{Generation, LocalRuntime};
use crate::{ClientError, Result};
use remote_codex_core::session::SessionEvent;
use std::{
    future::Future,
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Mutex, Notify, watch};

#[derive(Default)]
pub(super) struct SummaryWork {
    dirty: AtomicU64,
    wake: Notify,
    pub(super) barrier: Mutex<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Fence {
    generation: u64,
    history_revision: u64,
}

pub(super) enum SummaryWrite {
    Display,
    Replacement,
}

impl SummaryWork {
    fn mark_dirty(&self) {
        self.dirty.fetch_add(1, Ordering::Release);
        self.wake.notify_one();
    }

    async fn next(&self, seen: u64) -> u64 {
        loop {
            let dirty = self.dirty.load(Ordering::Acquire);
            if dirty != seen {
                return dirty;
            }
            self.wake.notified().await;
        }
    }

    pub(super) async fn run(
        self: Arc<Self>,
        owner: Weak<LocalRuntime>,
        mut closed: watch::Receiver<Option<Option<String>>>,
        mut revoked: watch::Receiver<bool>,
    ) {
        let mut seen = 0;
        let mut failed = false;
        loop {
            if closed.borrow().is_some() || *revoked.borrow() {
                return;
            }
            tokio::select! {
                _ = closed.changed() => return,
                _ = revoked.changed() => return,
                dirty = self.next(seen) => seen = dirty,
            }
            let Some(runtime) = owner.upgrade() else {
                return;
            };
            let Ok(generation) = runtime.current() else {
                return;
            };
            let fence = runtime.summary_fence(generation.generation_id);
            let _barrier = self.barrier.lock().await;
            // Include notifications received while waiting for the barrier.
            // Marks made during the RPC get a single follow-up pass.
            let allowed = || {
                runtime.summary_live()
                    && !runtime.recovery.rebuilding()
                    && runtime.recovery.ready().is_ok()
                    && runtime
                        .current()
                        .is_ok_and(|current| fence == runtime.summary_fence(current.generation_id))
            };
            if !allowed() {
                continue;
            }
            seen = self.dirty.load(Ordering::Acquire);
            match runtime
                .refresh_summary(&generation, allowed, SummaryWrite::Display)
                .await
            {
                Ok(true) => failed = false,
                Err(error) if !failed && allowed() => {
                    runtime.announce(&format!("Session title could not be refreshed: {error}"));
                    failed = true;
                }
                _ => {}
            }
        }
    }
}

async fn fenced_read<T>(
    allowed: &impl Fn() -> bool,
    read: impl Future<Output = Result<T>>,
) -> Result<Option<T>> {
    if !allowed() {
        return Ok(None);
    }
    let result = read.await;
    if allowed() {
        result.map(Some)
    } else {
        Ok(None)
    }
}

impl LocalRuntime {
    pub(super) fn mark_summary_dirty(&self) {
        self.summary.mark_dirty();
    }

    pub(super) fn summary_live(&self) -> bool {
        self.closed.borrow().is_none() && !*self.lease.revoked.borrow()
    }

    pub(super) fn advance_history_revision(&self) {
        self.history_revision.fetch_add(1, Ordering::AcqRel);
    }

    fn summary_fence(&self, generation: u64) -> Fence {
        Fence {
            generation,
            history_revision: self.history_revision.load(Ordering::Acquire),
        }
    }

    // Callers hold the summary barrier through the native read and SQLite commit.
    pub(super) async fn refresh_summary(
        &self,
        generation: &Generation,
        allowed: impl Fn() -> bool,
        write: SummaryWrite,
    ) -> Result<bool> {
        if !self.has_history.load(Ordering::Acquire) {
            return Ok(false);
        }
        let binding = generation.native.binding();
        let Some(session) = fenced_read(&allowed, async {
            let span = super::telemetry::start();
            let result = generation.native.summary().await.map_err(ClientError::from);
            super::telemetry::summary_span(
                "summary_rpc",
                generation.generation_id,
                &binding.session.id,
                span,
            );
            result
        })
        .await?
        else {
            return Ok(false);
        };
        if session.id != binding.session.id {
            return Err(ClientError::RemoteResponse);
        }
        let span = super::telemetry::start();
        let changed = match write {
            SummaryWrite::Display => {
                self.store
                    .save_summary(&binding.server_id, &session, &allowed)
                    .await
            }
            SummaryWrite::Replacement => {
                let mut replacement = binding.clone();
                replacement.session = session.clone();
                self.store.update_session(&replacement, &allowed).await
            }
        };
        super::telemetry::summary_span(
            "summary_sqlite",
            generation.generation_id,
            &binding.session.id,
            span,
        );
        if changed? && allowed() {
            let _ = self.events.send(SessionEvent::SessionUpdated { session });
        }
        Ok(allowed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[tokio::test]
    async fn summary_coalesces_marks_and_discards_reads_crossing_a_fence() -> Result<()> {
        let work = SummaryWork::default();
        work.mark_dirty();
        work.mark_dirty();
        assert_eq!(work.next(0).await, 2);
        for next in [
            Fence {
                generation: 1,
                history_revision: 2,
            },
            Fence {
                generation: 2,
                history_revision: 1,
            },
        ] {
            let original = Fence {
                generation: 1,
                history_revision: 1,
            };
            let current = Cell::new(original);
            let result = fenced_read(&|| current.get() == original, async {
                work.mark_dirty();
                work.mark_dirty();
                tokio::task::yield_now().await;
                current.set(next);
                Ok("obsolete summary")
            })
            .await?;
            assert_eq!(result, None);
        }
        assert_eq!(work.next(2).await, 6);
        assert_eq!(
            fenced_read(&|| true, async { Ok("latest summary") }).await?,
            Some("latest summary")
        );
        Ok(())
    }
}

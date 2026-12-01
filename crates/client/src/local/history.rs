use super::{Generation, LocalRuntime, codex_home};
use crate::{ClientError, Result};
use remote_codex_core::{
    desktop::ToolOutputSource,
    session::{HistoryPage, Session, SessionBinding},
};
use remote_codex_protocol::Fault;
use std::{future::Future, path::Path, sync::Arc, time::Duration};
use tokio::sync::{Semaphore, watch};

const HISTORY_BUDGET: Duration = Duration::from_secs(2);
const OUTPUT_BUDGET: Duration = Duration::from_secs(5);
static OFFLINE_READERS: Semaphore = Semaphore::const_new(2);

#[derive(Clone, Copy, Default)]
pub(super) struct HistoryRevision {
    number: u64,
    editing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct HistoryFence {
    pub(crate) generation: u64,
    pub(crate) revision: u64,
}

pub(super) struct HistoryEdit<'a>(&'a watch::Sender<HistoryRevision>);

impl Drop for HistoryEdit<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|revision| revision.editing = false);
    }
}

pub(crate) async fn read(
    program: &remote_codex_adapter::program::Launch,
    binding: &SessionBinding,
    cursor: Option<&str>,
) -> Result<HistoryPage> {
    let (program, binding, cursor) = (program.clone(), binding.clone(), cursor.map(str::to_owned));
    let home = binding.codex_home.clone();
    offline_read(&home, async move {
        remote_codex_adapter::thread::history::read(&program, &binding, cursor.as_deref()).await
    })
    .await
}

pub(crate) async fn read_output(
    program: remote_codex_adapter::program::Launch,
    binding: SessionBinding,
    source: ToolOutputSource,
) -> Result<String> {
    let home = binding.codex_home.clone();
    offline_read(&home, async move {
        remote_codex_adapter::thread::history::read_output(&program, &binding, &source).await
    })
    .await
}

async fn offline_read<T: Send + 'static>(
    home: &str,
    read: impl Future<Output = std::result::Result<T, Fault>> + Send + 'static,
) -> Result<T> {
    if codex_home()? != Path::new(home) {
        return Err(ClientError::Argument(
            "session belongs to another local CODEX_HOME",
        ));
    }
    let permit = OFFLINE_READERS
        .acquire()
        .await
        .map_err(|_| ClientError::RemoteResponse)?;
    // Keep the permit through App Server shutdown even if the preview is discarded.
    Ok(tokio::spawn(async move {
        let _permit = permit;
        read.await
    })
    .await
    .map_err(|_| ClientError::RemoteResponse)??)
}

impl LocalRuntime {
    pub(crate) async fn history(&self, cursor: Option<&str>) -> Result<HistoryPage> {
        self.live_read(HISTORY_BUDGET, |generation| async move {
            session_page(
                &self.binding.session,
                self.persisted_session_id().is_some(),
                async {
                    let mut page = generation.native.history(cursor).await?;
                    self.store.message_times(&mut page).await?;
                    self.store
                        .apply_shell_changes(&self.binding.server_id, &mut page)
                        .await?;
                    Ok(page)
                },
            )
            .await
        })
        .await
    }

    pub(crate) async fn tool_output(&self, source: &ToolOutputSource) -> Result<String> {
        self.live_read(OUTPUT_BUDGET, |generation| async move {
            if self.persisted_session_id().is_none() {
                return Err(Fault::new(
                    "HISTORY_ITEM_UNAVAILABLE",
                    "This session has no saved history.",
                )
                .into());
            }
            Ok(generation.native.tool_output(source).await?)
        })
        .await
    }

    async fn live_read<T, F: Future<Output = Result<T>>>(
        &self,
        budget: Duration,
        read: impl FnOnce(Arc<Generation>) -> F,
    ) -> Result<T> {
        let operation = async {
            let _admission = self.history_gate.lock().await;
            let cancelled = self.history_cancelled();
            let (generation, fence) = self.history_reader()?;
            fenced_read(fence, || self.history_fence(), cancelled, read(generation)).await
        };
        tokio::select! {
            biased;
            _ = tokio::time::sleep(budget) => Err(Fault::new(
                "HISTORY_READ_TIMEOUT", "Reading session history timed out. Retry the read."
            ).into()),
            result = operation => result,
        }
    }

    pub(super) fn history_cancelled(&self) -> impl Future<Output = ()> + use<> {
        let mut revision = self.history_revision.subscribe();
        let mut closed = self.closed.subscribe();
        let mut revoked = self.lease.revoked.clone();
        async move {
            tokio::select! {
                _ = revision.changed() => {},
                _ = closed.changed() => {},
                _ = revoked.changed() => {},
            }
        }
    }

    pub(super) fn history_reader(&self) -> Result<(Arc<Generation>, HistoryFence)> {
        let generation = self.current()?;
        let revision = *self.history_revision.borrow();
        if revision.editing || !self.summary_live() || self.recovery.rebuilding() {
            return Err(history_changed());
        }
        let fence = HistoryFence {
            generation: generation.generation_id,
            revision: revision.number,
        };
        Ok((generation, fence))
    }

    pub(crate) fn history_fence(&self) -> Result<HistoryFence> {
        self.history_reader().map(|(_, fence)| fence)
    }

    pub(super) fn advance_history_revision(&self) {
        self.history_revision.send_modify(|revision| {
            revision.number = revision.number.wrapping_add(1);
        });
    }

    pub(super) fn begin_history_edit(&self) -> HistoryEdit<'_> {
        self.history_revision.send_modify(|revision| {
            revision.number = revision.number.wrapping_add(1);
            revision.editing = true;
        });
        HistoryEdit(&self.history_revision)
    }

    pub(super) fn history_revision(&self) -> u64 {
        self.history_revision.borrow().number
    }
}

pub(crate) fn history_changed() -> ClientError {
    Fault::new(
        "HISTORY_READ_STALE",
        "Session history or control changed. Retry the read.",
    )
    .into()
}

async fn fenced_read<T>(
    fence: HistoryFence,
    current: impl FnOnce() -> Result<HistoryFence>,
    cancelled: impl Future<Output = ()>,
    read: impl Future<Output = Result<T>>,
) -> Result<T> {
    let result = tokio::select! {
        biased;
        _ = cancelled => return Err(history_changed()),
        result = read => result,
    };
    if current()? != fence {
        return Err(history_changed());
    }
    result
}

async fn session_page(
    session: &Session,
    persisted: bool,
    read: impl Future<Output = Result<HistoryPage>>,
) -> Result<HistoryPage> {
    if persisted {
        return read.await;
    }
    Ok(HistoryPage {
        session: session.clone(),
        turns: Vec::new(),
        next_cursor: None,
    })
}

#[cfg(test)]
mod tests;

use super::{LocalRuntime, intent::Intent};
use crate::{ClientError, Result};
use remote_codex_core::{session::SessionEvent, status::TokenUsage};
use std::sync::Arc;

pub(super) fn start(runtime: &Arc<LocalRuntime>) -> Result<()> {
    let cancelled = runtime.history_cancelled();
    let Ok((generation, fence)) = runtime.history_reader() else {
        return Ok(());
    };
    if generation.native.rollout_path().is_none() {
        return Ok(());
    }
    let revision = {
        let intent = runtime
            .intent
            .lock()
            .map_err(|_| ClientError::RemoteResponse)?;
        if intent.status.usage.is_some() {
            return Ok(());
        }
        intent.usage_revision
    };
    let owner = Arc::downgrade(runtime);
    tokio::spawn(async move {
        let usage = tokio::select! {
            biased;
            _ = cancelled => return,
            usage = generation.native.historical_usage() => usage,
        };
        let (Some(runtime), Some(usage)) = (owner.upgrade(), usage) else {
            return;
        };
        if let Ok(mut intent) = runtime.intent.lock()
            && runtime
                .history_fence()
                .is_ok_and(|current| current == fence)
            && let Some(event) = restore(&mut intent, revision, usage)
        {
            let _ = runtime.events.send(event);
        }
    });
    Ok(())
}

fn restore(intent: &mut Intent, revision: u64, usage: TokenUsage) -> Option<SessionEvent> {
    if intent.usage_revision != revision || intent.status.usage.is_some() {
        return None;
    }
    intent.status.usage = Some(usage.clone());
    Some(SessionEvent::UsageChanged { usage })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(total_tokens: u64) -> TokenUsage {
        TokenUsage {
            last_tokens: 1,
            total_tokens,
            input_tokens: 1,
            cached_input_tokens: 0,
            output_tokens: 0,
            reasoning_tokens: 0,
            context_window: None,
        }
    }

    #[test]
    fn scan_started_before_live_usage_or_revert_cannot_publish() {
        let mut intent = Intent::default();
        let scan = intent.usage_revision;
        intent.observe(&SessionEvent::UsageChanged { usage: usage(12) });
        assert!(restore(&mut intent, scan, usage(6)).is_none());
        assert_eq!(
            intent.status.usage.as_ref().map(|usage| usage.total_tokens),
            Some(12)
        );

        let scan = intent.usage_revision;
        intent.usage_revision += 1;
        intent.status.usage = None;
        assert!(restore(&mut intent, scan, usage(6)).is_none());
        let scan = intent.usage_revision;
        assert!(matches!(
            restore(&mut intent, scan, usage(5)),
            Some(SessionEvent::UsageChanged { usage }) if usage.total_tokens == 5
        ));
    }
}

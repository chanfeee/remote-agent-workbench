use super::{SessionHandle, ToolOutputChunk, ToolOutputSource};
use crate::{
    ClientError, Result,
    local::history::{HistoryFence, history_changed},
};
use std::{collections::VecDeque, future::Future};
use tokio::sync::Mutex;

const CHUNK_BYTES: usize = 256 * 1024;
const CACHE_BYTES: usize = 64 * 1024 * 1024;

/// Only expanded historical outputs are cached, and only for this session handle.
#[derive(Default)]
pub(super) struct OutputCache {
    entries: VecDeque<(ToolOutputSource, String)>,
    bytes: usize,
    fence: Option<HistoryFence>,
}

impl OutputCache {
    fn get(&self, source: &ToolOutputSource) -> Option<&str> {
        self.entries
            .iter()
            .find(|(key, _)| {
                key.session == source.session && key.turn == source.turn && key.item == source.item
            })
            .map(|(_, text)| text.as_str())
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.fence = None;
    }

    fn insert(&mut self, source: ToolOutputSource, text: String) -> Result<()> {
        if text.len() > CACHE_BYTES {
            return Err(ClientError::Argument(
                "This tool output exceeds the display limit.",
            ));
        }
        while self.bytes + text.len() > CACHE_BYTES || self.entries.len() >= 64 {
            if let Some((_, previous)) = self.entries.pop_front() {
                self.bytes -= previous.len();
            }
        }
        self.bytes += text.len();
        self.entries.push_back((source, text));
        Ok(())
    }

    async fn read_chunk(
        cache: &Mutex<Self>,
        source: &ToolOutputSource,
        offset: usize,
        current: impl Fn() -> Result<HistoryFence>,
        read: impl Future<Output = Result<String>>,
    ) -> Result<ToolOutputChunk> {
        let fence = {
            let cache = cache.lock().await;
            let fence = current()?;
            if cache.fence == Some(fence)
                && let Some(text) = cache.get(source)
            {
                return chunk(text, offset);
            }
            fence
        };
        let text = read.await?;
        let mut cache = cache.lock().await;
        if current()? != fence {
            return Err(history_changed());
        }
        if cache.fence != Some(fence) {
            cache.clear();
            cache.fence = Some(fence);
        }
        if let Some(text) = cache.get(source) {
            return chunk(text, offset);
        }
        let result = chunk(&text, offset)?;
        cache.insert(source.clone(), text)?;
        Ok(result)
    }
}

impl SessionHandle {
    pub async fn tool_output(
        &self,
        source: ToolOutputSource,
        offset: usize,
    ) -> Result<ToolOutputChunk> {
        if source.session != self.session().id {
            return Err(ClientError::Argument(
                "Tool output belongs to another session.",
            ));
        }
        OutputCache::read_chunk(
            &self.outputs,
            &source,
            offset,
            || self.runtime.history_fence(),
            self.runtime.tool_output(&source),
        )
        .await
    }
}

pub(super) fn chunk(text: &str, offset: usize) -> Result<ToolOutputChunk> {
    if !text.is_char_boundary(offset) {
        return Err(ClientError::Argument("Invalid tool output offset."));
    }
    let mut end = offset.saturating_add(CHUNK_BYTES).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Ok(ToolOutputChunk {
        text: text[offset..end].into(),
        next_offset: (end < text.len()).then_some(end),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[tokio::test]
    async fn live_fetch_releases_cache_lock_and_cannot_insert_after_revert() -> Result<()> {
        let cache = Mutex::new(OutputCache::default());
        let initial = HistoryFence {
            generation: 1,
            revision: 2,
        };
        let source = ToolOutputSource {
            session: "s".into(),
            turn: "t".into(),
            cursor: None,
            item: "i".into(),
        };
        let revision = Cell::new(initial);
        let current = || Ok(revision.get());
        let stale = OutputCache::read_chunk(&cache, &source, 0, current, async {
            assert!(cache.try_lock().is_ok());
            revision.set(HistoryFence {
                revision: 3,
                ..initial
            });
            Ok("reverted output".into())
        })
        .await;
        assert!(
            matches!(&stale, Err(error) if error.code() == "HISTORY_READ_STALE"),
            "{stale:?}"
        );
        assert!(cache.lock().await.entries.is_empty());
        let fresh = OutputCache::read_chunk(&cache, &source, 0, current, async {
            Ok("current output".into())
        })
        .await?;
        assert_eq!(fresh.text, "current output");
        let cached = OutputCache::read_chunk(&cache, &source, 0, current, async {
            Err(ClientError::Argument("cache hit made a native request"))
        })
        .await?;
        assert_eq!(cached.text, fresh.text);
        Ok(())
    }

    #[test]
    fn chunks_preserve_unicode_and_cache_is_cleared() -> Result<()> {
        let text = format!("{}中🙂end", "x".repeat(CHUNK_BYTES - 1));
        let first = chunk(&text, 0)?;
        let second = chunk(&text, first.next_offset.ok_or(ClientError::RemoteResponse)?)?;
        assert_eq!(first.text + &second.text, text);
        assert_eq!(second.next_offset, None);
        assert!(chunk(&text, CHUNK_BYTES).is_err());
        assert!(chunk(&text, text.len() + 1).is_err());
        let mut cache = OutputCache::default();
        let mut source = ToolOutputSource {
            session: "s".into(),
            turn: "t".into(),
            cursor: None,
            item: "i".into(),
        };
        cache.insert(source.clone(), text)?;
        source.cursor = Some("another page".into());
        assert!(cache.get(&source).is_some());
        source.turn = "another turn".into();
        assert!(cache.get(&source).is_none());
        cache.clear();
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
        Ok(())
    }
}

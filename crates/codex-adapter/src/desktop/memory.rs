use crate::thread::Thread;
use remote_codex_protocol::Fault;
use serde_json::json;
use std::collections::BTreeSet;

impl Thread {
    pub async fn memory_available(&self) -> Result<bool, Fault> {
        let mut cursor = None;
        let mut seen = BTreeSet::new();
        loop {
            let page = self
                .codex
                .engine
                .call(
                    "experimentalFeature/list",
                    json!({"cursor":cursor,"limit":100}),
                )
                .await?;
            let items = page["data"]
                .as_array()
                .ok_or_else(|| Fault::new("NATIVE_CATALOG", "Missing native feature list."))?;
            if let Some(memory) = items.iter().find(|item| item["name"] == "memories") {
                return Ok(memory["enabled"] == true);
            }
            let Some(next) = page["nextCursor"].as_str() else {
                return Ok(false);
            };
            if !seen.insert(next.to_owned()) {
                return Err(Fault::new(
                    "NATIVE_CATALOG",
                    "The native feature cursor was repeated.",
                ));
            }
            cursor = Some(next.to_owned());
        }
    }

    pub async fn set_memory(&self, enabled: bool) -> Result<(), Fault> {
        let mode = if enabled { "enabled" } else { "disabled" };
        self.codex
            .engine
            .call(
                "thread/memoryMode/set",
                json!({"threadId":self.binding.session.id,"mode":mode}),
            )
            .await?;
        Ok(())
    }
}

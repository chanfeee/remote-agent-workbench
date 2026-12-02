mod composer;
mod mcp_status;
mod memory;
pub use composer::tab::tab_plugin;

use crate::{engine::Engine, thread::Thread};
use remote_codex_core::desktop::{AccountStatus, ConfirmedSettings, McpStatus, ModelOption};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::path::Path;
use tokio::{sync::broadcast::error::RecvError, task::JoinHandle};

pub struct NativeAccount {
    engine: Engine,
    account_events: Option<JoinHandle<()>>,
}
impl NativeAccount {
    pub async fn open(program: &crate::program::Launch, home: &Path) -> Result<Self, Fault> {
        Ok(Self {
            engine: Engine::local(program, home).await?.0,
            account_events: None,
        })
    }
    /// A successful login also changes the credentials loaded by other local app servers.
    pub fn watch_account(&mut self, notify: impl Fn(bool) + Send + 'static) {
        let mut events = self.engine.subscribe();
        let task = tokio::spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => match event["method"].as_str() {
                        Some("account/updated") => notify(false),
                        Some("account/login/completed") => {
                            notify(event["params"]["success"] == true)
                        }
                        Some("remoteCodex/engineClosed") => break,
                        _ => {}
                    },
                    Err(RecvError::Lagged(_)) => notify(false),
                    Err(RecvError::Closed) => break,
                }
            }
        });
        if let Some(previous) = self.account_events.replace(task) {
            previous.abort();
        }
    }
    pub async fn status(&self) -> Result<AccountStatus, Fault> {
        let value = self
            .engine
            .call("account/read", json!({"refreshToken":false}))
            .await?;
        Ok(AccountStatus {
            logged_in: !value["account"].is_null() || value["requiresOpenaiAuth"] == false,
            email: value["account"]["email"].as_str().map(str::to_owned),
            plan: value["account"]["planType"].as_str().map(str::to_owned),
        })
    }
    pub async fn login(&self) -> Result<(String, String), Fault> {
        let value = self
            .engine
            .call("account/login/start", json!({"type":"chatgpt"}))
            .await?;
        Ok((required(&value, "loginId")?, required(&value, "authUrl")?))
    }
    pub async fn cancel(&self, id: &str) -> Result<(), Fault> {
        self.engine
            .call("account/login/cancel", json!({"loginId":id}))
            .await?;
        Ok(())
    }
    pub async fn feedback(
        &self,
        reason: &str,
        include_logs: bool,
        thread: Option<&str>,
    ) -> Result<(), Fault> {
        if reason.trim().is_empty() || reason.chars().count() > 4000 {
            return Err(Fault::new(
                "FEEDBACK_LENGTH",
                "Enter feedback of up to 4000 characters.",
            ));
        }
        self.engine
            .call(
                "feedback/upload",
                json!({
                    "classification": "other",
                    "reason": reason.trim(),
                    "includeLogs": include_logs,
                    "threadId": thread.filter(|_| include_logs)
                }),
            )
            .await?;
        Ok(())
    }
    pub async fn usage(&self) -> Result<remote_codex_core::status::AccountUsage, Fault> {
        crate::usage::read(&self.engine).await
    }
    pub async fn defaults(
        &self,
        mode: &str,
    ) -> Result<remote_codex_core::desktop::SessionDefaults, Fault> {
        crate::defaults::read(&self.engine, mode).await
    }
    pub async fn close(&self) {
        self.engine.shutdown().await;
    }
}
impl Drop for NativeAccount {
    fn drop(&mut self) {
        if let Some(events) = self.account_events.take() {
            events.abort();
        }
        self.engine.stop();
    }
}

impl Thread {
    pub async fn models(&self) -> Result<Vec<ModelOption>, Fault> {
        Ok(crate::defaults::catalog(&self.codex.engine).await?.models)
    }
    pub async fn mcp_status(&self) -> Result<Vec<McpStatus>, Fault> {
        mcp_status::list(&self.codex.engine, &self.binding.session.id, |servers| {
            Ok(servers
                .iter()
                .map(|v| McpStatus {
                    name: text(v, "name"),
                    status: v["runtimeStatus"].as_str().unwrap_or("unknown").into(),
                    authentication: text(v, "authStatus"),
                    tools: v["tools"].as_object().map_or(0, |v| v.len()),
                })
                .collect())
        })
        .await
    }
}
pub fn settings(value: &Value) -> ConfirmedSettings {
    ConfirmedSettings {
        mode: crate::goals::current_mode(value),
        model: text(value, "model"),
        effort: value["effort"].as_str().map(str::to_owned),
        service_tier: value["serviceTier"].as_str().map(str::to_owned),
        summary: value["summary"].as_str().map(str::to_owned),
        plan_effort: None,
        full_access: value["sandboxPolicy"]["type"] == "dangerFullAccess",
        approval_policy: value["approvalPolicy"].as_str().unwrap_or("custom").into(),
        reviewer: value["approvalsReviewer"].as_str().unwrap_or("user").into(),
    }
}
pub use crate::tools::project as tool;
fn text(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().into()
}
fn required(value: &Value, key: &str) -> Result<String, Fault> {
    value[key].as_str().map(str::to_owned).ok_or_else(|| {
        Fault::new(
            "NATIVE_ACCOUNT_RESPONSE",
            "Codex returned an invalid login response.",
        )
    })
}

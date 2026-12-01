//! Optional user-configured desktop companion. Handles and object contents are
//! returned only by that companion. A remote workspace cannot configure it.
mod protocol;
use super::{ComposerCatalog, ComposerReference, ReferenceKind};
use crate::{ClientError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use tokio::sync::{Mutex, RwLock};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum HostCommand {
    Cloud,
    CloudEnvironment,
    Local,
    Chat,
    Pet,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Target {
    id: String,
    name: String,
}
#[derive(Default, Deserialize, Serialize)]
pub struct Catalog {
    #[serde(default)]
    pub commands: Vec<HostCommand>,
    #[serde(default)]
    pub environments: Vec<Target>,
    #[serde(default)]
    pub projects: Vec<Target>,
    #[serde(default, skip_serializing)]
    pub items: Vec<ComposerReference>,
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum HostAction {
    Open {
        mode: HostCommand,
        target: Option<String>,
    },
    Send {
        chat: String,
        text: String,
    },
    Close {
        chat: String,
    },
    Pet,
}
#[derive(Default, Serialize, Deserialize)]
pub struct HostResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub awake: Option<bool>,
}

fn configured() -> Option<PathBuf> {
    std::env::var_os("RAW_COMPOSER_HOST")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
fn unavailable() -> ClientError {
    ClientError::Argument("This desktop host capability is unavailable.")
}
fn label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}

impl Catalog {
    fn accepts(&self, mode: HostCommand, target: Option<&str>) -> bool {
        if !self.commands.contains(&mode) {
            return false;
        }
        match mode {
            HostCommand::Cloud | HostCommand::Local => {
                let items = if mode == HostCommand::Cloud {
                    &self.environments
                } else {
                    &self.projects
                };
                target.is_some_and(|id| items.iter().any(|item| item.id == id))
            }
            HostCommand::Chat => target.is_none(),
            _ => false,
        }
    }
}

async fn read_catalog(host: &std::path::Path, scope: Option<&str>) -> Result<Catalog> {
    let result = protocol::request(host, scope, json!({"action":"catalog"})).await?;
    let catalog: Catalog = serde_json::from_value(result)?;
    if catalog.items.len() > 4096
        || catalog
            .environments
            .iter()
            .chain(&catalog.projects)
            .any(|t| !label(&t.id) || !label(&t.name))
        || catalog.items.iter().any(|r| {
            r.kind != ReferenceKind::Host
                || !label(&r.name)
                || !label(&r.path)
                || !r.path.contains("://")
        })
    {
        return Err(ClientError::Argument("Invalid desktop host catalog."));
    }
    Ok(catalog)
}
pub async fn catalog(scope: Option<&str>) -> Result<Catalog> {
    let Some(host) = configured() else {
        return Ok(Catalog::default());
    };
    read_catalog(&host, scope).await
}
pub(crate) async fn add_mentions(target: &mut ComposerCatalog, scope: Option<&str>) {
    match catalog(scope).await {
        Ok(catalog) => target.items.extend(catalog.items),
        Err(e) => target.warnings.push(e.to_string()),
    }
}
pub(crate) async fn resolve(scope: &str, reference: &ComposerReference) -> Result<String> {
    let host = configured().ok_or_else(unavailable)?;
    let value = protocol::request(
        &host,
        Some(scope),
        json!({"action":"resolve","reference":reference}),
    )
    .await?;
    if value["path"] != reference.path {
        return Err(ClientError::Argument(
            "Desktop host returned a different object.",
        ));
    }
    let content = value["text"]
        .as_str()
        .filter(|text| text.len() <= 65536)
        .ok_or(ClientError::RemoteResponse)?;
    Ok(content.to_owned())
}

struct OpenChat {
    scope: Option<String>,
    host: PathBuf,
    id: String,
    active: bool,
}
// Each window owns its handles. Serialize messages and closure only within the selected host chat.
#[derive(Default)]
pub struct HostChats {
    closed: RwLock<bool>,
    chats: Mutex<HashMap<String, Arc<Mutex<OpenChat>>>>,
}
impl HostChats {
    pub async fn action(&self, scope: Option<&str>, request: HostAction) -> Result<HostResult> {
        match request {
            HostAction::Open { mode, target } => {
                // Teardown must see every handle opened by this window, including in-flight opens.
                let closed = self.closed.read().await;
                if *closed {
                    return Err(unavailable());
                }
                let host = configured().ok_or_else(unavailable)?;
                if !read_catalog(&host, scope)
                    .await?
                    .accepts(mode, target.as_deref())
                {
                    return Err(unavailable());
                }
                let value = protocol::request(
                    &host,
                    scope,
                    json!({"action":"open","mode":mode,"target":target}),
                )
                .await?;
                let id = value["chat"]
                    .as_str()
                    .filter(|s| label(s))
                    .ok_or(ClientError::RemoteResponse)?;
                let handle = uuid::Uuid::new_v4().to_string();
                self.chats.lock().await.insert(
                    handle.clone(),
                    Arc::new(Mutex::new(OpenChat {
                        scope: scope.map(str::to_owned),
                        host,
                        id: id.into(),
                        active: true,
                    })),
                );
                Ok(HostResult {
                    chat: Some(handle),
                    text: value["text"].as_str().map(str::to_owned),
                    awake: None,
                })
            }
            HostAction::Pet => {
                let host = configured().ok_or_else(unavailable)?;
                if !read_catalog(&host, scope)
                    .await?
                    .commands
                    .contains(&HostCommand::Pet)
                {
                    return Err(unavailable());
                }
                let value = protocol::request(&host, scope, json!({"action":"pet"})).await?;
                Ok(HostResult {
                    awake: Some(
                        value["awake"]
                            .as_bool()
                            .ok_or(ClientError::RemoteResponse)?,
                    ),
                    ..Default::default()
                })
            }
            HostAction::Send { chat, text } => {
                if text.trim().is_empty() || text.len() > 131072 {
                    return Err(ClientError::Argument(
                        "Enter a host message of up to 128 KiB.",
                    ));
                }
                self.exchange(scope, &chat, Some(text)).await
            }
            HostAction::Close { chat } => self.exchange(scope, &chat, None).await,
        }
    }
    async fn exchange(
        &self,
        scope: Option<&str>,
        handle: &str,
        message: Option<String>,
    ) -> Result<HostResult> {
        let chat = self
            .chats
            .lock()
            .await
            .get(handle)
            .cloned()
            .ok_or_else(unavailable)?;
        let mut chat = chat.lock().await;
        if !chat.active || chat.scope.as_deref() != scope {
            return Err(unavailable());
        }
        if let Some(text) = message {
            let value = protocol::request(
                &chat.host,
                scope,
                json!({"action":"send","chat":chat.id,"text":text}),
            )
            .await?;
            let text = value["text"].as_str().ok_or(ClientError::RemoteResponse)?;
            return Ok(HostResult {
                text: Some(text.into()),
                ..Default::default()
            });
        }
        protocol::request(&chat.host, scope, json!({"action":"close","chat":chat.id})).await?;
        chat.active = false;
        self.chats.lock().await.remove(handle);
        Ok(HostResult::default())
    }
}

impl HostChats {
    pub async fn shutdown(&self) {
        *self.closed.write().await = true;
        let chats = std::mem::take(&mut *self.chats.lock().await);
        let mut tasks = tokio::task::JoinSet::new();
        for (_, chat) in chats {
            tasks.spawn(async move {
                let mut chat = chat.lock().await;
                if chat.active {
                    chat.active = false;
                    if let Err(err) = protocol::request(
                        &chat.host,
                        chat.scope.as_deref(),
                        json!({"action":"close","chat":chat.id}),
                    )
                    .await
                    {
                        eprintln!("Could not release desktop host chat: {err}");
                    }
                }
            });
        }
        while tasks.join_next().await.is_some() {}
    }
}

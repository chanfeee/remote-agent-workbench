use super::content::{FileDocument, check_file};
use crate::{
    error::{Error, Result},
    state::{AppState, WindowState},
};
use remote_codex_client::application::FileServerBinding;
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum WindowTarget {
    Server {
        server: String,
    },
    Workspace {
        server: String,
        path: String,
    },
    Session {
        id: String,
    },
    File {
        context: String,
        transfer: String,
        document: Box<FileDocument>,
        #[serde(skip)]
        binding: Option<FileServerBinding>,
    },
}
impl WindowTarget {
    pub(crate) fn is_content(&self) -> bool {
        matches!(self, Self::File { .. })
    }
    pub(crate) fn content_title(&self) -> Option<String> {
        match self {
            Self::File { document, .. } => {
                Some(format!("{} · {} — RAW", document.path, document.server))
            }
            _ => None,
        }
    }
    pub(crate) fn file_server_binding(&self) -> Result<Option<FileServerBinding>> {
        match self {
            Self::File { binding, .. } => Ok(Some(binding.clone().ok_or_else(|| {
                Error::new(
                    "INVALID_FILE",
                    "The file window is missing its source connection.",
                )
            })?)),
            _ => Ok(None),
        }
    }

    pub(crate) async fn validate(
        &mut self,
        context: &WindowState,
        state: &AppState,
    ) -> Result<Option<(String, String)>> {
        match self {
            Self::File {
                context: id,
                transfer,
                document,
                binding,
            } => {
                uuid::Uuid::parse_str(transfer)
                    .map_err(|_| Error::new("INVALID_TRANSFER", "Invalid file transfer."))?;
                check_file(document)?;
                let files = context.files(id)?;
                if files.server() != document.server || files.path() != document.root {
                    return Err(Error::new(
                        "INVALID_FILE",
                        "This file belongs to a different location.",
                    ));
                }
                *binding = Some(files.server_binding()?);
                Ok(None)
            }
            Self::Server { server } => {
                if !context
                    .client
                    .servers()
                    .saved()
                    .await?
                    .iter()
                    .any(|s| s.name == *server)
                {
                    return Err(Error::new(
                        "NOT_FOUND",
                        "This server is no longer available.",
                    ));
                }
                Ok(None)
            }
            Self::Workspace { server, path } => {
                if !context
                    .client
                    .workspaces()
                    .list()
                    .await?
                    .iter()
                    .any(|w| w.server == *server && w.path == *path)
                {
                    return Err(Error::new(
                        "NOT_FOUND",
                        "This workspace is no longer available.",
                    ));
                }
                Ok(Some((server.clone(), path.clone())))
            }
            Self::Session { id } => {
                if state.open_session_ids()?.contains(id) {
                    return Err(Error::new(
                        "SESSION_IN_USE",
                        "This session is already open. Close it before opening it in a new window.",
                    ));
                }
                let session = context.client.sessions().resolve(id, None).await?;
                Ok(Some((session.server, session.session.cwd)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn file_window_binding_can_only_be_populated_by_the_native_launcher() -> Result<()> {
        let payload = json!({
            "kind": "file",
            "context": "origin-files",
            "transfer": "legacy-transfer",
            "document": { "kind": "preview", "server": "saved", "root": "/workspace", "path": "file.txt" }
        });
        let mut injected = payload.clone();
        injected["binding"] = json!({ "id": "injected" });
        let target: WindowTarget = serde_json::from_value(injected)?;
        assert!(target.file_server_binding().is_err());
        assert_eq!(serde_json::to_value(target)?, payload);
        Ok(())
    }
}

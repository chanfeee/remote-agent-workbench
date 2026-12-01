use super::snapshot::Snapshot;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;

const MAX_SNAPSHOTS: usize = 4;

/// Shared across execution channels so two chats in a nested or identical
/// workspace cannot both claim changes from the same time window.
pub(crate) struct WorkspaceWindows {
    active: Mutex<HashMap<PathBuf, Weak<AtomicBool>>>,
    readers: Arc<Semaphore>,
}

impl Default for WorkspaceWindows {
    fn default() -> Self {
        Self {
            active: Mutex::default(),
            readers: Arc::new(Semaphore::new(MAX_SNAPSHOTS)),
        }
    }
}

impl WorkspaceWindows {
    pub(crate) fn enter(&self, root: &Path) -> Option<Arc<AtomicBool>> {
        let mut active = self.active.lock().ok()?;
        active.retain(|_, token| token.strong_count() != 0);
        let mut exclusive = active.len() < MAX_SNAPSHOTS;
        for (path, token) in active.iter() {
            if (path.starts_with(root) || root.starts_with(path))
                && let Some(token) = token.upgrade()
            {
                token.store(false, Ordering::Release);
                exclusive = false;
            }
        }
        if let Some(token) = active.get(root).and_then(Weak::upgrade) {
            return Some(token);
        }
        let token = Arc::new(AtomicBool::new(exclusive));
        active.insert(root.to_owned(), Arc::downgrade(&token));
        Some(token)
    }
}

#[derive(Clone)]
pub(crate) struct ShellWorkspace {
    pub(crate) root: PathBuf,
    pub(crate) windows: Arc<WorkspaceWindows>,
}

impl ShellWorkspace {
    // Slow/disconnected shared filesystems must not stall execution. Keep the
    // permit in the blocking task even if this caller stops waiting for it.
    async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Path) -> Option<T> + Send + 'static,
    ) -> Option<T> {
        let permit = self.windows.readers.clone().try_acquire_owned().ok()?;
        let root = self.root.clone();
        let task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            f(&root)
        });
        tokio::time::timeout(Duration::from_millis(350), task)
            .await
            .ok()?
            .ok()?
    }
}

pub(super) struct CommandWindow {
    workspace: ShellWorkspace,
    exclusive: Arc<AtomicBool>,
    before: Option<Snapshot>,
    command: Option<(String, String)>,
}

impl CommandWindow {
    pub(super) async fn start(workspace: &ShellWorkspace, params: &Value) -> Option<Self> {
        let exclusive = workspace.windows.enter(&workspace.root)?;
        let command = command_identity(params);
        let before = if command.is_some()
            && exclusive.load(Ordering::Acquire)
            && permits_workspace_read(&params["sandbox"], &workspace.root)
        {
            // Absolute shell redirections may target the workspace even when
            // the command starts elsewhere. Only observe the bound root.
            workspace.read(Snapshot::capture).await
        } else {
            None
        };
        Some(Self {
            workspace: workspace.clone(),
            exclusive,
            before,
            command,
        })
    }

    pub(super) async fn finish(self, process: &str) -> Option<Value> {
        let before = self.before?;
        let (thread, item) = self.command?;
        if !self.exclusive.load(Ordering::Acquire) {
            return None;
        }
        let changes = self
            .workspace
            .read(move |root| Some(before.changes(&Snapshot::capture(root)?)))
            .await?;
        if changes.is_empty() || !self.exclusive.load(Ordering::Acquire) {
            return None;
        }
        let event = json!({"method":"remoteCodex/shellChanges","params":{
            "processId":process, "threadId":thread, "itemId":item, "changes":changes
        }});
        (serde_json::to_vec(&event).ok()?.len() < remote_codex_protocol::MAX_FRAME / 2)
            .then_some(event)
    }
}

// Native process IDs and chat process IDs differ. The exec-server's toolCallId
// is the exact id of the commandExecution item in the native thread.
fn command_identity(params: &Value) -> Option<(String, String)> {
    let field = |key| {
        params["metadata"]
            .get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
    };
    let thread = field("threadId")?;
    if params
        .pointer("/env/CODEX_THREAD_ID")
        .and_then(Value::as_str)
        .is_some_and(|env| env != thread)
    {
        return None;
    }
    Some((thread.to_owned(), field("toolCallId")?.to_owned()))
}

fn permits_workspace_read(sandbox: &Value, root: &Path) -> bool {
    let permissions = &sandbox["permissions"];
    if permissions.is_null() {
        return sandbox.is_null();
    }
    if permissions["type"] != "managed" {
        return false;
    }
    let filesystem = &permissions["file_system"];
    if filesystem["type"] == "unrestricted" {
        return true;
    }
    let Some(entries) = filesystem["entries"].as_array() else {
        return false;
    };
    // A service-side directory read cannot enforce individual native deny/glob
    // exceptions. Skip observation for these commands.
    filesystem["type"] == "restricted"
        && entries
            .iter()
            .all(|entry| matches!(entry["access"].as_str(), Some("read" | "write")))
        && entries.iter().any(|entry| {
            let path = &entry["path"];
            (path["type"] == "special" && path.pointer("/value/kind").is_some_and(|v| v == "root"))
                || (path["type"] == "path"
                    && path["path"].as_str().is_some_and(|dir| {
                        let dir = Path::new(dir);
                        dir.is_absolute() && root.starts_with(dir)
                    }))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_identity_requires_the_native_call_and_matching_thread() {
        let mut params =
            json!({"metadata":{"threadId":"thread","toolCallId":"call"},"processId":"123-uuid"});
        assert_eq!(
            command_identity(&params),
            Some(("thread".into(), "call".into()))
        );
        params["env"] = json!({"CODEX_THREAD_ID":"another-thread"});
        assert!(command_identity(&params).is_none());
        assert!(
            command_identity(&json!({"env":{"CODEX_THREAD_ID":"thread"},"processId":"call"}))
                .is_none()
        );
    }

    #[test]
    fn observation_requires_read_access_to_the_whole_workspace() {
        let root = Path::new("/workspace");
        let mut sandbox = json!({"permissions":{"type":"managed","file_system":{"type":"restricted",
            "entries":[{"access":"read","path":{"type":"special","value":{"kind":"root"}}}]}}});
        assert!(permits_workspace_read(&sandbox, root));
        sandbox["permissions"]["file_system"]["entries"] = json!([
            {"access":"read","path":{"type":"special","value":{"kind":"root"}}},
            {"access":"deny","path":{"type":"path","path":"/workspace/private.txt"}}
        ]);
        assert!(!permits_workspace_read(&sandbox, root));
        sandbox["permissions"]["file_system"]["entries"] =
            json!([{"access":"write","path":{"type":"path","path":"/workspace/subdir"}}]);
        assert!(!permits_workspace_read(&sandbox, root));
    }

    #[test]
    fn concurrent_commands_in_nested_workspaces_invalidate_both_windows() {
        let registry = WorkspaceWindows::default();
        let first = registry.enter(Path::new("/work"));
        let nested = registry.enter(Path::new("/work/scripts"));
        let other = registry.enter(Path::new("/work2"));
        assert!(first.as_ref().is_some_and(|t| !t.load(Ordering::Acquire)));
        assert!(nested.as_ref().is_some_and(|t| !t.load(Ordering::Acquire)));
        assert!(other.as_ref().is_some_and(|t| t.load(Ordering::Acquire)));
        drop((first, nested));
        assert!(
            registry
                .enter(Path::new("/work"))
                .is_some_and(|t| t.load(Ordering::Acquire))
        );
    }

    #[tokio::test]
    async fn a_concurrent_workspace_write_suppresses_the_patch_but_not_the_next_command()
    -> Result<(), Box<dyn std::error::Error>> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().canonicalize()?;
        let workspace = ShellWorkspace {
            root: root.clone(),
            windows: Default::default(),
        };
        let cwd = url::Url::from_directory_path(&root)
            .map_err(|_| "invalid cwd")?
            .to_string();
        let params = json!({"cwd":cwd,"metadata":{"threadId":"thread","toolCallId":"first"}});
        let first = CommandWindow::start(&workspace, &params)
            .await
            .ok_or("missing window")?;
        let editor = workspace.windows.enter(&root);
        std::fs::write(root.join("edited_elsewhere.txt"), "external change")?;
        drop(editor);
        assert!(first.finish("process-a").await.is_none());
        let second = CommandWindow::start(&workspace, &params)
            .await
            .ok_or("missing next window")?;
        std::fs::write(root.join("mine.txt"), "second command")?;
        let event = second.finish("process-b").await.ok_or("missing patch")?;
        let files = event["params"]["changes"]
            .as_array()
            .ok_or("missing changes")?;
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"].as_str(), root.join("mine.txt").to_str());
        Ok(())
    }
}

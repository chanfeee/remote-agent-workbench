mod git;
pub(crate) mod io;
mod process;
mod remove_tree;
mod search;
mod search_glob;
mod search_paths;
mod staging;
#[cfg(test)]
mod tests;
use crate::{Checked, Result, config::directory_identity};
use cap_std::fs::Dir;
use remote_codex_protocol::{Fault, FileRequest, MAX_TEXT_FILE, TextFile, transfer::RootIdentity};
use serde_json::{Value, json};
use std::{collections::HashMap, time::Instant};

#[derive(Default)]
pub(crate) struct Files {
    stages: HashMap<String, staging::Staged>,
    revisions: io::RevisionCache,
}

impl Files {
    pub(crate) fn has_active_stages(&mut self) -> bool {
        self.prune_expired_stages();
        !self.stages.is_empty()
    }

    pub(crate) fn dispatch(
        &mut self,
        owner: &str,
        workspace: &str,
        expected_root: Option<&RootIdentity>,
        operation: &FileRequest,
    ) -> Result<Value> {
        self.prune_expired_stages();
        if let FileRequest::CancelWrite { token } = operation {
            self.stage(owner, workspace, token)?;
            self.stages.remove(token);
            return Ok(json!({}));
        }
        let dir = workspace_directory(workspace, expected_root)?;
        match operation {
            FileRequest::FindFiles {
                query,
                glob,
                limit,
                cursor,
            } => {
                let search = search::Search::new(
                    &dir,
                    workspace,
                    glob.as_deref(),
                    *limit,
                    cursor.as_deref(),
                )?;
                encode(search.find(query)?)
            }
            FileRequest::SearchText {
                query,
                glob,
                case_sensitive,
                max_matches,
                cursor,
            } => {
                let search = search::Search::new(
                    &dir,
                    workspace,
                    glob.as_deref(),
                    *max_matches,
                    cursor.as_deref(),
                )?;
                encode(search.text(query, *case_sensitive)?)
            }
            FileRequest::GitStatus => encode(git::status(workspace)?),
            FileRequest::GitDiff {
                path,
                staged,
                context_lines,
                cursor,
            } => encode(git::diff(
                &dir,
                workspace,
                path.as_deref(),
                *staged,
                *context_lines,
                *cursor,
            )?),
            FileRequest::GitWorktreeAdd { parent, name } => {
                encode(git::add_worktree(workspace, parent, name)?)
            }
            FileRequest::RemoveTree {
                path,
                expected_revision,
            } => encode(remove_tree::remove(
                &dir,
                path,
                expected_revision.as_deref(),
            )?),
            FileRequest::List { path } => encode(io::list(&dir, path)?),
            FileRequest::Read {
                path,
                offset,
                revision,
            } => encode(io::read_chunk(
                &dir,
                &io::relative(path, false)?,
                *offset,
                revision.as_deref(),
                &mut self.revisions,
            )?),
            FileRequest::ReadTail {
                path,
                max_bytes,
                end_offset,
            } => encode(io::read_tail(&dir, path, *max_bytes, *end_offset)?),
            FileRequest::BeginWrite {
                path,
                revision,
                length,
            } => {
                if self.stages.len() >= 32 {
                    return Err(Fault::new(
                        "FILE_BUSY",
                        "Too many file uploads. Retry shortly.",
                    ));
                }
                let token = uuid::Uuid::new_v4().to_string();
                self.stages.insert(
                    token.clone(),
                    staging::Staged::new(&dir, owner, workspace, path, revision.clone(), *length)?,
                );
                Ok(json!({"token":token}))
            }
            FileRequest::WriteChunk {
                token,
                offset,
                bytes,
            } => {
                self.stage(owner, workspace, token)?.write(*offset, bytes)?;
                Ok(json!({}))
            }
            FileRequest::CommitWrite { token } => {
                self.stage(owner, workspace, token)?;
                let stage = self.stages.remove(token).ok_or_else(missing)?;
                Ok(json!({"revision":stage.commit(&dir, &mut self.revisions)?}))
            }
            FileRequest::CancelWrite { .. } => unreachable!(),
            FileRequest::CreateDirectory { path } => {
                dir.create_dir(io::relative(path, false)?)
                    .checked("FILE_CREATE", "Cannot create the directory.")?;
                Ok(json!({}))
            }
            FileRequest::Remove { path } => {
                let path = io::relative(path, false)?;
                let meta = dir
                    .symlink_metadata(&path)
                    .checked("FILE_REMOVE", "Cannot inspect this entry.")?;
                if meta.is_dir() {
                    dir.remove_dir(path)
                } else {
                    dir.remove_file(path)
                }
                .checked(
                    "FILE_REMOVE",
                    "Cannot remove this entry. Directories must be empty.",
                )?;
                Ok(json!({}))
            }
            FileRequest::Rename { path, destination } => {
                let path = io::relative(path, false)?;
                let destination = io::relative(destination, false)?;
                if dir.symlink_metadata(&destination).is_ok() {
                    return Err(staging::conflict());
                }
                let source_parent = dir
                    .open_dir(
                        path.parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or(std::path::Path::new(".")),
                    )
                    .checked("FILE_RENAME", "Cannot open the source directory.")?;
                let target_parent = dir
                    .open_dir(
                        destination
                            .parent()
                            .filter(|p| !p.as_os_str().is_empty())
                            .unwrap_or(std::path::Path::new(".")),
                    )
                    .checked("FILE_RENAME", "Cannot open the destination directory.")?;
                let source = path.file_name().ok_or_else(missing)?;
                let target = destination.file_name().ok_or_else(missing)?;
                rustix::fs::renameat_with(
                    &source_parent,
                    source,
                    &target_parent,
                    target,
                    rustix::fs::RenameFlags::NOREPLACE,
                )
                .checked(
                    "FILE_RENAME",
                    "Cannot rename this entry without replacing another file.",
                )?;
                Ok(json!({}))
            }
        }
    }
    fn prune_expired_stages(&mut self) {
        let now = Instant::now();
        self.stages.retain(|_, stage| stage.expires > now);
    }

    fn stage(&mut self, owner: &str, workspace: &str, token: &str) -> Result<&mut staging::Staged> {
        self.stages
            .get_mut(token)
            .filter(|s| s.owner == owner && s.workspace == workspace)
            .ok_or_else(missing)
    }
}
fn workspace_directory(workspace: &str, expected_root: Option<&RootIdentity>) -> Result<Dir> {
    if !std::path::Path::new(workspace).is_absolute() {
        return Err(Fault::new(
            "FILE_PATH",
            "Workspace must be an absolute remote directory.",
        ));
    }
    let dir = Dir::open_ambient_dir(workspace, cap_std::ambient_authority())
        .checked("FILE_PATH", "Cannot open this workspace.")?;
    let actual_root =
        directory_identity(&dir).checked("FILE_PATH", "Cannot identify this workspace.")?;
    if expected_root.is_some_and(|expected| expected != &actual_root) {
        return Err(Fault::new(
            "FILE_ROOT_CHANGED",
            "Workspace directory changed. Select the workspace again.",
        ));
    }
    Ok(dir)
}

pub(crate) fn read_text(
    workspace: &str,
    expected_root: &RootIdentity,
    path: &str,
) -> Result<TextFile> {
    let dir = workspace_directory(workspace, Some(expected_root))?;
    let mut file = io::open(&dir, &io::relative(path, false)?)?;
    let before = io::stamp(&file)?;
    let snapshot = io::scan(&mut file, before, 0, MAX_TEXT_FILE)?;
    let text = String::from_utf8(snapshot.bytes)
        .checked("FILE_TEXT_UTF8", "The editor supports UTF-8 text files.")?;
    if text.contains('\0') {
        return Err(Fault::new(
            "FILE_TEXT_BINARY",
            "Binary files cannot be opened in the text editor.",
        ));
    }
    Ok(TextFile {
        path: path.into(),
        text,
        revision: snapshot.revision,
    })
}

fn missing() -> Fault {
    Fault::new(
        "FILE_UPLOAD_EXPIRED",
        "File upload expired or belongs to another workspace.",
    )
}
fn encode(value: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(value).checked("FILE_RESPONSE", "Cannot encode the file response.")
}

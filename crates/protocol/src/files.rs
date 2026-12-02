use serde::{Deserialize, Serialize};

pub const WORKSPACE_FILES_CAPABILITY: &str = "workspace-files-v1";
pub const WORKSPACE_SEARCH_CAPABILITY: &str = "workspace-search-v1";
pub const WORKSPACE_GIT_CAPABILITY: &str = "workspace-git-v1";
pub const WORKSPACE_GIT_WORKTREE_CAPABILITY: &str = "workspace-git-worktree-v1";
pub const WORKSPACE_REMOVE_RECURSIVE_CAPABILITY: &str = "workspace-remove-recursive-v1";
pub const WORKSPACE_TAIL_CAPABILITY: &str = "workspace-tail-v1";
pub const WORKSPACE_TEXT_STREAM_CAPABILITY: &str = "workspace-text-stream-v1";
pub const TEXT_STREAM_BUSY: &str = "FILE_TEXT_BUSY";
pub const FILE_CHUNK: usize = 128 * 1024;
pub const MAX_TEXT_FILE: usize = 4 * 1024 * 1024;
// JSON may use six bytes per UTF-8 byte for escaped control characters.
pub const TEXT_STREAM_CHUNK: usize = 256 * 1024;

/// Manual workspace operations never enter the native AI execution gateway.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum FileRequest {
    List {
        path: String,
    },
    Read {
        path: String,
        offset: u64,
        revision: Option<String>,
    },
    ReadTail {
        path: String,
        max_bytes: u64,
        end_offset: Option<u64>,
    },
    BeginWrite {
        path: String,
        revision: Option<String>,
        length: u64,
    },
    WriteChunk {
        token: String,
        offset: u64,
        bytes: Vec<u8>,
    },
    CommitWrite {
        token: String,
    },
    CancelWrite {
        token: String,
    },
    CreateDirectory {
        path: String,
    },
    Rename {
        path: String,
        destination: String,
    },
    Remove {
        path: String,
    },
    FindFiles {
        query: String,
        glob: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    },
    SearchText {
        query: String,
        glob: Option<String>,
        case_sensitive: bool,
        max_matches: Option<u32>,
        cursor: Option<String>,
    },
    GitStatus,
    GitDiff {
        path: Option<String>,
        staged: bool,
        context_lines: Option<u32>,
        cursor: Option<u64>,
    },
    GitWorktreeAdd {
        parent: String,
        name: String,
    },
    RemoveTree {
        path: String,
        expected_revision: Option<String>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectoryEntry {
    pub name: String,
    pub path: String,
    pub directory: bool,
    pub symlink: bool,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DirectoryPage {
    pub entries: Vec<DirectoryEntry>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileChunk {
    pub bytes: Vec<u8>,
    pub revision: String,
    pub length: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileTailChunk {
    pub path: String,
    pub text: String,
    pub start_offset: u64,
    pub end_offset: u64,
    pub total_bytes: u64,
    pub truncated_head: bool,
    pub revision: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextFile {
    pub path: String,
    pub text: String,
    pub revision: String,
}

/// First result frame of WorkspaceText, followed by UTF-8 strings and a null
/// terminator before the relay closes. The revision is the SHA-256 of the text.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextReadHeader {
    pub revision: String,
    pub length: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FileSearchPage {
    pub paths: Vec<String>,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextSearchPage {
    pub matches: Vec<TextMatch>,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TextMatch {
    pub path: String,
    pub line: u32,
    pub column: u32,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitStatusReport {
    pub available: bool,
    pub branch: Option<String>,
    pub entries: Vec<GitStatusEntry>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitStatusEntry {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitDiffPage {
    pub diff: String,
    pub next_cursor: Option<u64>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitWorktreeResult {
    pub path: String,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub head_commit: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoveTreeResult {
    pub removed: u64,
}

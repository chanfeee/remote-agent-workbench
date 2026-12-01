mod policy;

use super::unavailable;
use crate::{Checked, Result};
use policy::{LEGACY_STATE, STATE, native_session, permits};
use remote_codex_protocol::{Fault, codec};
use rustix::fs::{CWD, Mode, OFlags, ResolveFlags, open, openat2};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs::{File, Metadata},
    io::{BufRead, BufReader, Read},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};
use tokio::io;

const TOOL: &str = "read_workspace_file";
const MAX_LINES: u32 = 200;
const MAX_TEXT: usize = 32 * 1024;
const MAX_SCAN: usize = 8 * 1024 * 1024;

pub(super) fn open_root(root: &Path) -> Result<File> {
    let relative = root.strip_prefix("/").map_err(|_| unavailable())?;
    let fd = openat2(
        CWD,
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .checked(
        "WORKSPACE_READ_UNAVAILABLE",
        "Safe workspace directory opening is unavailable",
    )?;
    openat2(
        fd,
        relative,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    )
    .map(File::from)
    .checked(
        "WORKSPACE_READ_UNAVAILABLE",
        "Cannot open the bound workspace directory",
    )
}

pub(super) fn root_identity(root: &File) -> Result<(u64, u64)> {
    let metadata = root.metadata().checked(
        "WORKSPACE_READ_UNAVAILABLE",
        "Cannot identify the bound workspace directory",
    )?;
    Ok((metadata.dev(), metadata.ino()))
}

struct Workspace<'a> {
    path: &'a Path,
    identity: (u64, u64),
    session: Option<String>,
}

impl Workspace<'_> {
    fn directory(&self) -> Result<File> {
        let dir = open_root(self.path)?;
        if root_identity(&dir)? != self.identity {
            return Err(Fault::new(
                "WORKSPACE_READ_ROOT_CHANGED",
                "The bound workspace directory changed",
            ));
        }
        Ok(dir)
    }

    fn read(&mut self, meta: &Value, arguments: Arguments) -> Result<Page> {
        let relative = arguments.path()?;
        let page_bounds = arguments.bounds()?;
        let session = native_session(meta).ok_or_else(unavailable)?;
        if self
            .session
            .as_deref()
            .is_some_and(|expected| expected != session)
            || !permits(meta, self.path)
        {
            return Err(unavailable());
        }
        self.session.get_or_insert_with(|| session.to_owned());
        let dir = self.directory()?;
        let target = open_target(&dir, relative)?;
        let before = file_stamp(&target)?;
        let file = open(
            format!("/proc/self/fd/{}", target.as_raw_fd()),
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .checked(
            "WORKSPACE_READ_PATH",
            "Cannot read this regular workspace file",
        )?;
        let page = read_page(&file, page_bounds)?;
        let after = file_stamp(&file)?;
        // Check the named file and root again so replacement cannot return a stale page.
        let named = open_target(&self.directory()?, relative)?;
        if before != after || before != file_stamp(&named)? {
            return Err(Fault::new(
                "WORKSPACE_READ_CHANGED",
                "The workspace file changed during the read",
            ));
        }
        Ok(page)
    }
}

fn open_target(dir: &File, relative: &Path) -> Result<File> {
    openat2(
        dir,
        relative,
        OFlags::PATH | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )
    .map(File::from)
    .checked(
        "WORKSPACE_READ_PATH",
        "Cannot open this regular workspace file",
    )
}

#[derive(PartialEq, Eq)]
struct Stamp(u64, u64, u64, i64, i64, i64, i64);

fn file_stamp(file: &File) -> Result<Stamp> {
    let m: Metadata = file
        .metadata()
        .checked("WORKSPACE_READ_PATH", "Cannot inspect this workspace file")?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(Fault::new(
            "WORKSPACE_READ_PATH",
            "The file must be regular and have a single hard link",
        ));
    }
    Ok(Stamp(
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    path: String,
    start_line: Option<u32>,
    end_line: Option<u32>,
}

impl Arguments {
    fn path(&self) -> Result<&Path> {
        if self.path.len() > 4096
            || self.path.chars().any(|c| c.is_control() || c == '\\')
            || self
                .path
                .split('/')
                .any(|component| matches!(component, "" | "." | ".."))
        {
            return Err(Fault::new(
                "WORKSPACE_READ_PATH",
                "Use a relative file path inside the bound workspace",
            ));
        }
        Ok(Path::new(&self.path))
    }

    fn bounds(&self) -> Result<(u32, u32)> {
        let start = self.start_line.unwrap_or(1);
        let end = self
            .end_line
            .unwrap_or_else(|| start.saturating_add(MAX_LINES - 1));
        if start == 0 || end < start || end - start >= MAX_LINES {
            return Err(Fault::new(
                "WORKSPACE_READ_RANGE",
                "Choose an ascending inclusive range of 1 to 200 lines",
            ));
        }
        Ok((start, end))
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Page {
    text: String,
    start_line: u32,
    end_line: Option<u32>,
    next_line: Option<u32>,
}

fn read_page(file: impl Read, (start, end): (u32, u32)) -> Result<Page> {
    let read_error = || Fault::new("WORKSPACE_READ_IO", "Cannot read this workspace file");
    let mut reader = BufReader::new(file.take((MAX_SCAN + 1) as u64));
    let mut page = Page {
        text: String::new(),
        start_line: start,
        end_line: None,
        next_line: None,
    };
    let mut line = Vec::new();
    let mut consumed = 0;
    for index in 1..=end {
        line.clear();
        let size = (&mut reader)
            .take((MAX_TEXT + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| read_error())?;
        if size == 0 {
            break;
        }
        consumed += size;
        if consumed > MAX_SCAN || size > MAX_TEXT {
            return Err(too_large());
        }
        let raw = std::str::from_utf8(&line).map_err(|_| invalid_text())?;
        let (text, ending) = match raw.strip_suffix('\n') {
            Some(text) => (text.strip_suffix('\r').unwrap_or(text), "\n"),
            None => (raw, ""),
        };
        if text.chars().any(|c| c.is_control() && c != '\t') {
            return Err(invalid_text());
        }
        if index >= start {
            if page.text.len() + text.len() + ending.len() > MAX_TEXT {
                return Err(too_large());
            }
            page.text.push_str(text);
            page.text.push_str(ending);
            page.end_line = Some(index);
        }
    }
    if page.end_line == Some(end) && !reader.fill_buf().map_err(|_| read_error())?.is_empty() {
        if consumed == MAX_SCAN {
            return Err(too_large());
        }
        page.next_line = end.checked_add(1);
    }
    Ok(page)
}

fn invalid_text() -> Fault {
    Fault::new(
        "WORKSPACE_READ_TEXT",
        "The requested file prefix is not UTF-8 text",
    )
}

fn too_large() -> Fault {
    Fault::new(
        "WORKSPACE_READ_LIMIT",
        "The requested range exceeds the workspace read byte limit",
    )
}

pub(super) async fn run(root: &Path, identity: (u64, u64)) -> Result<()> {
    // Keep this process's stdio descriptors private from sibling processes.
    nix::sys::prctl::set_dumpable(false).checked(
        "WORKSPACE_READ_UNAVAILABLE",
        "Cannot protect the workspace reader transport",
    )?;
    let mut workspace = Workspace {
        path: root,
        identity,
        session: None,
    };
    workspace.directory()?;
    let mut input = codec::Reader::with_limit(io::BufReader::new(io::stdin()), 128 * 1024);
    let mut output = io::stdout();
    let mut initialized = false;
    while let Some(request) = input.next::<Value>().await.checked(
        "WORKSPACE_READ_TRANSPORT",
        "Invalid workspace reader MCP frame",
    )? {
        if request["jsonrpc"] != "2.0" || request.get("id").is_none() {
            continue;
        }
        let id = &request["id"];
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") if !initialized => {
                initialized = true;
                json!({
                    "protocolVersion":"2025-06-18",
                    "serverInfo":{"name":"RAW workspace reader","version":env!("CARGO_PKG_VERSION")},
                    "capabilities":{"tools":{},"experimental":{(STATE):{},(LEGACY_STATE):{}}}
                })
            }
            Some("ping") if initialized => json!({}),
            Some("tools/list") if initialized => tools(),
            Some("tools/call") if initialized && params["name"] == TOOL => {
                tool_result(&mut workspace, params)
            }
            _ => {
                codec::write(
                    &mut output,
                    &json!({"jsonrpc":"2.0","id":id,"error":{
                        "code":-32601,"message":"Unsupported workspace reader MCP request"
                    }}),
                )
                .await
                .checked(
                    "WORKSPACE_READ_TRANSPORT",
                    "Cannot reply to the workspace reader client",
                )?;
                continue;
            }
        };
        codec::write(
            &mut output,
            &json!({"jsonrpc":"2.0","id":id,"result":result}),
        )
        .await
        .checked(
            "WORKSPACE_READ_TRANSPORT",
            "Cannot reply to the workspace reader client",
        )?;
    }
    Ok(())
}

fn tools() -> Value {
    json!({"tools":[{
        "name":TOOL,
        "description":"Prefer this tool for a known UTF-8 path in the bound remote workspace. Use search to locate unknown paths and editing tools to write files. Pass a relative path and an optional inclusive 1-based line range. Defaults to the first 200 lines or up to 200 lines from the selected start. The result gives the actual ending line and next line when more text is available.",
        "annotations":{"readOnlyHint":true,"destructiveHint":false,"openWorldHint":false},
        "inputSchema":{"type":"object","additionalProperties":false,
            "required":["path"],
            "properties":{"path":{"type":"string"},"start_line":{"type":"integer","minimum":1},
                "end_line":{"type":"integer","minimum":1}}}
    }]})
}

fn tool_result(workspace: &mut Workspace<'_>, params: &Value) -> Value {
    // Mcp input arguments contain only the requested path and range. The
    // native app-server places its captured authority in the outer MCP metadata.
    let page = Arguments::deserialize(&params["arguments"])
        .map_err(|_| {
            Fault::new(
                "WORKSPACE_READ_ARGUMENTS",
                "Provide a relative path and optional inclusive line numbers",
            )
        })
        .and_then(|arguments| workspace.read(&params["_meta"], arguments));
    match page {
        Ok(page) => json!({
            "content":[{"type":"text","text": format!(
                "Start line: {}. End line: {}. Next line: {}.\n{}",
                page.start_line,
                page.end_line.map_or_else(|| "none".into(), |line| line.to_string()),
                page.next_line.map_or_else(|| "none".into(), |line| line.to_string()),
                page.text
            )}],
            "structuredContent":{"start_line":page.start_line,"end_line":page.end_line,"next_line":page.next_line},
            "isError":false
        }),
        Err(error) => json!({"content":[{"type":"text","text":error.message}],"isError":true}),
    }
}

#[cfg(test)]
mod tests;

//! Read the last native usage report without maintaining a second history.
use remote_codex_core::status::TokenUsage;
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

const CHUNK: usize = 64 * 1024;
const MAX_RECORD: usize = 1024 * 1024;
const MAX_SCAN_BYTES: usize = 2 * 1024 * 1024;
const SCAN_TIME: Duration = Duration::from_millis(200);
static WORKERS: Semaphore = Semaphore::const_new(2);

#[derive(Debug)]
enum Scan {
    Hit(TokenUsage),
    Absent,
    Budget,
    Changed,
    Error,
}

struct Budget {
    deadline: Instant,
    cancelled: Arc<AtomicBool>,
}

impl Budget {
    fn exhausted(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub(crate) async fn read(home: &Path, thread: &str, path: Option<&str>) -> Option<TokenUsage> {
    match run(home, thread, Path::new(path?)).await {
        Scan::Hit(usage) => Some(usage),
        _ => None,
    }
}

async fn run(home: &Path, thread: &str, path: &Path) -> Scan {
    let deadline = Instant::now() + SCAN_TIME;
    let cancelled = Arc::new(AtomicBool::new(false));
    let _cancel_on_drop = CancelOnDrop(cancelled.clone());
    let joined = tokio::time::timeout_at(deadline.into(), async {
        let permit = WORKERS
            .acquire()
            .await
            .expect("usage semaphore remains open");
        let (home, thread, path) = (home.to_owned(), thread.to_owned(), path.to_owned());
        tokio::task::spawn_blocking(move || {
            // The timed-out async caller can leave while this worker is still in a disk read.
            let _permit = permit;
            let budget = Budget {
                deadline,
                cancelled,
            };
            scan(&home, &thread, &path, &budget)
        })
        .await
    })
    .await;
    match joined {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => Scan::Error,
        Err(_) => Scan::Budget,
    }
}

fn scan(home: &Path, thread: &str, path: &Path, budget: &Budget) -> Scan {
    if budget.exhausted() {
        return Scan::Budget;
    }
    match read_checked(home, thread, path, budget) {
        Ok(outcome) => outcome,
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => Scan::Absent,
            io::ErrorKind::UnexpectedEof => Scan::Changed,
            _ => Scan::Error,
        },
    }
}

fn read_checked(home: &Path, thread: &str, path: &Path, budget: &Budget) -> io::Result<Scan> {
    let home = fs::canonicalize(home)?;
    let path = fs::canonicalize(path)?;
    if !["sessions", "archived_sessions"]
        .iter()
        .any(|root| path.starts_with(home.join(root)))
        || !fs::metadata(&path)?.is_file()
    {
        return Ok(Scan::Absent);
    }
    if budget.exhausted() {
        return Ok(Scan::Budget);
    }
    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok(Scan::Changed);
    }
    let extent = metadata.len();
    let mut chunk = vec![0; CHUNK];
    let mut first = Vec::new();
    let header_limit = extent.min(MAX_RECORD as u64) as usize;
    let header_end = loop {
        if budget.exhausted() {
            return Ok(Scan::Budget);
        }
        let length = (header_limit - first.len()).min(CHUNK);
        if length == 0 {
            return Ok(if extent >= MAX_RECORD as u64 {
                Scan::Budget
            } else {
                Scan::Absent
            });
        }
        file.read_exact(&mut chunk[..length])?;
        if let Some(end) = chunk[..length].iter().position(|&byte| byte == b'\n') {
            first.extend_from_slice(&chunk[..end]);
            break (first.len() + 1) as u64;
        }
        first.extend_from_slice(&chunk[..length]);
    };
    let Ok(id) = rollout_session_id(&first) else {
        return Ok(Scan::Error);
    };
    if id.as_deref() != Some(thread) {
        return Ok(Scan::Changed);
    }

    // The captured extent excludes concurrent appends. Only newline-terminated
    // records with a known starting boundary are eligible.
    let start = header_end.max(extent.saturating_sub(MAX_SCAN_BYTES as u64));
    let mut position = extent;
    let mut record = Vec::new();
    let mut complete = false;
    let mut oversized = false;
    while position > start {
        if budget.exhausted() {
            return Ok(Scan::Budget);
        }
        let length = (position - start).min(CHUNK as u64) as usize;
        position -= length as u64;
        file.seek(SeekFrom::Start(position))?;
        file.read_exact(&mut chunk[..length])?;
        for &byte in chunk[..length].iter().rev() {
            if byte == b'\n' {
                if complete
                    && !oversized
                    && let Some(usage) = reversed_report(&mut record)
                {
                    return Ok(if budget.exhausted() {
                        Scan::Budget
                    } else {
                        Scan::Hit(usage)
                    });
                }
                record.clear();
                oversized = false;
                complete = true;
            } else if complete && !oversized {
                if record.len() == MAX_RECORD {
                    record.clear();
                    oversized = true;
                } else {
                    record.push(byte);
                }
            }
        }
    }
    if budget.exhausted() || start > header_end {
        return Ok(Scan::Budget);
    }
    if complete
        && !oversized
        && let Some(usage) = reversed_report(&mut record)
    {
        return Ok(Scan::Hit(usage));
    }
    Ok(Scan::Absent)
}

pub fn rollout_session_id(line: &[u8]) -> Result<Option<String>, serde_json::Error> {
    let metadata: Value = serde_json::from_slice(line)?;
    Ok((metadata["type"] == "session_meta")
        .then(|| metadata["payload"]["id"].as_str().map(str::to_owned))
        .flatten())
}

fn reversed_report(bytes: &mut [u8]) -> Option<TokenUsage> {
    bytes.reverse();
    const TOKEN_COUNT: &[u8] = b"\"token_count\"";
    if !bytes
        .windows(TOKEN_COUNT.len())
        .any(|word| word == TOKEN_COUNT)
    {
        return None;
    }
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value["type"] != "event_msg" || value["payload"]["type"] != "token_count" {
        return None;
    }
    let info = &value["payload"]["info"];
    crate::status::tokens(
        &info["last_token_usage"],
        &info["total_token_usage"],
        &info["model_context_window"],
    )
}

#[cfg(test)]
mod tests;

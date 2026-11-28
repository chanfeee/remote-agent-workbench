use super::{
    search_glob::wildcard,
    search_paths::{self, Candidates},
};
use crate::{Checked, Result};
use cap_std::fs::{Dir, File};
use remote_codex_protocol::{Fault, FileSearchPage, TextMatch, TextSearchPage};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::Path,
    time::{Duration, Instant},
};

const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_PAGE: u32 = 200;
const PAGE_BYTES: usize = 1024 * 1024;
const MAX_QUERY: usize = 512;
const MAX_PATH: usize = 4096;

#[derive(Default, Serialize, Deserialize)]
struct Position {
    path: String,
    line: u32,
    column: u32,
}

pub(super) struct Search<'a> {
    root: &'a Dir,
    candidates: Candidates,
    glob: Option<&'a str>,
    limit: usize,
    start: Position,
    deadline: Instant,
}

impl<'a> Search<'a> {
    pub(super) fn new(
        root: &'a Dir,
        workspace: &str,
        glob: Option<&'a str>,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(2);
        let workspace = std::fs::canonicalize(workspace)
            .checked("FILE_SEARCH", "Cannot resolve the workspace.")?;
        let candidates =
            search_paths::ripgrep(&workspace, Instant::now() + Duration::from_millis(800))
                .checked("FILE_SEARCH", "Cannot list workspace files.")?;
        Self::build(root, candidates, glob, limit, cursor, deadline)
    }

    pub(super) fn build(
        root: &'a Dir,
        candidates: Option<Candidates>,
        glob: Option<&'a str>,
        limit: Option<u32>,
        cursor: Option<&str>,
        deadline: Instant,
    ) -> Result<Self> {
        if glob.is_some_and(|glob| glob.len() > MAX_QUERY)
            || cursor.is_some_and(|cursor| cursor.len() > MAX_PATH * 2 + 64)
        {
            return Err(Fault::new(
                "FILE_SEARCH",
                "Search glob or cursor is too long.",
            ));
        }
        let start = cursor
            .map(serde_json::from_str)
            .transpose()
            .checked("FILE_SEARCH", "Invalid search cursor.")?
            .unwrap_or_default();
        let mut candidates = match candidates {
            Some(paths) => paths,
            None => search_paths::fallback(root, deadline)
                .checked("FILE_SEARCH", "Cannot list workspace files.")?,
        };
        candidates.paths.retain(|path| path.len() <= MAX_PATH);
        candidates.paths.sort_unstable();
        Ok(Self {
            root,
            candidates,
            glob,
            limit: limit.unwrap_or(MAX_PAGE).clamp(1, MAX_PAGE) as usize,
            start,
            deadline,
        })
    }

    pub(super) fn find(&self, query: &str) -> Result<FileSearchPage> {
        check_query(query)?;
        let query = query.to_lowercase();
        let mut paths = Vec::new();
        let mut bytes = 0;
        let mut next = None;
        for path in self.paths() {
            if Instant::now() >= self.deadline {
                next = Some(self.timeout_cursor(path, 0, 0)?);
                break;
            }
            if self.matches_glob(path)
                && path.to_lowercase().contains(&query)
                && regular_candidate(self.root, path)?.is_some()
            {
                bytes += encoded_size(path)?;
                if paths.len() == self.limit || bytes > PAGE_BYTES {
                    next = Some(cursor(path, 0, 0)?);
                    break;
                }
                paths.push(path.clone());
            }
        }
        if next.is_none() && paths.is_empty() && Instant::now() >= self.deadline {
            return Err(timeout());
        }
        Ok(FileSearchPage {
            truncated: self.candidates.truncated
                || next.is_some()
                || Instant::now() >= self.deadline,
            paths,
            next_cursor: next,
        })
    }

    pub(super) fn text(&self, query: &str, case_sensitive: bool) -> Result<TextSearchPage> {
        check_query(query)?;
        let needle = if case_sensitive {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        let mut matches = Vec::new();
        let mut bytes = 0;
        let mut next = None;
        if needle.is_empty() {
            return Ok(TextSearchPage {
                matches,
                next_cursor: None,
                truncated: false,
            });
        }
        'files: for path in self.paths() {
            let first_line = if path == &self.start.path {
                self.start.line.max(1)
            } else {
                1
            };
            if Instant::now() >= self.deadline {
                next = Some(self.timeout_cursor(
                    path,
                    first_line,
                    self.start_column(path, first_line),
                )?);
                break;
            }
            if !self.matches_glob(path) {
                continue;
            }
            let Some(text) = read_text(self.root, path)? else {
                continue;
            };
            for (index, line) in text.lines().enumerate().skip((first_line - 1) as usize) {
                let number = index as u32 + 1;
                let start_column = self.start_column(path, number);
                if Instant::now() >= self.deadline {
                    next = Some(self.timeout_cursor(path, number, start_column)?);
                    break 'files;
                }
                let folded;
                let haystack = if case_sensitive {
                    line
                } else {
                    folded = line.to_lowercase();
                    &folded
                };
                let mut columns = line.chars().flat_map(|character| {
                    let width = if case_sensitive {
                        character.len_utf8()
                    } else {
                        character.to_lowercase().map(char::len_utf8).sum()
                    };
                    std::iter::once(1).chain(std::iter::repeat_n(0, width - 1))
                });
                let mut previous = 0;
                let mut column = 0;
                for (offset, _) in haystack.match_indices(&needle) {
                    column += columns.by_ref().take(offset + 1 - previous).sum::<u32>();
                    previous = offset + 1;
                    if column < start_column {
                        continue;
                    }
                    if Instant::now() >= self.deadline {
                        next = Some(self.timeout_cursor(path, number, column)?);
                        break 'files;
                    }
                    let result = TextMatch {
                        path: path.clone(),
                        line: number,
                        column,
                        text: line.chars().take(512).collect(),
                    };
                    bytes += encoded_size(&result)?;
                    if matches.len() == self.limit || bytes > PAGE_BYTES {
                        next = Some(cursor(path, number, column)?);
                        break 'files;
                    }
                    matches.push(result);
                    if Instant::now() >= self.deadline {
                        next = Some(self.timeout_cursor(path, number, column + 1)?);
                        break 'files;
                    }
                }
            }
        }
        if next.is_none() && matches.is_empty() && Instant::now() >= self.deadline {
            return Err(timeout());
        }
        Ok(TextSearchPage {
            truncated: self.candidates.truncated
                || next.is_some()
                || Instant::now() >= self.deadline,
            matches,
            next_cursor: next,
        })
    }

    fn paths(&self) -> impl Iterator<Item = &String> {
        let index = self
            .candidates
            .paths
            .partition_point(|path| path < &self.start.path);
        self.candidates.paths[index..].iter()
    }

    fn matches_glob(&self, path: &str) -> bool {
        self.glob.is_none_or(|glob| {
            let path = if glob.contains('/') {
                path
            } else {
                search_paths::basename(path)
            };
            wildcard(glob, path)
        })
    }

    fn start_column(&self, path: &str, line: u32) -> u32 {
        if path == self.start.path && line == self.start.line {
            self.start.column
        } else {
            0
        }
    }

    fn timeout_cursor(&self, path: &str, line: u32, column: u32) -> Result<String> {
        if (path, line, column) <= (self.start.path.as_str(), self.start.line, self.start.column) {
            return Err(timeout());
        }
        cursor(path, line, column)
    }
}

fn timeout() -> Fault {
    Fault::new(
        "FILE_SEARCH_TIMEOUT",
        "Workspace search timed out before making progress; retry or narrow the query.",
    )
}

fn encoded_size(value: &impl Serialize) -> Result<usize> {
    Ok(serde_json::to_vec(value)
        .checked("FILE_SEARCH", "Cannot encode search result.")?
        .len()
        + 1)
}

fn check_query(query: &str) -> Result<()> {
    if query.len() > MAX_QUERY {
        return Err(Fault::new("FILE_SEARCH", "Search query is too long."));
    }
    Ok(())
}

fn cursor(path: &str, line: u32, column: u32) -> Result<String> {
    serde_json::to_string(&Position {
        path: path.into(),
        line,
        column,
    })
    .checked("FILE_SEARCH", "Cannot encode search cursor.")
}

fn regular_candidate(root: &Dir, path: &str) -> Result<Option<(File, u64)>> {
    let Some(file) =
        search_paths::optional_entry(search_paths::open_candidate(root, Path::new(path)))
            .checked("FILE_SEARCH", "Cannot open a workspace search result.")?
            .flatten()
    else {
        return Ok(None);
    };
    let Some(metadata) = search_paths::optional_entry(file.metadata())
        .checked("FILE_SEARCH", "Cannot inspect a workspace search result.")?
    else {
        return Ok(None);
    };
    Ok(metadata.is_file().then(|| (file, metadata.len())))
}

fn read_text(root: &Dir, path: &str) -> Result<Option<String>> {
    let Some((file, size)) = regular_candidate(root, path)? else {
        return Ok(None);
    };
    if size > MAX_FILE {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    let read = search_paths::optional_entry(file.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .checked("FILE_SEARCH", "Cannot read a workspace search result.")?;
    if read.is_none() || bytes.len() as u64 > MAX_FILE || bytes.contains(&0) {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

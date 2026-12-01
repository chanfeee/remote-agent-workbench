use crate::{ClientError, Result, local::codex_home};
use serde::Serialize;
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
};

#[derive(Serialize)]
pub struct CustomPrompt {
    pub name: String,
    pub description: String,
    pub hint: String,
    pub body: String,
}

impl super::Client {
    pub async fn custom_prompts(&self) -> Result<Vec<CustomPrompt>> {
        let home = codex_home()?;
        tokio::task::spawn_blocking(move || prompts(&home))
            .await
            .map_err(|_| ClientError::RemoteResponse)?
    }
}

fn prompts(home: &Path) -> Result<Vec<CustomPrompt>> {
    let folder = home.join("prompts");
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let mut list = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("md") || !entry.file_type()?.is_file()
        {
            continue;
        }
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            continue;
        }
        let mut body = String::new();
        fs::File::open(&path)?
            .take(1024 * 1024 + 1)
            .read_to_string(&mut body)?;
        if body.len() > 1024 * 1024 {
            return Err(ClientError::Argument("A custom prompt exceeds 1 MiB."));
        }
        list.push(parse(name, &body));
    }
    list.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(list)
}

fn parse(name: &str, body: &str) -> CustomPrompt {
    let mut prompt = CustomPrompt {
        name: name.into(),
        description: String::new(),
        hint: String::new(),
        body: body.into(),
    };
    let mut lines = body.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return prompt;
    };
    if first.trim_end() != "---" {
        return prompt;
    }
    let mut position = first.len();
    let mut description = String::new();
    let mut hint = String::new();
    for line in lines {
        position += line.len();
        if line.trim_end() == "---" {
            prompt.body = body[position..].to_owned();
            prompt.description = description;
            prompt.hint = hint;
            break;
        }
        if let Some((key, value)) = line.trim_end().split_once(':') {
            let raw = value.trim();
            let value = raw
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .or_else(|| raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
                .unwrap_or(raw);
            match key {
                "description" => description = value.into(),
                "argument-hint" => hint = value.into(),
                _ => {}
            }
        }
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prompt_catalog_preserves_body_and_handles_crlf_and_missing_folder() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(prompts(dir.path())?.is_empty());
        let folder = dir.path().join("prompts");
        fs::create_dir(&folder)?;
        fs::write(
            folder.join("explain.md"),
            "---\r\ndescription: 'Explain files'\r\nargument-hint: FILE=path\r\n---\r\nExplain $FILE.\r\n",
        )?;
        fs::write(folder.join("ignore.txt"), "not a prompt")?;
        let list = prompts(dir.path())?;
        assert_eq!(list.len(), 1);
        assert_eq!(
            (
                &*list[0].name,
                &*list[0].description,
                &*list[0].hint,
                &*list[0].body
            ),
            (
                "explain",
                "Explain files",
                "FILE=path",
                "Explain $FILE.\r\n"
            )
        );
        Ok(())
    }
}

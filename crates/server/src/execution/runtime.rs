use crate::Result;
use remote_codex_protocol::{ExecutionRuntime, Fault};
use std::path::{Path, PathBuf};

pub(super) async fn resolve(
    root: &Path,
    runtime: &ExecutionRuntime,
    configured_path: Option<&str>,
) -> Result<PathBuf> {
    match (runtime, configured_path) {
        (ExecutionRuntime::Installed { path }, Some(configured)) if path == configured => {
            let path = Path::new(path);
            let metadata = tokio::fs::metadata(path).await.map_err(|_| unavailable())?;
            use std::os::unix::fs::PermissionsExt;
            if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                return Err(unavailable());
            }
            Ok(path.to_owned())
        }
        (
            ExecutionRuntime::Managed {
                version,
                platform,
                archive_sha256,
            },
            None,
        ) => managed(root, version, platform, archive_sha256).await,
        _ => Err(Fault::new(
            "INVALID_RUNTIME",
            "execution runtime does not match the saved server configuration",
        )),
    }
}

fn unavailable() -> Fault {
    Fault::new(
        "RUNTIME_UNAVAILABLE",
        "configured remote Codex is missing or is not executable",
    )
}

async fn managed(
    root: &Path,
    version: &str,
    platform: &str,
    archive_sha256: &str,
) -> Result<PathBuf> {
    if platform != "linux-x86_64"
        || version.len() > 96
        || !version.starts_with(|c: char| c.is_ascii_digit())
        || !version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        || archive_sha256.len() != 64
        || !archive_sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Fault::new(
            "INVALID_RUNTIME",
            "invalid managed execution package reference",
        ));
    }
    let base = root
        .parent()
        .ok_or_else(|| Fault::new("INVALID_RUNTIME", "managed runtime root is unavailable"))?;
    let package = base
        .join("runtimes/codex")
        .join(format!("{version}-{platform}"));
    let program = package.join("bin/codex");
    let canonical = tokio::fs::canonicalize(&program).await.map_err(|_| {
        Fault::new(
            "RUNTIME_UNAVAILABLE",
            "selected execution package is missing; reconnect to prepare it",
        )
    })?;
    let expected = tokio::fs::canonicalize(base)
        .await
        .map_err(|_| Fault::new("INVALID_RUNTIME", "managed runtime root is unavailable"))?
        .join("runtimes/codex")
        .join(format!("{version}-{platform}"))
        .join("bin/codex");
    let digest = tokio::fs::read_to_string(package.join(".archive-sha256"))
        .await
        .map_err(|_| {
            Fault::new(
                "INVALID_RUNTIME",
                "execution package has no verification record",
            )
        })?;
    if canonical != expected || digest.trim() != archive_sha256 {
        return Err(Fault::new(
            "INVALID_RUNTIME",
            "execution package path or verification record changed",
        ));
    }
    Ok(canonical)
}

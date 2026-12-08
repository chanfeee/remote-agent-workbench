use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};
#[path = "command_names.rs"]
mod command_names;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Leave headroom for WebView2 callbacks on the Windows UI thread.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
            Ok("msvc") => println!("cargo:rustc-link-arg-bin=remote-codex-desktop=/STACK:8388608"),
            Ok("gnu") => {
                println!("cargo:rustc-link-arg-bin=remote-codex-desktop=-Wl,--stack,8388608")
            }
            _ => {}
        }
    }
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
    let path = env::var_os("REMOTE_CODEX_SERVER_ARTIFACT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            root.join("../../../target/x86_64-unknown-linux-musl/release/remote-codex-server")
        });
    println!("cargo:rerun-if-env-changed=REMOTE_CODEX_SERVER_ARTIFACT");
    println!("cargo:rerun-if-changed={}", path.display());
    let bytes = fs::read(&path)?;
    let generated = format!(
        "const SERVICE: &[u8] = include_bytes!({:?});\nconst SERVICE_SHA: &str = \"{:x}\";\n",
        path.canonicalize()?,
        Sha256::digest(&bytes)
    );
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("bundled.rs"),
        generated,
    )?;
    // Tauri writes shared schemas before copying them into each build's OUT_DIR.
    let schema_dir = root.join("gen");
    fs::create_dir_all(&schema_dir)?;
    let schema_lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(schema_dir.join("build.lock"))?;
    schema_lock.lock()?;
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(command_names::COMMANDS));
    let attributes = if env::var_os("CARGO_FEATURE_E2E").is_some() {
        attributes.plugin(
            "desktop-fixtures",
            tauri_build::InlinedPlugin::new().commands(&["drop_file", "register_ssh"]),
        )
    } else {
        attributes
    };
    tauri_build::try_build(attributes)?;
    Ok(())
}

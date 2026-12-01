use remote_codex_core::desktop::{
    Interaction, PermissionAccess, PermissionNetwork, PermissionPath, PermissionPathKind,
};
use serde_json::Value;

pub(super) const METHOD: &str = "item/permissions/requestApproval";
const FILE_LIMIT: usize = 128;
const TEXT_LIMIT: usize = 1024;

pub(super) fn project(params: &Value) -> Interaction {
    let profile = &params["permissions"];
    let file = &profile["fileSystem"];
    let network = &profile["network"];
    let reason = display_text(&params["reason"]);
    let cwd = display_text(&params["cwd"]);
    let environment = display_text(&params["environmentId"]);
    let mut unrecognized = !profile.is_object()
        || (!params["reason"].is_null() && reason.is_none())
        || (!params["environmentId"].is_null() && environment.is_none())
        || extra_fields(profile, &["fileSystem", "network"])
        || (!file.is_null() && !file.is_object())
        || extra_fields(file, &["entries", "read", "write", "globScanMaxDepth"]);
    let mut filesystem = Vec::new();
    let mut filesystem_omitted = 0;
    for (key, access) in [
        ("entries", None),
        ("read", Some(PermissionAccess::Read)),
        ("write", Some(PermissionAccess::Write)),
    ] {
        let value = &file[key];
        let Some(rows) = value.as_array() else {
            unrecognized |= !value.is_null();
            continue;
        };
        let remaining = FILE_LIMIT - filesystem.len();
        filesystem_omitted += rows.len().saturating_sub(remaining);
        for row in rows.iter().take(remaining) {
            filesystem.push(match &access {
                Some(access) => PermissionPath {
                    access: access.clone(),
                    kind: PermissionPathKind::Path,
                    target: display_text(row),
                },
                None => path_entry(row, &mut unrecognized),
            });
        }
    }
    let depth = &file["globScanMaxDepth"];
    let glob_scan_max_depth = depth.as_u64().filter(|depth| *depth > 0);
    unrecognized |= !depth.is_null() && glob_scan_max_depth.is_none();
    let network_scope_unrecognized = extra_fields(network, &["enabled"]);
    let network = match network {
        Value::Null => PermissionNetwork::Absent,
        Value::Object(_) => match &network["enabled"] {
            Value::Bool(true) => PermissionNetwork::Enabled,
            Value::Bool(false) => PermissionNetwork::Disabled,
            Value::Null => PermissionNetwork::Unspecified,
            _ => PermissionNetwork::Unrecognized,
        },
        _ => PermissionNetwork::Unrecognized,
    };
    Interaction::Permissions {
        reason,
        cwd,
        environment,
        filesystem,
        filesystem_omitted,
        glob_scan_max_depth: glob_scan_max_depth.map(|value| value.to_string()),
        network,
        network_scope_unrecognized,
        unrecognized,
    }
}

fn path_entry(entry: &Value, unrecognized: &mut bool) -> PermissionPath {
    *unrecognized |= extra_fields(entry, &["access", "path"]);
    let access = match entry["access"].as_str() {
        Some("read") => PermissionAccess::Read,
        Some("write") => PermissionAccess::Write,
        Some("deny") => PermissionAccess::Deny,
        _ => PermissionAccess::Unrecognized,
    };
    let path = &entry["path"];
    let (kind, target) = match path["type"].as_str() {
        Some("path") => {
            *unrecognized |= extra_fields(path, &["type", "path"]);
            (PermissionPathKind::Path, display_text(&path["path"]))
        }
        Some("glob_pattern") => {
            *unrecognized |= extra_fields(path, &["type", "pattern"]);
            (PermissionPathKind::Glob, display_text(&path["pattern"]))
        }
        Some("special") => {
            *unrecognized |= extra_fields(path, &["type", "value"]);
            let value = &path["value"];
            (
                PermissionPathKind::Special,
                special_path(value, unrecognized),
            )
        }
        _ => (PermissionPathKind::Unrecognized, None),
    };
    PermissionPath {
        access,
        kind,
        target,
    }
}

fn special_path(value: &Value, unrecognized: &mut bool) -> Option<String> {
    match value["kind"].as_str()? {
        kind @ ("root" | "minimal" | "tmpdir" | "slash_tmp") => {
            *unrecognized |= extra_fields(value, &["kind"]);
            Some(kind.into())
        }
        "project_roots" => {
            *unrecognized |= extra_fields(value, &["kind", "subpath"]);
            let subpath = &value["subpath"];
            if subpath.is_null() {
                Some("project_roots".into())
            } else {
                display_text(subpath).map(|path| format!("project_roots ({path})"))
            }
        }
        // The native "unknown" variant carries a free-form identifier.
        _ => None,
    }
}

fn extra_fields(value: &Value, allowed: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|fields| fields.keys().any(|key| !allowed.contains(&key.as_str())))
}

fn display_text(value: &Value) -> Option<String> {
    let value = value.as_str().filter(|value| !value.trim().is_empty())?;
    if value.chars().nth(TEXT_LIMIT).is_some() {
        return Some("[omitted: text too long]".into());
    }
    // Only recognized fields reach here. Conceal common credential spellings in
    // those fields as well, since the model can write free-form reason text.
    let lower = value.to_ascii_lowercase();
    let credentials = lower.contains("private key-----")
        || lower
            .split(|ch: char| ch.is_whitespace() || matches!(ch, '"' | '\'' | '`'))
            .any(credential_word);
    if credentials {
        return Some("[redacted]".into());
    }
    let mut shown = String::new();
    for ch in value.chars() {
        if (ch.is_control() && !matches!(ch, '\n' | '\t'))
            || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            shown.extend(ch.escape_default());
        } else {
            shown.push(ch);
        }
    }
    Some(shown)
}

fn credential_word(word: &str) -> bool {
    let word = word.trim_start_matches(['(', '[', '{', '<']);
    if [
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
    ]
    .iter()
    .any(|prefix| word.starts_with(*prefix))
        || (word.contains("://") && word.contains(['@', '?', '#']))
    {
        return true;
    }
    let name = word
        .split(['=', ':'])
        .next()
        .unwrap_or_default()
        .replace(['_', '-'], "");
    matches!(
        name.as_str(),
        "apikey"
            | "password"
            | "passwd"
            | "passphrase"
            | "secret"
            | "token"
            | "accesstoken"
            | "refreshtoken"
            | "credential"
            | "authorization"
            | "bearer"
    )
}

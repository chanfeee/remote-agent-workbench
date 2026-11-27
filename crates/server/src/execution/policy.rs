use crate::{Result, config::Runtime};
use remote_codex_protocol::{Fault, SessionPermissions};
use serde_json::Value;

pub(super) fn validate(
    runtime: &Runtime,
    message: &Value,
    approved_command: bool,
    full_access: bool,
    authorized_handle: bool,
) -> Result<()> {
    let Some(method) = message["method"].as_str() else {
        return if message.get("id").is_some()
            && (message.get("result").is_some() || message.get("error").is_some())
        {
            Ok(())
        } else {
            Err(Fault::new(
                "INVALID_EXECUTION",
                "invalid execution response",
            ))
        };
    };
    if !matches!(
        method,
        "initialize"
            | "initialized"
            | "environment/info"
            | "environment/status"
            | "environmentConfig/read"
            | "capabilityRoots/discoverV1"
            | "capabilities/discoverV2"
    ) && !["process/", "fs/", "http/", "network/", "shell/"]
        .iter()
        .any(|prefix| method.starts_with(prefix))
    {
        return Err(Fault::new(
            "EXECUTION_METHOD_DENIED",
            "only execution environment methods are permitted",
        ));
    }
    let writes_file = matches!(
        method,
        "fs/writeFile" | "fs/createDirectory" | "fs/remove" | "fs/copy" | "fs/writeBlock"
    ) || (method == "fs/open" && writable_open(&message["params"]));
    if writes_file
        && !runtime.unrestricted
        && !full_access
        && !managed(&message["params"]["sandbox"])
        && !(method == "fs/writeBlock" && authorized_handle)
    {
        return Err(Fault::new(
            "SANDBOX_REQUIRED",
            "filesystem mutation requires the configured sandbox",
        ));
    }
    if method == "process/start" {
        let params = &message["params"];
        if !runtime.unrestricted
            && !full_access
            && !managed(&params["sandbox"])
            && !authorized_mcp(runtime, params)
            && !approved_command
        {
            return Err(Fault::new(
                "SANDBOX_REQUIRED",
                "this environment requires sandboxed execution or an explicit one-time command approval",
            ));
        }
        if let Some(env) = params["env"].as_object() {
            for key in [
                "OPENAI_API_KEY",
                "CODEX_API_KEY",
                "CODEX_ACCESS_TOKEN",
                "CODEX_AUTH_JSON",
            ] {
                if env.contains_key(key) {
                    return Err(Fault::new(
                        "CREDENTIAL_FORWARDING_DENIED",
                        "Codex account credentials cannot be forwarded to the execution environment",
                    ));
                }
            }
        }
    }
    Ok(())
}

pub(super) fn writable_open(params: &Value) -> bool {
    params["mode"] != "read"
        || [
            "write",
            "replace",
            "create",
            "createNew",
            "append",
            "truncate",
        ]
        .iter()
        .any(|flag| !matches!(params.get(*flag), None | Some(Value::Bool(false))))
}

pub(super) fn matches_permissions(
    grant: &SessionPermissions,
    channel: &str,
    message: &Value,
) -> bool {
    match message["method"].as_str() {
        Some("fs/open" | "fs/writeBlock") => {
            grant.channel == channel && !grant.id.is_empty() && !grant.thread.is_empty()
        }
        _ => grant.matches(channel, message),
    }
}

fn managed(sandbox: &Value) -> bool {
    sandbox.pointer("/permissions/type").and_then(Value::as_str) == Some("managed")
        && sandbox
            .pointer("/permissions/file_system/type")
            .and_then(Value::as_str)
            == Some("restricted")
}

pub(super) fn authorized_mcp(runtime: &Runtime, params: &Value) -> bool {
    let Some(argv) = params["argv"].as_array() else {
        return false;
    };
    let cwd = params["cwd"]
        .as_str()
        .and_then(|s| url::Url::parse(s).ok())
        .and_then(|u| u.to_file_path().ok());
    runtime.mcp.iter().any(|allowed| {
        cwd.as_deref() == Some(std::path::Path::new(&allowed.cwd))
            && argv.len() == allowed.argv.len()
            && argv
                .iter()
                .zip(&allowed.argv)
                .all(|(actual, expected)| actual.as_str() == Some(expected))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use remote_codex_protocol::RemoteConfig;
    use serde_json::json;

    #[test]
    fn streaming_writes_require_sandbox_or_a_grant() {
        let runtime = Runtime {
            config: RemoteConfig {
                values: Default::default(),
                revision: 1,
            },
            env: Default::default(),
            background: false,
            grace: 0,
            unrestricted: false,
            codex_path: None,
            mcp: vec![],
        };
        for params in [
            json!({}),
            json!({"mode":"write"}),
            json!({"mode":"replace"}),
            json!({"mode":"read","create":true}),
            json!({"mode":"read","truncate":true}),
        ] {
            let request = json!({"method":"fs/open","params":params});
            assert!(
                validate(&runtime, &request, true, false, false)
                    .is_err_and(|e| e.code == "SANDBOX_REQUIRED")
            );
            assert!(validate(&runtime, &request, false, true, false).is_ok());
        }
        let block = json!({"method":"fs/writeBlock","params":{"handleId":"stream"}});
        assert!(
            validate(&runtime, &block, false, false, false)
                .is_err_and(|e| e.code == "SANDBOX_REQUIRED")
        );
        assert!(validate(&runtime, &block, false, false, true).is_ok());
        for request in [
            json!({"method":"fs/open","params":{"mode":"read","write":false}}),
            json!({"method":"fs/open","params":{"mode":"replace","sandbox":{
                "permissions":{"type":"managed","file_system":{"type":"restricted"}}
            }}}),
            json!({"method":"capabilities/discoverV2"}),
        ] {
            assert!(validate(&runtime, &request, false, false, false).is_ok());
        }
    }
}

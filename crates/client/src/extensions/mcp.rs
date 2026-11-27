use super::routing::{ExtensionRules, McpRoute, require_capability, supported, valid_mcp_name};
use crate::{
    ClientError, Result,
    protocol::{ExecutionCommand, Fault, Hello, RemoteUserConfig, Request},
    remote::Remote,
    store::LocalStore,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;

#[derive(Clone)]
pub(crate) struct RemoteMcp {
    pub(crate) user: McpLayer,
    pub(crate) project: McpLayer,
    project_document: Option<String>,
}

#[derive(Clone)]
pub(crate) struct McpLayer {
    pub(crate) path: String,
    pub(crate) servers: BTreeMap<String, Value>,
    trusted: bool,
    digest: String,
}

#[derive(Default)]
pub(crate) struct McpTrust {
    pub(crate) user: Vec<String>,
    pub(crate) project: Vec<String>,
}

impl McpTrust {
    pub(crate) fn required(&self) -> bool {
        !self.user.is_empty() || !self.project.is_empty()
    }

    pub(crate) fn require_approval(&self) -> Result<()> {
        if self.required() {
            Err(Fault::new(
                "MCP_TRUST_REQUIRED",
                "Review the remote MCP definitions in the user or workspace .codex/config.toml before trusting them.",
            ).into())
        } else {
            Ok(())
        }
    }
}

#[derive(Default)]
pub(crate) struct McpPlan {
    pub(crate) config: BTreeMap<String, Value>,
    pub(crate) commands: Vec<ExecutionCommand>,
    pub(crate) trust: McpTrust,
    pub(crate) conflicts: Vec<(String, McpRoute)>,
}

pub(crate) async fn inspect(store: &LocalStore, remote: &Remote, path: &str) -> Result<RemoteMcp> {
    let (user, project) = read_configs(
        &remote.identity,
        read_user(remote),
        read_project(remote, path),
    )
    .await?;
    let server = &remote.server.id;
    let project_trust = store.project_trust(server, &project.path).await?;
    let user_trust = if user.config.is_some() {
        store.remote_user_mcp_trust(server).await?
    } else {
        None
    };
    let project_document = project.config.clone();
    Ok(RemoteMcp {
        user: McpLayer::parse(user, user_trust.as_deref())?,
        project: McpLayer::parse(project, project_trust.as_deref())?,
        project_document,
    })
}

async fn read_configs(
    identity: &Hello,
    user: impl Future<Output = Result<RemoteUserConfig>>,
    project: impl Future<Output = Result<RemoteUserConfig>>,
) -> Result<(RemoteUserConfig, RemoteUserConfig)> {
    if supported(identity) {
        tokio::try_join!(user, project)
    } else {
        Ok((
            RemoteUserConfig {
                path: identity.home.clone(),
                config: None,
            },
            project.await?,
        ))
    }
}

pub(crate) async fn read_project(remote: &Remote, path: &str) -> Result<RemoteUserConfig> {
    Ok(serde_json::from_value(
        remote
            .call(Request::ProjectConfig { path: path.into() })
            .await?,
    )?)
}

pub(crate) async fn read_user(remote: &Remote) -> Result<RemoteUserConfig> {
    require_capability(remote)?;
    Ok(serde_json::from_value(
        remote.call(Request::RemoteUserConfig).await?,
    )?)
}

impl McpLayer {
    fn parse(document: RemoteUserConfig, stored: Option<&str>) -> Result<Self> {
        let servers = remote_definitions(document.config.as_deref())?;
        let active = servers
            .iter()
            .filter(|(_, value)| value["enabled"] != false)
            .collect::<BTreeMap<_, _>>();
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&active)?));
        Ok(Self {
            path: document.path,
            servers,
            trusted: stored == Some(&digest),
            digest,
        })
    }

    fn active(&self, name: &str) -> Option<&Value> {
        self.servers
            .get(name)
            .filter(|settings| settings["enabled"] != false)
    }
}

pub(crate) fn remote_definitions(text: Option<&str>) -> Result<BTreeMap<String, Value>> {
    let document: toml::Value = toml::from_str(text.unwrap_or_default())
        .map_err(|_| ClientError::Argument("remote MCP configuration contains invalid TOML"))?;
    let Some(table) = document.get("mcp_servers") else {
        return Ok(BTreeMap::new());
    };
    let table = table
        .as_table()
        .ok_or(ClientError::Argument("remote mcp_servers must be a table"))?;
    if table.len() > 32 {
        return Err(ClientError::Argument(
            "remote configuration exceeds 32 MCP servers",
        ));
    }
    table
        .iter()
        .map(|(name, value)| {
            if !valid_mcp_name(name) || !value.is_table() {
                return Err(ClientError::Argument(
                    "invalid remote MCP server name or definition",
                ));
            }
            Ok((name.clone(), serde_json::to_value(value)?))
        })
        .collect()
}

impl RemoteMcp {
    pub(crate) async fn trust(
        &mut self,
        store: &LocalStore,
        server: &str,
        pending: &McpTrust,
    ) -> Result<()> {
        if !pending.user.is_empty() {
            store
                .trust_remote_user_mcp(server, &self.user.digest)
                .await?;
            self.user.trusted = true;
        }
        if !pending.project.is_empty() {
            store
                .trust_project(server, &self.project.path, &self.project.digest)
                .await?;
            self.project.trusted = true;
        }
        Ok(())
    }

    pub(crate) async fn check(&self, remote: &Remote) -> Result<()> {
        let (user, project) = read_configs(
            &remote.identity,
            read_user(remote),
            read_project(remote, &self.project.path),
        )
        .await?;
        let user = McpLayer::parse(user, None)?;
        if project.path != self.project.path
            || project.config != self.project_document
            || user.path != self.user.path
            || user.digest != self.user.digest
        {
            return Err(Fault::new(
                "PROJECT_CHANGED",
                "Remote configuration changed. Review it and reopen this session.",
            )
            .into());
        }
        Ok(())
    }

    pub(crate) fn resolve(
        &self,
        home: &Path,
        environment: &str,
        conflict_source: Option<&str>,
        disabled: &BTreeSet<String>,
        rules: &ExtensionRules,
    ) -> Result<McpPlan> {
        let local = local_config(home)?;
        let local = local_definitions(&local)?;
        let mut plan = McpPlan::default();
        let names: BTreeSet<_> = local
            .into_iter()
            .flatten()
            .map(|(name, _)| name)
            .chain(self.user.servers.keys())
            .chain(self.project.servers.keys())
            .chain(rules.mcp.keys())
            .collect();
        for name in names {
            let key = format!("mcp_servers.{name}");
            let local = local.and_then(|table| table.get(name));
            let remote = self
                .project
                .active(name)
                .map(|settings| (&self.project, settings, &mut plan.trust.project))
                .or_else(|| {
                    self.user
                        .active(name)
                        .map(|settings| (&self.user, settings, &mut plan.trust.user))
                });
            let route = match rules.mcp.get(name).copied() {
                Some(route) => route,
                None if disabled.contains(name) => continue,
                None if local.is_some_and(|v| {
                    v.get("enabled").and_then(toml::Value::as_bool) != Some(false)
                }) && remote.is_some() =>
                {
                    let route = match conflict_source {
                        Some("local") => McpRoute::Local,
                        Some("remote") => McpRoute::Remote,
                        _ => return Err(ClientError::McpNameConflict),
                    };
                    plan.conflicts.push((name.clone(), route));
                    route
                }
                None if remote.is_some() => McpRoute::Remote,
                None => McpRoute::Local,
            };
            match (route, local, remote) {
                (McpRoute::Local, Some(local), _) => {
                    plan.config.insert(key, local_settings(home, local)?);
                }
                (McpRoute::Remote, _, Some((layer, settings, pending))) => {
                    if !layer.trusted && pending.is_empty() {
                        pending.extend(
                            layer
                                .servers
                                .keys()
                                .filter(|name| layer.active(name).is_some())
                                .cloned(),
                        );
                    }
                    let (settings, command) = remote_settings(settings, environment, &layer.path)?;
                    plan.commands.extend(command);
                    plan.config.insert(key, settings);
                }
                _ if local.is_some() || rules.mcp.contains_key(name) => {
                    plan.config.insert(key, json!({"enabled": false}));
                }
                _ => {}
            }
        }
        Ok(plan)
    }
}

pub(crate) fn local_config(home: &Path) -> Result<toml::Value> {
    match std::fs::read_to_string(home.join("config.toml")) {
        Ok(text) => toml::from_str(&text)
            .map_err(|_| invalid_local("local Codex config.toml contains invalid TOML")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(toml::Value::Table(Default::default()))
        }
        Err(error) => Err(invalid_local(&format!(
            "cannot read local Codex config.toml: {error}"
        ))),
    }
}

pub(crate) fn local_definitions(config: &toml::Value) -> Result<Option<&toml::Table>> {
    config
        .get("mcp_servers")
        .map(|table| {
            table
                .as_table()
                .ok_or_else(|| invalid_local("local mcp_servers must be a table"))
        })
        .transpose()
}

fn local_settings(home: &Path, definition: &toml::Value) -> Result<Value> {
    if !definition.is_table() {
        return Err(invalid_local("local MCP server settings must be a table"));
    }
    let mut settings = serde_json::to_value(definition)?;
    if settings["enabled"] == false {
        return Ok(settings);
    }
    if settings["environment_id"]
        .as_str()
        .is_some_and(|id| id != "local")
    {
        return Err(invalid_local(
            "local Codex MCP references another execution environment; configure it in a remote .codex/config.toml",
        ));
    }
    settings["environment_id"] = json!("local");
    if settings.get("command").is_some() && settings.get("cwd").is_none() {
        settings["cwd"] = json!(home.parent().unwrap_or(home));
    }
    Ok(settings)
}

fn remote_settings(
    settings: &Value,
    environment: &str,
    base: &str,
) -> Result<(Value, Option<ExecutionCommand>)> {
    validate(settings)?;
    let mut settings = settings.clone();
    settings["environment_id"] = json!(environment);
    if settings.get("required").is_none() {
        settings["required"] = json!(false);
    }
    let command = if let Some(command) = settings["command"].as_str() {
        let argv = std::iter::once(command)
            .chain(
                settings["args"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .map(str::to_owned)
            .collect();
        let cwd = remote_cwd(base, settings["cwd"].as_str());
        settings["cwd"] = json!(cwd);
        Some(ExecutionCommand { argv, cwd })
    } else {
        None
    };
    Ok((settings, command))
}

fn remote_cwd(base: &str, cwd: Option<&str>) -> String {
    let cwd = match cwd {
        Some(cwd) if cwd.starts_with('/') => cwd.to_owned(),
        Some(cwd) => format!("{base}/{cwd}"),
        None => return base.into(),
    };
    let mut parts = Vec::new();
    for part in cwd.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

pub(crate) fn validate(value: &Value) -> Result<()> {
    let object = value
        .as_object()
        .ok_or(ClientError::Argument("MCP server must be a table"))?;
    const COMMON: &[&str] = &[
        "enabled",
        "required",
        "startup_timeout_sec",
        "tool_timeout_sec",
        "enabled_tools",
        "disabled_tools",
    ];
    const STDIO: &[&str] = &["command", "args", "env", "cwd"];
    const HTTP: &[&str] = &[
        "url",
        "bearer_token_env_var",
        "http_headers",
        "env_http_headers",
    ];
    let invalid = || {
        ClientError::Argument(
            "MCP requires one valid stdio command or HTTP(S) URL and settings for that transport",
        )
    };
    let transport = match (object.get("command"), object.get("url")) {
        (Some(cmd), None) if cmd.as_str().is_some_and(valid_text) => STDIO,
        (None, Some(url)) if url.as_str().is_some_and(valid_url) => HTTP,
        _ => return Err(invalid()),
    };
    if object
        .keys()
        .any(|key| !COMMON.contains(&key.as_str()) && !transport.contains(&key.as_str()))
    {
        return Err(invalid());
    }
    for (key, value) in object {
        let valid = match key.as_str() {
            "enabled" | "required" => value.is_boolean(),
            "cwd" => value.as_str().is_some_and(valid_text),
            "startup_timeout_sec" | "tool_timeout_sec" => value
                .as_f64()
                .is_some_and(|secs| secs > 0.0 && secs.is_finite()),
            "args" | "enabled_tools" | "disabled_tools" => value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string)),
            "env" | "http_headers" | "env_http_headers" => value.as_object().is_some_and(|map| {
                map.iter().all(|(name, val)| {
                    val.as_str().is_some_and(|val| match key.as_str() {
                        "env" => {
                            crate::config::EnvironmentName::parse(name).is_ok()
                                && !val.contains('\0')
                        }
                        "env_http_headers" => {
                            valid_header(name) && crate::config::EnvironmentName::parse(val).is_ok()
                        }
                        _ => valid_header(name) && !val.chars().any(char::is_control),
                    })
                })
            }),
            "bearer_token_env_var" => value
                .as_str()
                .is_some_and(|name| crate::config::EnvironmentName::parse(name).is_ok()),
            _ => true,
        };
        if !valid {
            return Err(invalid());
        }
    }
    Ok(())
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

fn valid_header(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^`_|~".contains(&b))
}

fn valid_url(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix("http://")
        .or_else(|| text.strip_prefix("https://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty()
        && !authority.contains('@')
        && !text
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        && url::Url::parse(text).is_ok_and(|url| {
            url.has_host() && url.username().is_empty() && url.password().is_none()
        })
}

fn invalid_local(message: &str) -> ClientError {
    Fault::new(
        "MCP_CONFIGURATION_INVALID",
        &format!("{message}; fix the configuration and retry in this session"),
    )
    .into()
}

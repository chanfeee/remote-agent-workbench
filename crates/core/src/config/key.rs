use super::ConfigError;

const REMOTE_CODEX_PREFIX: &str = "REMOTE_CODEX_";
pub(crate) const PASSTHROUGH_BLOCKED_PREFIXES: [&str; 3] =
    ["OPENAI_", "CODEX_", REMOTE_CODEX_PREFIX];
pub const BASE_PROCESS_ENVIRONMENT: [&str; 7] =
    ["PATH", "HOME", "USER", "LOGNAME", "SHELL", "LANG", "TMPDIR"];
pub(crate) const MANAGED_ENVIRONMENT: [&str; 6] = [
    "HOME",
    "USER",
    "LOGNAME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
];

fn is_executor_credential(upper_name: &str) -> bool {
    upper_name.starts_with(REMOTE_CODEX_PREFIX)
        || matches!(
            upper_name,
            "CODEX_HOME"
                | "OPENAI_API_KEY"
                | "CODEX_API_KEY"
                | "CODEX_ACCESS_TOKEN"
                | "CODEX_AUTH_JSON"
        )
}

/// Protect the executor's credential state from supplied environment overrides.
pub fn is_blocked_executor_environment(name: &str) -> bool {
    is_executor_credential(&name.to_ascii_uppercase())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EnvironmentName(String);

impl EnvironmentName {
    pub fn parse(name: &str) -> Result<Self, ConfigError> {
        Self::validate_syntax(name)?;
        let upper = name.to_ascii_uppercase();
        if is_executor_credential(&upper) || MANAGED_ENVIRONMENT.contains(&upper.as_str()) {
            return Err(ConfigError::ReservedEnvironment);
        }
        let name = if PROXY_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
            name.to_ascii_lowercase()
        } else {
            name.to_owned()
        };
        Ok(Self(name))
    }

    pub(crate) fn validate_syntax(name: &str) -> Result<(), ConfigError> {
        let mut bytes = name.bytes();
        if !matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
            || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || name.len() > 128
        {
            return Err(ConfigError::InvalidEnvironmentName);
        }
        Ok(())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_proxy(&self) -> bool {
        PROXY_NAMES.contains(&self.as_str())
    }

    pub fn is_proxy_address(&self) -> bool {
        self.is_proxy() && self.as_str() != "no_proxy"
    }

    pub fn is_sensitive(&self) -> bool {
        let name = self.0.to_ascii_uppercase();
        name.split('_').any(|part| {
            matches!(
                part,
                "TOKEN" | "SECRET" | "PASSWORD" | "PASSWD" | "CREDENTIAL"
            )
        }) || name.ends_with("_KEY")
            || name == "KEY"
    }
}

pub(crate) const PROXY_NAMES: [&str; 4] = ["http_proxy", "https_proxy", "all_proxy", "no_proxy"];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfigKey {
    Background,
    DisconnectGraceSeconds,
    ReconnectMaxAttempts,
    Environment(EnvironmentName),
    ProxyMode,
    ExecutionMode,
    EnvPreset,
    EnvPassthrough,
    RemoteCodexPath,
    SyncSkills,
    ServiceDataDir,
    SessionSyncEnabled,
    SessionSyncDir,
    WindowsSshTransport,
    SshHost,
    SshUser,
    SshPort,
}

impl ConfigKey {
    pub fn parse(key: &str) -> Result<Self, ConfigError> {
        match key {
            "background" => Ok(Self::Background),
            "disconnect_grace_seconds" => Ok(Self::DisconnectGraceSeconds),
            "reconnect.max_attempts" => Ok(Self::ReconnectMaxAttempts),
            "proxy.mode" => Ok(Self::ProxyMode),
            "execution.mode" => Ok(Self::ExecutionMode),
            "execution.env_preset" => Ok(Self::EnvPreset),
            "execution.env_passthrough" => Ok(Self::EnvPassthrough),
            "execution.codex_path" => Ok(Self::RemoteCodexPath),
            "skills.sync" => Ok(Self::SyncSkills),
            "service.data_dir" => Ok(Self::ServiceDataDir),
            "session_sync.enabled" => Ok(Self::SessionSyncEnabled),
            "session_sync.dir" => Ok(Self::SessionSyncDir),
            "ssh.windows_transport" => Ok(Self::WindowsSshTransport),
            "ssh.host" => Ok(Self::SshHost),
            "ssh.user" => Ok(Self::SshUser),
            "ssh.port" => Ok(Self::SshPort),
            _ => key
                .strip_prefix("env.")
                .ok_or(ConfigError::UnknownKey)
                .and_then(EnvironmentName::parse)
                .map(Self::Environment),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Self::Background => "background",
            Self::DisconnectGraceSeconds => "disconnect_grace_seconds",
            Self::ReconnectMaxAttempts => "reconnect.max_attempts",
            Self::Environment(name) => return format!("env.{}", name.as_str()),
            Self::ProxyMode => "proxy.mode",
            Self::ExecutionMode => "execution.mode",
            Self::EnvPreset => "execution.env_preset",
            Self::EnvPassthrough => "execution.env_passthrough",
            Self::RemoteCodexPath => "execution.codex_path",
            Self::SyncSkills => "skills.sync",
            Self::ServiceDataDir => "service.data_dir",
            Self::SessionSyncEnabled => "session_sync.enabled",
            Self::SessionSyncDir => "session_sync.dir",
            Self::WindowsSshTransport => "ssh.windows_transport",
            Self::SshHost => "ssh.host",
            Self::SshUser => "ssh.user",
            Self::SshPort => "ssh.port",
        }
        .to_owned()
    }
}

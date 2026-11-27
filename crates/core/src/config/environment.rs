use std::collections::{BTreeMap, BTreeSet};

use super::key::{
    BASE_PROCESS_ENVIRONMENT, MANAGED_ENVIRONMENT, PASSTHROUGH_BLOCKED_PREFIXES, PROXY_NAMES,
};
use super::value::parse_value;
use super::{ConfigError, ConfigKey, ConfigValue, EffectiveConfig, EnvironmentName, ProxyMode};

const HPC_PATTERNS: &[&str] = &[
    "KRB5CCNAME",
    "X509_USER_PROXY",
    "CONDOR_*",
    "SLURM_*",
    "EOS_*",
    "MODULEPATH",
    "LMOD_*",
    "PBS_*",
    "SGE_*",
    "SITECONFIG",
    "VO_*",
    "CMS_*",
    "ATLAS_*",
    "ROOTSYS",
    "LHCB*",
    "LCG_*",
    "CVMFS_*",
    "SINGULARITY_*",
    "APPTAINER_*",
];

fn passthrough_patterns(raw: &str) -> impl Iterator<Item = &str> + Clone {
    raw.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn matches_pattern(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => pattern == name,
    }
}

fn reserved_pattern(pattern: &str) -> bool {
    let upper = pattern.to_ascii_uppercase();
    let stem = upper.strip_suffix('*').unwrap_or(&upper);
    PASSTHROUGH_BLOCKED_PREFIXES
        .iter()
        .any(|&blocked| stem.starts_with(blocked) || matches_pattern(&upper, blocked))
        || BASE_PROCESS_ENVIRONMENT
            .iter()
            .chain(&MANAGED_ENVIRONMENT)
            .any(|name| matches_pattern(&upper, name))
}

pub(crate) fn validate_passthrough(raw: &str) -> Result<(), ConfigError> {
    for (index, pattern) in passthrough_patterns(raw).enumerate() {
        if index >= 64 {
            return Err(ConfigError::InvalidValue("at most 64 environment patterns"));
        }
        let stem = match pattern.strip_suffix('*') {
            Some(prefix) if prefix.len() >= 2 => prefix,
            Some(_) => {
                return Err(ConfigError::InvalidValue(
                    "environment prefixes need at least two characters before *",
                ));
            }
            None => pattern,
        };
        if pattern.len() > 128 {
            return Err(ConfigError::InvalidValue(
                "environment pattern exceeds 128 characters",
            ));
        }
        EnvironmentName::validate_syntax(stem)?;
        if reserved_pattern(pattern) {
            return Err(ConfigError::ReservedEnvironment);
        }
    }
    Ok(())
}

/// A process adapter clears `remove`, resolves secret references, then applies
/// `set`. This does not mutate the server or the current process environment.
#[derive(Clone, Debug)]
pub struct EnvironmentPlan {
    pub remove: BTreeSet<String>,
    pub set: BTreeMap<String, ConfigValue>,
}

pub fn plan_environment(
    config: &EffectiveConfig,
    remote_environment: &BTreeMap<String, String>,
) -> Result<EnvironmentPlan, ConfigError> {
    let mode = config.proxy_mode();
    let mut plan = EnvironmentPlan {
        remove: BTreeSet::new(),
        set: BTreeMap::new(),
    };
    let preset = match config.get(&ConfigKey::EnvPreset) {
        Some(ConfigValue::Text(preset)) if preset == "hpc" => HPC_PATTERNS,
        _ => &[],
    };
    let custom = match config.get(&ConfigKey::EnvPassthrough) {
        Some(ConfigValue::Text(patterns)) => patterns,
        _ => "",
    };
    let patterns = preset.iter().copied().chain(passthrough_patterns(custom));
    for name in PROXY_NAMES {
        plan.remove.insert(name.to_owned());
        plan.remove.insert(name.to_ascii_uppercase());
    }
    // Also remove any unusual casing that was present in the remote snapshot.
    for (name, value) in remote_environment {
        if PROXY_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
            plan.remove.insert(name.clone());
        } else if patterns
            .clone()
            .any(|pattern| matches_pattern(pattern, name))
            && !reserved_pattern(name)
        {
            plan.set
                .insert(name.clone(), ConfigValue::Text(value.clone()));
        }
    }
    let mut proxies = BTreeMap::<EnvironmentName, ConfigValue>::new();
    if mode == ProxyMode::Inherit {
        for (raw_name, raw_value) in remote_environment {
            if !PROXY_NAMES.contains(&raw_name.to_ascii_lowercase().as_str()) {
                continue;
            }
            let name = EnvironmentName::parse(raw_name)?;
            let key = ConfigKey::Environment(name.clone());
            // Configured values replace both inherited aliases as one setting.
            if config.get(&key).is_some() {
                continue;
            }
            // Empty inherited proxy addresses mean disabled, not a malformed URL.
            let value = if raw_value.is_empty() {
                ConfigValue::Text(String::new())
            } else {
                parse_value(&key, raw_value)?
            };
            if let Some(previous) = proxies.insert(name, value.clone())
                && previous != value
            {
                return Err(ConfigError::ConflictingProxyAliases);
            }
        }
    }
    // Apply explicit settings after inheritance so they win for the same name.
    for (key, setting) in &config.settings {
        if let ConfigKey::Environment(name) = key {
            if name.is_proxy() {
                if mode != ProxyMode::Direct {
                    proxies.insert(name.clone(), setting.value.clone());
                }
            } else {
                plan.set
                    .insert(name.as_str().to_owned(), setting.value.clone());
            }
        }
    }
    for (name, value) in proxies {
        plan.set.insert(name.as_str().to_owned(), value.clone());
        plan.set.insert(name.as_str().to_ascii_uppercase(), value);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConfigInput, ConfigLayer, resolve};

    const CLUSTER_VARIABLES: &[(&str, &str)] = &[
        ("KRB5CCNAME", "FILE:/tmp/krb5cc"),
        ("CONDOR_SCHEDD", "schedd.example"),
        ("EOS_MGM_URL", "root://eos.example"),
        ("SLURM_JOB_ID", "1234"),
        ("X509_USER_PROXY", "/tmp/x509up"),
        ("LHCBRELEASES", "/shared/lhcb"),
    ];

    fn environment(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn default_preset_inherits_no_extra_environment() -> Result<(), ConfigError> {
        let config = resolve(&ConfigLayer::new())?;
        assert!(
            plan_environment(&config, &environment(CLUSTER_VARIABLES))?
                .set
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn hpc_preset_inherits_only_cluster_variables() -> Result<(), ConfigError> {
        let mut layer = ConfigLayer::new();
        layer.set("execution.env_preset", ConfigInput::Plain("hpc"))?;
        let mut remote = environment(CLUSTER_VARIABLES);
        remote.extend(environment(&[
            ("OPENAI_API_KEY", "secret"),
            ("CODEX_AUTH_JSON", "secret"),
            ("REMOTE_CODEX_FOO", "secret"),
            ("HTTP_PROXY", "http://proxy.example"),
            ("UNRELATED", "value"),
        ]));
        let plan = plan_environment(&resolve(&layer)?, &remote)?;
        let expected = environment(CLUSTER_VARIABLES)
            .into_iter()
            .map(|(name, value)| (name, ConfigValue::Text(value)))
            .collect();
        assert_eq!(plan.set, expected);
        Ok(())
    }

    #[test]
    fn custom_patterns_extend_the_preset_and_explicit_values_win() -> Result<(), ConfigError> {
        let mut layer = ConfigLayer::new();
        layer.set("execution.env_preset", ConfigInput::Plain("hpc"))?;
        layer.set(
            "execution.env_passthrough",
            ConfigInput::Plain(" CLUSTER_QUEUE , , QUEUE_DEFAULT, SITE_* , Ht*, NO_PROXY "),
        )?;
        layer.set("env.CLUSTER_QUEUE", ConfigInput::Plain("configured"))?;
        layer.set("env.SLURM_JOB_ID", ConfigInput::Plain("explicit"))?;
        let remote = environment(&[
            ("CLUSTER_QUEUE", "parent"),
            ("CLUSTER_QUEUE_EXTRA", "excluded"),
            ("QUEUE_DEFAULT", "standard"),
            ("QUEUE_DEFAULT_EXTRA", "excluded"),
            ("SITE_CACHE", "/shared/cache"),
            ("site_cache", "excluded"),
            ("SLURM_JOB_ID", "1234"),
            ("EOS_MGM_URL", "root://eos.example"),
            ("HtTp_PrOxY", "http://proxy.example"),
            ("NO_PROXY", "localhost"),
        ]);
        let expected = environment(&[
            ("CLUSTER_QUEUE", "configured"),
            ("QUEUE_DEFAULT", "standard"),
            ("SITE_CACHE", "/shared/cache"),
            ("SLURM_JOB_ID", "explicit"),
            ("EOS_MGM_URL", "root://eos.example"),
        ])
        .into_iter()
        .map(|(name, value)| (name, ConfigValue::Text(value)))
        .collect();
        assert_eq!(plan_environment(&resolve(&layer)?, &remote)?.set, expected);
        Ok(())
    }

    #[test]
    fn passthrough_rejects_invalid_patterns_and_enforces_limits() -> Result<(), ConfigError> {
        let mut layer = ConfigLayer::new();
        let key = "execution.env_passthrough";
        assert!(
            layer
                .set("execution.env_preset", ConfigInput::Plain("other"))
                .is_err()
        );
        for pattern in [
            "*", "A*", "1ST", "BAD-NAME", "FOO*BAR", "FOO**", "ÉOS", "FOO BAR",
        ] {
            assert!(
                layer.set(key, ConfigInput::Plain(pattern)).is_err(),
                "{pattern}"
            );
        }
        for (length, valid) in [(127, true), (128, false)] {
            let pattern = format!("{}*", "A".repeat(length));
            assert_eq!(layer.set(key, ConfigInput::Plain(&pattern)).is_ok(), valid);
        }
        for (count, valid) in [(64, true), (65, false)] {
            let patterns = vec!["CLUSTER"; count].join(",");
            assert_eq!(layer.set(key, ConfigInput::Plain(&patterns)).is_ok(), valid);
        }
        layer.set(key, ConfigInput::Plain(" , , "))?;
        Ok(())
    }

    #[test]
    fn passthrough_rejects_reserved_names_and_overlapping_prefixes() {
        let mut layer = ConfigLayer::new();
        for pattern in BASE_PROCESS_ENVIRONMENT
            .into_iter()
            .chain(MANAGED_ENVIRONMENT)
            .chain([
                "OPENAI_ORG_ID",
                "OpenAI_*",
                "OP*",
                "CODEX_AUTH_JSON",
                "codex_auth_*",
                "CO*",
                "REMOTE_CODEX_FOO",
                "REMOTE_CODEX_*",
                "REMOTE*",
                "HO*",
                "PAT*",
                "XDG_*",
            ])
        {
            assert_eq!(
                layer.set("execution.env_passthrough", ConfigInput::Plain(pattern)),
                Err(ConfigError::ReservedEnvironment),
                "{pattern}",
            );
        }
    }
}

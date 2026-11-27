use super::*;

fn layers(project: BTreeMap<String, Value>) -> RemoteMcp {
    RemoteMcp {
        user: McpLayer {
            path: "/home/remote".into(),
            trusted: true,
            digest: String::new(),
            servers: BTreeMap::new(),
        },
        project: McpLayer {
            path: "/workspace".into(),
            trusted: true,
            digest: String::new(),
            servers: project,
        },
        project_document: None,
    }
}

fn defaults() -> ExtensionRules {
    ExtensionRules::default()
}

#[tokio::test]
async fn older_v4_reads_project_config_without_requesting_user_config() -> Result<()> {
    let identity: Hello = serde_json::from_value(json!({
        "protocol": 4,
        "identity": "legacy-server",
        "home": "/home/remote",
        "user": "remote",
        "version": "0.8.2",
        "capabilities": ["command-approval-v1", "session-permissions-v1", "execution-recovery-v1"],
    }))?;
    assert!(remote_codex_adapter::catalog::compatible_service(
        identity.protocol,
        &identity.capabilities,
    ));
    let definition = "[mcp_servers.tools]\ncommand = 'workspace-tool'\n";
    let (user, project) = read_configs(
        &identity,
        async { Err(Fault::new("INVALID_REQUEST", "Unexpected user config RPC").into()) },
        async {
            Ok(RemoteUserConfig {
                path: "/workspace".into(),
                config: Some(definition.into()),
            })
        },
    )
    .await?;
    assert_eq!(user.path, identity.home);
    assert!(user.config.is_none());
    assert_eq!(project.path, "/workspace");
    assert_eq!(project.config.as_deref(), Some(definition));
    Ok(())
}

#[test]
fn local_mcp_is_pinned_locally_and_conflicts_require_source_choice() -> Result<()> {
    let home = tempfile::tempdir()?;
    std::fs::write(
        home.path().join("config.toml"),
        "[mcp_servers.shared]\ncommand=\"local-command\"\n[mcp_servers.shared.env]\nSECRET=\"local-only\"\n",
    )?;
    let mut project = layers(BTreeMap::new());
    let local = project.resolve(home.path(), "rc_dev", None, &BTreeSet::new(), &defaults())?;
    assert_eq!(
        local.config["mcp_servers.shared"]["environment_id"],
        "local"
    );
    assert!(local.commands.is_empty());
    let disabled = BTreeSet::from(["shared".into()]);
    let excluded = project.resolve(home.path(), "rc_dev", None, &disabled, &defaults())?;
    assert!(!excluded.config.contains_key("mcp_servers.shared"));
    project
        .project
        .servers
        .insert("shared".into(), json!({"command":"remote-command"}));
    let error = project
        .resolve(home.path(), "rc_dev", None, &BTreeSet::new(), &defaults())
        .err()
        .ok_or(ClientError::RemoteResponse)?;
    assert_eq!(error.code(), "MCP_NAME_CONFLICT");
    assert_eq!(error.exit_code(), 2);
    let preferred = project.resolve(
        home.path(),
        "rc_dev",
        Some("local"),
        &BTreeSet::new(),
        &defaults(),
    )?;
    assert!(preferred.commands.is_empty());
    assert_eq!(
        preferred.config["mcp_servers.shared"]["command"],
        "local-command"
    );
    let remote = project.resolve(
        home.path(),
        "rc_dev",
        Some("remote"),
        &BTreeSet::new(),
        &defaults(),
    )?;
    assert_eq!(
        remote.config["mcp_servers.shared"]["environment_id"],
        "rc_dev"
    );
    assert!(!serde_json::to_string(&remote.config)?.contains("local-only"));
    project.project.trusted = false;
    assert!(
        project
            .resolve(
                home.path(),
                "rc_dev",
                Some("remote"),
                &BTreeSet::new(),
                &defaults()
            )?
            .trust
            .require_approval()
            .is_err()
    );
    Ok(())
}

#[test]
fn recovery_resolves_current_local_mcp_without_changing_project_trust() -> Result<()> {
    let home = tempfile::tempdir()?;
    let config = home.path().join("config.toml");
    let project = layers(BTreeMap::from([(
        "remote".into(),
        json!({"command":"remote-command"}),
    )]));
    for (text, expected) in [
        (
            "[mcp_servers.local]\ncommand='before'\n",
            Some(("before", true)),
        ),
        (
            "[mcp_servers.local]\ncommand='after'\n",
            Some(("after", true)),
        ),
        (
            "[mcp_servers.local]\ncommand='after'\nenabled=false\n",
            Some(("after", false)),
        ),
        ("", None),
    ] {
        std::fs::write(&config, text)?;
        let resolved =
            project.resolve(home.path(), "rc_dev", None, &BTreeSet::new(), &defaults())?;
        let actual = resolved.config.get("mcp_servers.local").map(|settings| {
            (
                settings["command"].as_str().unwrap_or_default(),
                settings["enabled"] != false,
            )
        });
        assert_eq!(actual, expected);
        assert_eq!(resolved.commands.len(), 1);
        assert_eq!(resolved.commands[0].argv, ["remote-command"]);
        assert_eq!(
            resolved.config["mcp_servers.remote"]["environment_id"],
            "rc_dev"
        );
    }
    for text in [
        "[mcp_servers",
        "mcp_servers=1",
        "[mcp_servers.local]\ncommand='local-command'\nenvironment_id='another-server'\n",
    ] {
        std::fs::write(&config, text)?;
        assert!(
            project
                .resolve(home.path(), "rc_dev", None, &BTreeSet::new(), &defaults())
                .err()
                .is_some_and(|error| error.code() == "MCP_CONFIGURATION_INVALID")
        );
    }
    Ok(())
}

#[test]
fn trusted_http_has_no_stdio_grant_and_workspace_takes_precedence() -> Result<()> {
    let home = tempfile::tempdir()?;
    std::fs::write(
        home.path().join("config.toml"),
        "[mcp_servers.shared]\ncommand='local'\n",
    )?;
    let mut layers = layers(BTreeMap::from([(
        "shared".into(),
        json!({"url":"https://workspace.example/sse", "bearer_token_env_var":"TOKEN", "required":true}),
    )]));
    layers
        .user
        .servers
        .insert("shared".into(), json!({"command":"shadowed"}));
    layers
        .user
        .servers
        .insert("user".into(), json!({"url":"http://127.0.0.1:8080/mcp"}));
    layers.user.trusted = false;
    let mut routes = defaults();
    routes.mcp.insert("shared".into(), McpRoute::Remote);
    let plan = layers.resolve(home.path(), "rc_dev", None, &BTreeSet::new(), &routes)?;
    assert!(plan.commands.is_empty());
    assert_eq!(plan.trust.user, ["shared", "user"]);
    assert!(plan.trust.project.is_empty());
    assert_eq!(
        plan.config["mcp_servers.shared"]["url"],
        "https://workspace.example/sse"
    );
    assert_eq!(plan.config["mcp_servers.shared"]["required"], true);
    assert_eq!(plan.config["mcp_servers.user"]["required"], false);
    routes.mcp.insert("shared".into(), McpRoute::Off);
    routes.mcp.insert("user".into(), McpRoute::Off);
    let off = layers.resolve(home.path(), "rc_dev", None, &BTreeSet::new(), &routes)?;
    assert!(!off.trust.required());
    assert_eq!(off.config["mcp_servers.shared"], json!({"enabled":false}));
    assert_eq!(off.config["mcp_servers.user"], json!({"enabled":false}));
    for url in [
        "https://user@host.test",
        "http://@host.test",
        "file:///tmp/mcp",
        "https://host.test/\n",
    ] {
        assert!(validate(&json!({"url": url})).is_err());
    }
    Ok(())
}

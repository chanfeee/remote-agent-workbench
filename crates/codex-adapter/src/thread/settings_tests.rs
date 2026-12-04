use super::*;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn binding() -> Result<SessionBinding, serde_json::Error> {
    serde_json::from_value(json!({
        "server_id":"dev", "remote_identity":"installation", "environment_id":"rc_dev",
        "codex_home":"/local/.codex", "codex_version":"0.153.4", "execution_mode":"sandboxed",
        "revision":1, "session":{"id":"thread", "title":"test", "cwd":"/remote/project",
        "created_at":1, "updated_at":1, "archived":false, "state":"idle"}
    }))
}

fn bootstrap() -> Value {
    json!({"approvalPolicy":"on-request", "approvalsReviewer":"user",
        "sandbox":{"type":"workspaceWrite", "writableRoots":["/remote/project"],
        "networkAccess":false, "excludeTmpdirEnvVar":true, "excludeSlashTmp":true}})
}

#[test]
fn recovery_preserves_read_only_policy_and_rejects_unconfirmed_full_access() -> TestResult {
    let read_only = json!({"type":"readOnly", "networkAccess":false});
    let snapshot = json!({"model":"gpt-6-astra", "effort":"low", "serviceTier":null,
        "disabledPluginIds":["fixture.plugin"],
        "sandboxPolicy":read_only, "approvalPolicy":"on-request", "approvalsReviewer":"user"});
    let restored = restore(&snapshot, &binding()?, false, false)?;
    assert_eq!(restored["sandboxPolicy"], read_only);
    assert_eq!(restored["disabledPluginIds"], snapshot["disabledPluginIds"]);
    assert!(restored.get("permissions").is_none());
    assert!(restored.get("serviceTier").is_some_and(Value::is_null));
    let full = json!({"sandboxPolicy":{"type":"dangerFullAccess"}});
    assert!(restore(&full, &binding()?, false, false).is_err());
    let restored = restore(&full, &binding()?, true, false)?;
    assert_eq!(restored["sandboxPolicy"], full["sandboxPolicy"]);
    assert!(restored.get("permissions").is_none());
    assert!(restored.get("disabledPluginIds").is_none());
    Ok(())
}

#[test]
fn recovery_uses_only_legacy_sandbox_for_snapshots_without_a_profile_id() -> TestResult {
    let binding = binding()?;
    let sandbox = json!({"type":"workspaceWrite", "networkAccess":false,
        "writableRoots":["/remote/project/subdir"], "excludeSlashTmp":true,
        "excludeTmpdirEnvVar":true});
    for profile in [Value::Null, json!({}), json!({"id":""})] {
        let snapshot = json!({"sandboxPolicy":sandbox, "activePermissionProfile":profile});
        let restored = restore(&snapshot, &binding, false, false)?;
        assert_eq!(restored["sandboxPolicy"], sandbox);
        assert!(restored.get("permissions").is_none());
    }
    assert!(restore(&json!({}), &binding, false, false).is_err());
    Ok(())
}

#[test]
fn recovery_reselects_builtins_and_leaves_custom_profile_to_native_resume() -> TestResult {
    let binding = binding()?;
    for (id, kind, full) in [
        (":read-only", "readOnly", false),
        (":workspace", "workspaceWrite", false),
        (":danger-full-access", "dangerFullAccess", true),
    ] {
        let snapshot = json!({"sandboxPolicy":{"type":kind},
            "activePermissionProfile":{"id":id, "extends":null}});
        let restored = restore(&snapshot, &binding, full, false)?;
        assert_eq!(restored["permissions"], id);
        assert!(restored.get("sandboxPolicy").is_none());
        if full {
            assert!(restore(&snapshot, &binding, false, false).is_err());
        }
    }
    let mut snapshot = json!({"sandboxPolicy":{"type":"workspaceWrite", "networkAccess":false,
        "writableRoots":["/remote/project/subdir"]}, "model":"custom-model",
        "activePermissionProfile":{"id":"analysis", "extends":":workspace"}});
    let restored = restore(&snapshot, &binding, false, false)?;
    assert_eq!(restored["model"], "custom-model");
    assert!(restored.get("sandboxPolicy").is_none());
    assert!(restored.get("permissions").is_none());

    snapshot["sandboxPolicy"]["writableRoots"] = json!(["/remote/other"]);
    assert!(restore(&snapshot, &binding, false, false).is_err());
    Ok(())
}

#[test]
fn model_changes_preserve_native_fields_and_null_service_tier() -> TestResult {
    let mut params = json!({"threadId":"thread", "model":"gpt-6-astra", "effort":"xhigh",
        "disabledPluginIds":null,
        "serviceTier":null, "collaborationMode":{"mode":"default", "settings":{
        "model":"gpt-6-astra", "reasoning_effort":"xhigh", "developer_instructions":null}}});
    for mode in ["plan", "default"] {
        params["collaborationMode"]["mode"] = json!(mode);
        prepare_thread("thread/settings/update", &mut params, &binding()?, false)?;
    }
    assert!(params.get("serviceTier").is_some_and(Value::is_null));
    assert_eq!(
        params["collaborationMode"]["settings"]["reasoning_effort"],
        "xhigh"
    );
    Ok(())
}

#[test]
fn desktop_preferences_distinguish_standard_from_an_unchanged_tier() -> TestResult {
    use remote_codex_core::session::{SessionEvent, SessionSettings};

    for (input, expected) in [
        (json!({"summary":"detailed"}), None),
        (
            json!({"service_tier":null,"summary":"detailed"}),
            Some(Value::Null),
        ),
        (
            json!({"service_tier":"priority","summary":"detailed"}),
            Some(json!("priority")),
        ),
    ] {
        let options: SessionSettings = serde_json::from_value(input.clone())?;
        assert_eq!(
            serde_json::to_value(&options)?.get("service_tier"),
            input.get("service_tier")
        );
        let mut params = crate::events::settings("thread", options);
        assert_eq!(params.get("serviceTier"), expected.as_ref());
        assert_eq!(params["summary"], "detailed");
        prepare_thread("thread/settings/update", &mut params, &binding()?, false)?;
    }
    let event = json!({"method":"thread/settings/updated","params":{"threadId":"thread",
        "threadSettings":{"serviceTier":"priority","summary":"detailed"}}});
    let Some(SessionEvent::SettingsChanged { settings }) =
        crate::events::session_event(&event, "thread")
    else {
        return Err("missing settings event".into());
    };
    assert_eq!(settings.service_tier.as_deref(), Some("priority"));
    assert_eq!(settings.summary.as_deref(), Some("detailed"));
    Ok(())
}

#[test]
fn thread_updates_cannot_rebind_or_expand_execution_authority() -> TestResult {
    for (key, value) in [
        ("cwd", json!("/local/project")),
        ("permissions", json!("full-access")),
        ("environments", json!([{"environmentId":"local"}])),
        ("threadId", json!("another-thread")),
    ] {
        let mut params = json!({"threadId":"thread", "model":"gpt-6-astra"});
        params[key] = value;
        assert!(
            prepare_thread("thread/settings/update", &mut params, &binding()?, false).is_err(),
            "{key}"
        );
    }
    let mut current = bootstrap();
    current["threadId"] = json!("thread");
    current["cwd"] = json!("/remote/project");
    current["sandboxPolicy"] = current
        .as_object_mut()
        .ok_or("expected object")?
        .remove("sandbox")
        .ok_or("expected sandbox")?;
    prepare_thread("thread/settings/update", &mut current, &binding()?, false)?;
    Ok(())
}

#[test]
fn running_turn_settings_allow_model_preferences_but_not_thread_only_fields() -> TestResult {
    let mut params =
        json!({"threadId":"thread", "turnId":"turn", "model":"gpt-6-astra", "effort":"high"});
    prepare_thread("turn/settings/update", &mut params, &binding()?, false)?;
    params["collaborationMode"] = json!({"mode":"plan"});
    assert!(prepare_thread("turn/settings/update", &mut params, &binding()?, false).is_err());
    Ok(())
}

#[test]
fn defaults_target_local_codex_and_preserve_optimistic_version() -> TestResult {
    let mut params = json!({"edits":[
        {"keyPath":"model", "value":"gpt-6-astra", "mergeStrategy":"replace"},
        {"keyPath":"daybreak", "value":true, "mergeStrategy":"replace"},
        {"keyPath":"profiles.work.daybreak", "value":false, "mergeStrategy":"replace"},
        {"keyPath":"model_reasoning_effort", "value":"xhigh", "mergeStrategy":"replace"},
        {"keyPath":"profiles.work.service_tier", "value":null, "mergeStrategy":"upsert"},
        {"keyPath":"agents.default_subagent_model", "value":"gpt-6-astra", "mergeStrategy":"replace"},
        {"keyPath":"agents.default_subagent_reasoning_effort", "value":"low", "mergeStrategy":"replace"},
        {"keyPath":"profiles.work.agents.default_subagent_model", "value":"gpt-6-astra", "mergeStrategy":"replace"},
        {"keyPath":"profiles.work.agents.default_subagent_reasoning_effort", "value":"high", "mergeStrategy":"replace"}
    ], "expectedVersion":"original-version", "filePath":null, "reloadUserConfig":true});
    let edits = params["edits"].clone();
    prepare_config("config/batchWrite", &mut params, &binding()?, false)?;
    assert_eq!(params["edits"], edits);
    assert_eq!(
        params["filePath"].as_str(),
        Path::new("/local/.codex").join("config.toml").to_str()
    );
    assert_eq!(params["expectedVersion"], "original-version");
    assert_eq!(params["reloadUserConfig"], false);
    Ok(())
}

#[test]
fn config_batches_reject_unsafe_edits_before_any_forwarding() -> TestResult {
    for key in [
        "daybreak",
        "profiles.work.daybreak",
        "sandbox_mode",
        "mcp_servers.local.command",
        "environments",
        "profiles.work",
        "profiles.work.sandbox_mode",
        "model.extra",
        "agents.max_threads",
        "profiles.work.agents.max_threads",
    ] {
        let mut params = json!({"edits":[
            {"keyPath":"model", "value":"gpt-6-astra", "mergeStrategy":"replace"},
            {"keyPath":key, "value":"unsafe", "mergeStrategy":"replace"}
        ]});
        let before = params.clone();
        assert!(
            prepare_config("config/batchWrite", &mut params, &binding()?, false).is_err(),
            "{key}"
        );
        assert_eq!(params, before);
    }
    Ok(())
}

#[test]
fn single_writes_validate_file_and_value_type() -> TestResult {
    let valid = json!({"keyPath":"model", "value":"gpt-6-astra", "mergeStrategy":"replace"});
    let mut params = valid.clone();
    prepare_config("config/value/write", &mut params, &binding()?, false)?;
    for (key, value) in [
        ("filePath", json!("/remote/project/.codex/config.toml")),
        ("value", json!(true)),
        ("value", json!({"sandbox_mode":"danger-full-access"})),
        ("mergeStrategy", json!("unknown")),
        ("expectedVersion", json!(false)),
    ] {
        let mut params = valid.clone();
        params[key] = value;
        assert!(prepare_config("config/value/write", &mut params, &binding()?, false).is_err());
    }
    Ok(())
}

#[test]
fn native_approve_for_me_preset_is_allowed_without_rebinding() -> TestResult {
    // Native TUI sends unset fields too, including disabledPluginIds.
    let mut params = json!({"threadId":"thread", "disabledPluginIds":null, "cwd":null,
        "approvalPolicy":"on-request", "approvalsReviewer":"auto_review",
        "sandboxPolicy":null, "permissions":":workspace", "model":null, "effort":null,
        "summary":null, "collaborationMode":null, "multiAgentMode":null, "personality":null});
    prepare_thread("thread/settings/update", &mut params, &binding()?, false)?;
    let mut turn = params.clone();
    turn["cwd"] = json!("/local/incorrect");
    crate::thread::binding::turn_params(&mut turn, &binding()?, false);
    assert_eq!(turn["cwd"], "/remote/project");
    assert_eq!(turn["permissions"], ":workspace");
    assert_eq!(turn["approvalsReviewer"], "auto_review");
    assert!(turn["sandboxPolicy"].is_null());
    crate::thread::execution_policy::validate(&turn, &binding()?, false)?;
    Ok(())
}

#[test]
fn full_access_selection_requires_separate_execution_authorization() -> TestResult {
    let mut params = json!({"threadId":"thread", "permissions":":danger-full-access",
        "approvalPolicy":"never", "approvalsReviewer":"user"});
    prepare_thread("thread/settings/update", &mut params, &binding()?, false)?;
    assert!(crate::thread::execution_policy::validate(&params, &binding()?, false).is_err());
    crate::thread::execution_policy::validate(&params, &binding()?, true)?;
    let mut trusted = binding()?;
    trusted.execution_mode = "unrestricted".into();
    prepare_thread("thread/settings/update", &mut params, &trusted, false)?;
    let mut turn = params.clone();
    crate::thread::binding::turn_params(&mut turn, &trusted, false);
    assert_eq!(turn["approvalPolicy"], "never");
    Ok(())
}

#[test]
fn sandboxed_ceiling_rejects_extra_roots_network_and_external_sandbox() -> TestResult {
    for sandbox in [
        json!({"type":"workspaceWrite", "networkAccess":true}),
        json!({"type":"workspaceWrite", "writableRoots":["/remote/project/../other"]}),
        json!({"type":"workspaceWrite", "writableRoots":["/remote/other"]}),
        json!({"type":"externalSandbox"}),
    ] {
        assert!(
            crate::thread::execution_policy::validate(
                &json!({"sandboxPolicy":sandbox}),
                &binding()?,
                false
            )
            .is_err()
        );
    }
    Ok(())
}

#[test]
fn windows_rewrites_preserve_directory_lock_and_sandbox_boundary() -> TestResult {
    use super::execution_policy::validate_for_platform;

    let mut bound = binding()?;
    let mut params = json!({
        "threadId": "thread", "cwd": r"\\?\C:\remote\project",
        "sandboxPolicy": {"type":"workspaceWrite", "writableRoots":[r"C:\remote\project", r"\remote\project\sub"]},
    });
    validate_for_platform(&params, &bound, false, true)?;
    assert!(validate_for_platform(&params, &bound, false, false).is_err());
    let roots = json!(["/remote/project", "/remote/project/sub"]);
    let mut settings = params.clone();
    prepare_thread("thread/settings/update", &mut settings, &bound, true)?;
    assert_eq!(settings["cwd"], bound.session.cwd);
    assert_eq!(settings["sandboxPolicy"]["writableRoots"], roots);
    let mut turn = params.clone();
    crate::thread::binding::turn_params(&mut turn, &bound, true);
    validate_for_platform(&turn, &bound, false, false)?;
    assert_eq!(turn["sandboxPolicy"]["writableRoots"], roots);
    let restored = restore(&params, &bound, false, true)?;
    assert_eq!(restored["sandboxPolicy"]["writableRoots"], roots);

    for cwd in [
        r"C:\remote\other",
        r"C:\Remote\project",
        r"C:\remote\project\..\project",
    ] {
        params["cwd"] = json!(cwd);
        let result = validate_for_platform(&params, &bound, false, true);
        assert!(matches!(result, Err(fault) if fault.code == "WORKSPACE_SETTINGS_LOCKED"));
    }
    params["cwd"] = json!("C:/remote/project");
    for root in [
        r"C:\remote\other",
        r"C:\Remote\project",
        r"C:\remote\project-other",
        r"C:\remote\project\..\other",
        r"\\server\share",
        r"\\?\UNC\server\share",
        "C:relative",
    ] {
        params["sandboxPolicy"]["writableRoots"] = json!([root]);
        let result = validate_for_platform(&params, &bound, false, true);
        assert!(matches!(result, Err(fault) if fault.code == "EXECUTION_PERMISSION_LIMIT"));
    }
    params["sandboxPolicy"]["writableRoots"] = json!([r"C:\remote\project\..\other"]);
    assert!(validate_for_platform(&params, &bound, true, true).is_err());

    bound.session.cwd = "/".into();
    params["cwd"] = json!(r"C:\");
    params["sandboxPolicy"]["writableRoots"] = json!([r"\\?\C:\"]);
    validate_for_platform(&params, &bound, false, true)?;
    Ok(())
}

#[test]
fn reviewer_preferences_can_be_saved_and_invalid_reviewers_are_rejected() -> TestResult {
    for reviewer in [json!("user"), json!("auto_review"), Value::Null] {
        let mut params = json!({"edits":[{"keyPath":"approvals_reviewer", "value":reviewer, "mergeStrategy":"replace"}], "reloadUserConfig":true});
        prepare_config("config/batchWrite", &mut params, &binding()?, false)?;
        assert_eq!(params["reloadUserConfig"], false);
    }
    let mut params =
        json!({"keyPath":"approvals_reviewer", "value":"anyone", "mergeStrategy":"replace"});
    assert!(prepare_config("config/value/write", &mut params, &binding()?, false).is_err());
    Ok(())
}

#[test]
fn project_trust_is_limited_to_the_bound_workspace_and_valid_choices() -> TestResult {
    let mut bound = binding()?;
    bound.session.cwd = r#"/remote/a.b/"quoted"\name"#.into();
    let key = r#"projects."/remote/a.b/\"quoted\"\\name".trust_level"#;
    for value in [json!("trusted"), json!("untrusted")] {
        let mut params = json!({"keyPath":key,"value":value,"mergeStrategy":"upsert"});
        prepare_config("config/value/write", &mut params, &bound, false)?;
        assert_eq!(params["keyPath"], key);
        assert_eq!(
            params["filePath"].as_str(),
            Path::new("/local/.codex").join("config.toml").to_str()
        );
    }
    for (key, value) in [
        (key, Value::Null),
        (key, json!("anything")),
        (key, json!({"trust_level":"trusted"})),
        (r#"projects."/remote/other".trust_level"#, json!("trusted")),
        (r#"projects."/remote".trust_level"#, json!("trusted")),
        (
            "projects",
            json!({"/remote/other":{"trust_level":"trusted"}}),
        ),
    ] {
        let mut params = json!({"edits":[
            {"keyPath":"model","value":"gpt-6-astra","mergeStrategy":"replace"},
            {"keyPath":key,"value":value,"mergeStrategy":"upsert"}
        ]});
        let before = params.clone();
        assert!(prepare_config("config/batchWrite", &mut params, &bound, false).is_err());
        assert_eq!(params, before);
    }
    Ok(())
}

#[test]
fn windows_project_trust_requires_the_same_quoted_workspace() -> TestResult {
    let edit = |path| {
        json!({"keyPath":format!("projects.{}.trust_level", json!(path)),
            "value":"trusted","mergeStrategy":"upsert"})
    };
    let mut bound = binding()?;
    let cwd = "/remote/a.b/project";
    bound.session.cwd = cwd.into();
    let equivalent = edit(r"\\?\C:\remote\a.b\project");
    let canonical = edit(cwd);
    let mut single = equivalent.clone();
    assert!(prepare_config("config/value/write", &mut single, &bound, false).is_err());
    prepare_config("config/value/write", &mut single, &bound, true)?;
    assert_eq!(single["keyPath"], canonical["keyPath"]);
    let mut batch = json!({"edits": [equivalent]});
    prepare_config("config/batchWrite", &mut batch, &bound, true)?;
    assert_eq!(batch["edits"], json!([canonical]));
    for other in [
        r"C:\Remote\a.b\project",
        r"C:\remote\a.b\project\..\project",
        r"C:\remote\a.b\other",
    ] {
        assert!(validate_edit(&mut edit(other), cwd, true).is_err());
    }
    let literal = r#"/remote/a.b/"quoted"\name"#;
    validate_edit(&mut edit(literal), literal, true)?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires REMOTE_CODEX_TEST_BINARY; temporary Codex home, no model turn"]
async fn native_project_trust_survives_restart_without_changing_execution_defaults() -> TestResult {
    use crate::engine::Engine;
    let program = crate::program::Launch::new(std::env::var("REMOTE_CODEX_TEST_BINARY")?);
    let home = tempfile::tempdir()?;
    let mut bound = binding()?;
    bound.codex_home = home.path().to_str().ok_or("invalid test path")?.into();
    std::fs::write(
        home.path().join("config.toml"),
        "sandbox_mode=\"read-only\"\n",
    )?;
    let (engine, _) = Engine::local(&program, home.path()).await?;
    let result = async {
        let mut params = json!({"edits":[{
            "keyPath":"projects.\"/remote/project\".trust_level",
            "value":"trusted","mergeStrategy":"upsert"
        }],"reloadUserConfig":true});
        prepare_config("config/batchWrite", &mut params, &bound, false)?;
        assert_eq!(params["reloadUserConfig"], false);
        engine.call("config/batchWrite", params).await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    }
    .await;
    engine.shutdown().await;
    result?;
    let (reopened, _) = Engine::local(&program, home.path()).await?;
    let config = reopened
        .call("config/read", json!({"includeLayers":false}))
        .await;
    reopened.shutdown().await;
    let config = config?;
    assert_eq!(
        config["config"]["projects"]["/remote/project"]["trust_level"],
        "trusted"
    );
    assert_eq!(config["config"]["sandbox_mode"], "read-only");
    Ok(())
}

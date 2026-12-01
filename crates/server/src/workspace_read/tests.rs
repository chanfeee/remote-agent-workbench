use super::*;

#[test]
fn reserved_launch_requires_bound_nonce_and_native_stdio_shape() -> Result<()> {
    let binding = LaunchBinding {
        root: "/bound".into(),
        nonce: uuid::Uuid::new_v4().to_string(),
        device: 5,
        inode: 6,
    };
    let request = json!({"id":1,"method":"process/start","params":{
        "argv":binding.command().argv,"cwd":"file:///bound","processId":"mcp-stdio-1",
        "env":{},"tty":false,"pipeStdin":true
    }});
    let rewritten =
        LaunchBinding::authorize(Some(&binding), &request, false)?.ok_or_else(unavailable)?;
    assert_eq!(
        rewritten["params"]["argv"][0],
        format!("/proc/{}/exe", std::process::id())
    );
    assert_eq!(rewritten["params"]["argv"][1], "workspace-read-helper");
    assert_eq!(rewritten["params"]["argv"][2], "/bound");
    assert_eq!(rewritten["params"]["argv"][3], "5");
    assert_eq!(rewritten["params"]["argv"][4], "6");
    assert!(!rewritten.to_string().contains(&binding.nonce));
    assert!(LaunchBinding::authorize(None, &request, false).is_err());
    assert!(LaunchBinding::authorize(Some(&binding), &request, true).is_err());

    for (field, value) in [
        ("argv", json!([AGENT_WORKSPACE_READ_COMMAND, "guessed"])),
        ("cwd", json!("file:///other")),
        ("processId", json!("exec-command")),
        ("metadata", json!({"toolCallId":"model-tool-call"})),
        ("tty", json!(true)),
        ("env", json!({"LD_PRELOAD":"user-library"})),
        ("sandbox", json!({"permissions":{"type":"disabled"}})),
    ] {
        let mut invalid = request.clone();
        invalid["params"][field] = value;
        assert!(
            LaunchBinding::authorize(Some(&binding), &invalid, false).is_err(),
            "{field}"
        );
    }
    let mut shell = request;
    shell["params"]["argv"] = json!(["/bin/sh", "-c", AGENT_WORKSPACE_READ_COMMAND]);
    assert!(LaunchBinding::authorize(Some(&binding), &shell, false)?.is_none());
    Ok(())
}

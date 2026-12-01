use remote_codex_adapter::{events, interactions};
use remote_codex_core::desktop::{InteractionAnswer, InteractionDecision};
use serde_json::{Value, json};

fn permission_request() -> Value {
    json!({
        "id": 42,
        "method": "item/permissions/requestApproval",
        "params": {
            "threadId": "child",
            "turnId": "fixture-turn",
            "itemId": "fixture-item",
            "startedAtMs": 1000,
            "reason": "Read the fixture inputs and record the totals.",
            "cwd": "/fixture/project",
            "environmentId": "fixture-worker",
            "permissions": {
                "fileSystem": {
                    "entries": [
                        {"access":"read","path":{"type":"path","path":"/fixture/inputs"}},
                        {"access":"write","path":{"type":"special","value":{"kind":"project_roots","subpath":"reports"}}},
                        {"access":"deny","path":{"type":"glob_pattern","pattern":"**/*.tmp"}}
                    ],
                    "globScanMaxDepth": 4
                },
                "network": {"enabled":false,"futureScope":{"secret":"fixture-secret"}}
            }
        }
    })
}

#[test]
fn projects_the_native_permission_request_with_its_child_and_scoped_id()
-> Result<(), Box<dyn std::error::Error>> {
    let mut request = permission_request();
    request["id"] = json!("rc:8:42");
    let event = events::session_event(&request, "parent").ok_or("missing permission prompt")?;
    let projected = serde_json::to_value(event)?;
    assert_eq!(
        projected,
        json!({
            "type": "interaction_requested",
            "request_id": "\"rc:8:42\"",
            "thread_id": "child",
            "subagent": true,
            "interaction": {
                "kind": "permissions",
                "reason": "Read the fixture inputs and record the totals.",
                "cwd": "/fixture/project",
                "environment": "fixture-worker",
                "filesystem": [
                    {"access":"read","kind":"path","target":"/fixture/inputs"},
                    {"access":"write","kind":"special","target":"project_roots (reports)"},
                    {"access":"deny","kind":"glob","target":"**/*.tmp"}
                ],
                "filesystem_omitted": 0,
                "glob_scan_max_depth": "4",
                "network": "disabled",
                "network_scope_unrecognized": true,
                "unrecognized": false
            }
        })
    );
    let resolved = json!({
        "method":"serverRequest/resolved",
        "params":{"threadId":"child","requestId":request["id"]}
    });
    assert_eq!(
        serde_json::to_value(events::session_event(&resolved, "parent"))?,
        json!({"type":"interaction_resolved","request_id":projected["request_id"]})
    );
    Ok(())
}

#[test]
fn summarizes_unknown_permissions_and_preserves_legacy_paths_and_network_states()
-> Result<(), Box<dyn std::error::Error>> {
    let mut request = permission_request();
    request["params"]["reason"] = json!("Fixture request with api_key=fixture-secret");
    request["params"]["permissions"] = json!({
        "fileSystem":{
            "read":["/fixture/read 1"],
            "write":["/fixture/write"],
            "entries":[
                {"access":"future","path":{"type":"future","credentials":"fixture-secret"}},
                {"access":"deny","path":{"type":"special","value":{"kind":"unknown","path":"fixture-secret"}}},
                {"access":"read","path":{"type":"special","value":{"kind":"root"}}}
            ],
            "futureScope":{"credential":"fixture-secret"}
        },
        "network":{"enabled":"fixture-secret"}
    });
    let projected = serde_json::to_value(interactions::project(&request))?;
    assert_eq!(projected["reason"], "[redacted]");
    assert_eq!(projected["network"], "unrecognized");
    assert_eq!(projected["unrecognized"], true);
    assert_eq!(
        projected["filesystem"],
        json!([
            {"access":"unrecognized","kind":"unrecognized","target":null},
            {"access":"deny","kind":"special","target":null},
            {"access":"read","kind":"special","target":"root"},
            {"access":"read","kind":"path","target":"/fixture/read 1"},
            {"access":"write","kind":"path","target":"/fixture/write"}
        ])
    );
    assert!(!projected.to_string().contains("fixture-secret"));

    for (network, expected) in [
        (json!(null), "absent"),
        (json!({}), "unspecified"),
        (json!({"enabled":null}), "unspecified"),
        (json!({"enabled":true}), "enabled"),
        (json!({"enabled":false}), "disabled"),
    ] {
        request["params"]["permissions"]["network"] = network;
        let projected = serde_json::to_value(interactions::project(&request))?;
        assert_eq!(projected["network"], expected);
    }
    Ok(())
}

#[test]
fn sends_only_an_empty_turn_grant_for_explicit_denial_or_cancellation()
-> Result<(), Box<dyn std::error::Error>> {
    let mut request = permission_request();
    for id in [json!(42), json!("rc:8:42")] {
        request["id"] = id;
        for action in [InteractionDecision::Decline, InteractionDecision::Cancel] {
            assert_eq!(
                interactions::answer(
                    &request,
                    InteractionAnswer {
                        action,
                        values: [("scope".into(), "session".into())].into(),
                    },
                )?,
                json!({"id":request["id"],"result":{"permissions":{},"scope":"turn"}})
            );
        }
    }
    assert!(matches!(
        interactions::answer(
            &request,
            InteractionAnswer {
                action: InteractionDecision::Accept,
                values: Default::default(),
            },
        ),
        Err(error) if error.code == "UNSUPPORTED_PERMISSION_GRANT"
    ));
    Ok(())
}

#[test]
fn counts_omitted_entries_and_bounds_text_in_the_desktop_summary()
-> Result<(), Box<dyn std::error::Error>> {
    let mut request = permission_request();
    request["params"]["reason"] = json!("a".repeat(1025));
    let paths: Vec<_> = (0..130).map(|index| format!("/fixture/{index}")).collect();
    request["params"]["permissions"] =
        json!({"fileSystem":{"read":paths,"write":["/fixture/other"]}});
    let projected = serde_json::to_value(interactions::project(&request))?;
    assert_eq!(projected["reason"], "[omitted: text too long]");
    assert_eq!(projected["filesystem"].as_array().map(Vec::len), Some(128));
    assert_eq!(projected["filesystem_omitted"], 3);
    Ok(())
}

use super::*;
use serde_json::json;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn notification(action: Value) -> Value {
    json!({
        "method":"item/autoApprovalReview/completed",
        "params":{
            "threadId":"thread-1",
            "turnId":"turn-1",
            "reviewId":"review-1",
            "targetItemId":"item-1",
            "decisionSource":"auto_review",
            "review":{
                "status":"denied",
                "riskLevel":"high",
                "userAuthorization":"required",
                "rationale":"The fixture action was denied."
            },
            "action":action
        }
    })
}

#[test]
fn converts_only_real_completed_same_thread_denials_and_known_fields() -> TestResult {
    let accepted = notification(json!({
        "type":"command","source":"unifiedExec","command":"printf fixture","cwd":"/tmp"
    }));
    let denial = completed_denial(&accepted, "thread-1", 42).ok_or("expected valid denial")?;
    assert_eq!(denial.summary.review_id, "review-1");
    assert_eq!(denial.summary.target_item_id, "item-1");
    assert_eq!(denial.summary.turn_id, "turn-1");
    assert_eq!(denial.summary.action_kind, "command");
    assert_eq!(
        denial.event["action"],
        json!({"type":"command","source":"unified_exec","command":"printf fixture","cwd":"/tmp"})
    );
    assert_eq!(denial.event["status"], "denied");

    let mut wrong_thread = accepted.clone();
    wrong_thread["params"]["threadId"] = json!("thread-2");
    assert!(completed_denial(&wrong_thread, "thread-1", 42).is_none());
    wrong_thread = accepted.clone();
    wrong_thread["method"] = json!("item/autoApprovalReview/started");
    assert!(completed_denial(&wrong_thread, "thread-1", 42).is_none());
    wrong_thread = accepted.clone();
    wrong_thread["params"]["review"]["status"] = json!("approved");
    assert!(completed_denial(&wrong_thread, "thread-1", 42).is_none());
    wrong_thread =
        notification(json!({"type":"command","source":"unknown","command":"x","cwd":"/tmp"}));
    assert!(completed_denial(&wrong_thread, "thread-1", 42).is_none());
    wrong_thread = notification(json!({"type":"unknown"}));
    assert!(completed_denial(&wrong_thread, "thread-1", 42).is_none());
    Ok(())
}

#[test]
fn preserves_official_normalization_for_each_supported_action() -> TestResult {
    let cases = [
        (
            json!({"type":"execve","source":"shell","program":"printf","argv":["fixture"],"cwd":"/tmp"}),
            json!({"type":"execve","source":"shell","program":"printf","argv":["fixture"],"cwd":"/tmp"}),
        ),
        (
            json!({"type":"writeStdin","approvalId":"approval-1","processId":7,"stdin":"yes\n","cwd":"/tmp"}),
            json!({"type":"write_stdin","approval_id":"approval-1","process_id":7,"stdin":"yes\n","cwd":"/tmp"}),
        ),
        (
            json!({"type":"applyPatch","cwd":"/tmp","files":[{"path":"fixture.txt","diff":"+fixture"}]}),
            json!({"type":"apply_patch","cwd":"/tmp","files":[{"path":"fixture.txt","diff":"+fixture"}]}),
        ),
        (
            json!({"type":"networkAccess","target":"registry","host":"example.test","protocol":"socks5Tcp","port":1080}),
            json!({"type":"network_access","target":"registry","host":"example.test","protocol":"socks5_tcp","port":1080}),
        ),
        (
            json!({"type":"mcpToolCall","server":"fixture","toolName":"read","connectorId":null,"connectorName":"Fixture","toolTitle":"Read fixture"}),
            json!({"type":"mcp_tool_call","server":"fixture","tool_name":"read","connector_id":null,"connector_name":"Fixture","tool_title":"Read fixture"}),
        ),
        (
            json!({"type":"requestPermissions","reason":"fixture","permissions":{"network":false,"fileSystem":{"read":true}}}),
            json!({"type":"request_permissions","reason":"fixture","permissions":{"network":false,"file_system":{"read":true}}}),
        ),
    ];
    for (input, expected) in cases {
        let parsed =
            completed_denial(&notification(input), "thread-1", 42).ok_or("expected action")?;
        assert_eq!(parsed.event["action"], expected);
    }
    assert!(completed_denial(
        &notification(json!({"type":"networkAccess","target":"x","host":"example.test","protocol":"unknown","port":1})),
        "thread-1",
        42
    )
    .is_none());
    Ok(())
}

#[test]
fn pending_denials_are_bounded_recent_and_consumed_once() -> TestResult {
    let mut reviews = DeniedReviews::default();
    for index in 0..MAX_PENDING_DENIALS + 2 {
        let mut raw = notification(
            json!({"type":"command","source":"shell","command":"printf fixture","cwd":"/tmp"}),
        );
        raw["params"]["reviewId"] = json!(format!("review-{index}"));
        let item = completed_denial(&raw, "thread-1", index as i64).ok_or("expected denial")?;
        reviews.observe(item);
    }
    let listed = reviews.list();
    assert_eq!(listed.len(), MAX_PENDING_DENIALS);
    assert_eq!(
        listed.first().map(|item| item.review_id.as_str()),
        Some("review-2")
    );
    assert!(reviews.take("review-2").is_ok());
    assert!(reviews.take("review-2").is_err());

    let raw = notification(
        json!({"type":"command","source":"shell","command":"printf fixture","cwd":"/tmp"}),
    );
    let item = completed_denial(&raw, "thread-1", 42).ok_or("expected denial")?;
    reviews.observe(item);
    reviews.prune(Instant::now() + DENIAL_TTL);
    assert!(reviews.list().is_empty());
    Ok(())
}

use super::*;

fn message(text: &str, complete: bool) -> SessionEvent {
    SessionEvent::Message {
        item_id: "item".into(),
        turn_id: "turn".into(),
        phase: None,
        text: text.into(),
        complete,
        delivery: None,
        questions: vec![],
    }
}

#[test]
fn first_text_and_barriers_flush_immediately_and_deltas_coalesce()
-> Result<(), Box<dyn std::error::Error>> {
    let now = Instant::now();
    let mut replay = Replay::default();
    replay.push(message("a", false), now)?;
    assert!(matches!(
        replay.next(0, now),
        Next::Batch {
            first: 1,
            last: 1,
            ..
        }
    ));
    replay.push(message("b", false), now)?;
    replay.push(message("c", false), now)?;
    assert!(matches!(replay.next(1, now), Next::Wait(until) if until == now + FLUSH));
    let Next::Batch {
        entries,
        first: 2,
        last: 3,
    } = replay.next(1, now + FLUSH)
    else {
        return Err("expected timed flush".into());
    };
    assert!(matches!(&entries[..], [SessionEvent::Message { text, .. }] if text == "bc"));
    replay.push(message("abc", true), now)?;
    let Next::Batch {
        entries,
        first: 2,
        last: 4,
    } = replay.next(1, now)
    else {
        return Err("expected immediate barrier".into());
    };
    assert!(
        matches!(&entries[..], [SessionEvent::Message { text, complete: false, .. },
        SessionEvent::Message { complete: true, .. }] if text == "bc")
    );
    Ok(())
}

#[test]
fn overflowing_replay_preserves_unacknowledged_controls() -> serde_json::Result<()> {
    let now = Instant::now();
    let mut replay = Replay::default();
    replay.push(
        SessionEvent::InteractionResolved {
            request_id: "approval".into(),
        },
        now,
    )?;
    for _ in 0..MAX_ENTRIES {
        replay.push(message("chunk", false), now)?;
    }
    assert!(matches!(replay.next(0, now), Next::Checkpoint));
    assert!(matches!(replay.next(1, now), Next::Batch { first: 2, .. }));
    assert_eq!(replay.controls().len(), 1);
    replay.acknowledge(1);
    assert!(replay.controls().is_empty());
    Ok(())
}

#[test]
fn session_updates_coalesce_to_the_latest() -> serde_json::Result<()> {
    use remote_codex_client::application::Session;
    let now = Instant::now();
    let mut replay = Replay::default();
    for title in ["before", "after"] {
        replay.push(
            SessionEvent::SessionUpdated {
                session: Session {
                    id: "session".into(),
                    title: title.into(),
                    cwd: "/workspace".into(),
                    created_at: 0,
                    updated_at: 1,
                    archived: false,
                    state: "idle".into(),
                },
            },
            now,
        )?;
    }
    replay.acknowledge(1);
    assert!(
        matches!(replay.controls().as_slice(), [SessionEvent::SessionUpdated { session }] if session.title == "after")
    );
    assert_eq!(
        replay.control_bytes + 1,
        serde_json::to_vec(&replay.controls())?.len()
    );
    replay.acknowledge(2);
    assert_eq!(replay.control_bytes, 0);
    Ok(())
}

#[test]
fn resolution_removes_only_matching_pending_prompts() -> serde_json::Result<()> {
    use remote_codex_client::application::Interaction;
    let now = Instant::now();
    let mut replay = Replay::default();
    for request_id in ["same", "other"] {
        replay.push(
            SessionEvent::ApprovalRequested {
                request_id: request_id.into(),
                description: "Review".into(),
                thread_id: None,
                subagent: false,
            },
            now,
        )?;
    }
    replay.push(
        SessionEvent::InteractionRequested {
            request_id: "same".into(),
            interaction: Interaction::Questions { fields: vec![] },
            thread_id: None,
            subagent: false,
        },
        now,
    )?;
    replay.push(
        SessionEvent::InteractionResolved {
            request_id: "same".into(),
        },
        now,
    )?;
    assert!(
        matches!(replay.controls().as_slice(), [SessionEvent::ApprovalRequested { request_id: other, .. }, SessionEvent::InteractionResolved { request_id }] if other == "other" && request_id == "same")
    );
    assert_eq!(
        replay.control_bytes + 1,
        serde_json::to_vec(&replay.controls())?.len()
    );
    Ok(())
}

#[test]
fn controls_evict_oldest_entries_to_fit_both_budgets_and_keep_close() -> serde_json::Result<()>
{
    let now = Instant::now();
    let mut replay = Replay::default();
    replay.push(
        SessionEvent::Closed {
            reason: Some("x".repeat(MAX_CONTROL_BYTES)),
        },
        now,
    )?;
    for index in 0..MAX_CONTROL_ENTRIES {
        replay.push(
            SessionEvent::InteractionResolved {
                request_id: index.to_string(),
            },
            now,
        )?;
    }
    assert_eq!(replay.controls.len(), MAX_CONTROL_ENTRIES);
    assert!(matches!(
        replay.controls[0].event,
        SessionEvent::Closed { .. }
    ));
    assert!(
        matches!(&replay.controls[1].event, SessionEvent::InteractionResolved { request_id } if request_id == "1")
    );

    for index in 0..3 {
        replay.push(
            SessionEvent::ApprovalRequested {
                request_id: index.to_string(),
                description: "x".repeat(MAX_CONTROL_BYTES / 3),
                thread_id: None,
                subagent: false,
            },
            now,
        )?;
    }
    let controls = replay.controls();
    assert!(matches!(
        controls.first(),
        Some(SessionEvent::Closed { .. })
    ));
    assert!(
        matches!(controls.last(), Some(SessionEvent::ApprovalRequested { request_id, .. }) if request_id == "2")
    );
    assert_eq!(
        controls
            .iter()
            .filter(|event| matches!(event, SessionEvent::ApprovalRequested { .. }))
            .count(),
        2
    );
    let bytes = serde_json::to_vec(&controls)?.len();
    assert_eq!(replay.control_bytes + 1, bytes);
    assert!(bytes <= MAX_CONTROL_BYTES);
    replay.acknowledge(replay.through);
    assert_eq!(replay.control_bytes, 0);
    assert!(replay.controls().is_empty());
    Ok(())
}

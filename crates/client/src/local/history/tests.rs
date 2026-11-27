use super::*;
use std::{cell::Cell, future::pending};

#[tokio::test]
async fn draft_returns_its_own_session_without_reader_or_store() -> Result<()> {
    let session = Session {
        id: "draft".into(),
        title: "New session".into(),
        cwd: "/workspace".into(),
        created_at: 0,
        updated_at: 0,
        archived: false,
        state: "idle".into(),
    };
    let page = session_page(&session, false, async {
        Err(ClientError::Argument("draft accessed persisted history"))
    })
    .await?;
    assert_eq!(page.session.id, session.id);
    assert!(page.turns.is_empty());
    assert!(page.next_cursor.is_none());
    Ok(())
}

#[tokio::test]
async fn discards_history_and_output_crossing_generation_or_revision_changes() {
    let initial = HistoryFence {
        generation: 1,
        revision: 2,
    };
    for changed in [
        HistoryFence {
            generation: 2,
            ..initial
        },
        HistoryFence {
            revision: 3,
            ..initial
        },
    ] {
        let current = Cell::new(initial);
        let result = fenced_read(initial, || Ok(current.get()), pending(), async {
            current.set(changed);
            Ok("obsolete content")
        })
        .await;
        assert!(
            matches!(&result, Err(error) if error.code() == "HISTORY_READ_STALE" && error.retryable()),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn owner_cancellation_drops_the_read_before_another_rpc() {
    let fence = HistoryFence {
        generation: 1,
        revision: 2,
    };
    let (closed, mut receiver) = watch::channel(false);
    let result: Result<()> = fenced_read(
        fence,
        || Ok(fence),
        async {
            let _ = receiver.changed().await;
        },
        async {
            closed.send_replace(true);
            tokio::task::yield_now().await;
            Err(ClientError::Argument("dependent request ran after close"))
        },
    )
    .await;
    assert!(
        matches!(&result, Err(error) if error.code() == "HISTORY_READ_STALE"),
        "{result:?}"
    );
}

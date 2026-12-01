use super::*;
use crate::connection::SshEndpoint;
use serde_json::json;
use sqlx::{Connection, sqlite::SqliteConnectOptions};
use std::path::Path;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

async fn setup(root: &Path) -> Result<(LocalStore, String)> {
    let store = LocalStore::open(&root.join("state")).await?;
    let server = store
        .save_connection(&SshEndpoint::parse("example.invalid", None)?, Some("dev"))
        .await?;
    Ok((store, server.id))
}

fn change(path: &str, text: &str) -> FileChange {
    FileChange {
        path: path.into(),
        diff: format!("--- a/{path}\n+++ b/{path}\n@@ -1,1 +1,1 @@\n-old\n+{text}\n"),
    }
}

fn page(thread: &str, turns: serde_json::Value) -> Result<HistoryPage> {
    serde_json::from_value(json!({
        "session":{"id":thread,"title":"test","cwd":"/workspace","created_at":1,
            "updated_at":1,"archived":false,"state":"idle"},
        "turns":turns,"next_cursor":null
    }))
    .map_err(ClientError::from)
}

fn command_item(id: &str, changes: Vec<FileChange>) -> serde_json::Value {
    json!({"id":id,"kind":"commandExecution","text":"","tool":{
        "id":id,"kind":"commandExecution","title":"Command","output":"","status":"completed",
        "changes":changes,"links":[]
    }})
}

#[tokio::test]
async fn overlays_are_scoped_to_server_thread_item_and_native_turn() -> TestResult {
    let root = tempfile::tempdir()?;
    let (store, server) = setup(root.path()).await?;
    let patch = change("/workspace/a.txt", "new");
    store
        .save_shell_changes(&server, "thread-a", "item", std::slice::from_ref(&patch))
        .await?;
    assert_changes(
        &store
            .shell_changes(&server, "thread-a", "turn-a", "item")
            .await?,
        std::slice::from_ref(&patch),
    );
    assert!(
        store
            .shell_changes(&server, "thread-b", "turn-a", "item")
            .await?
            .is_empty()
    );
    assert!(
        store
            .shell_changes(&server, "thread-a", "turn-b", "item")
            .await?
            .is_empty()
    );
    assert!(
        store
            .shell_changes(&server, "thread-a", "turn-a", "item")
            .await?
            .is_empty()
    );
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn history_binding_attaches_only_matching_native_commands_and_keeps_native_changes()
-> TestResult {
    let root = tempfile::tempdir()?;
    let (store, server) = setup(root.path()).await?;
    let overlay = change("/workspace/agent.txt", "agent");
    store
        .save_shell_changes(&server, "thread", "command", std::slice::from_ref(&overlay))
        .await?;
    store
        .save_shell_changes(
            &server,
            "thread",
            "native",
            &[change("/workspace/native.txt", "native")],
        )
        .await?;
    let native = change("/workspace/native.txt", "native-patch");
    let mut history = page(
        "thread",
        json!([
            {"id":"turn-one","status":"completed","items":[
                command_item("command", vec![]),
                command_item("native", vec![native.clone()]),
                {"id":"not-command","kind":"fileChange","text":"", "tool":{
                    "id":"not-command","kind":"fileChange","title":"File changes","output":"",
                    "status":"completed","changes":[],"links":[]
                }}
            ]},
            {"id":"turn-two","status":"completed","items":[command_item("other", vec![])]}
        ]),
    )?;
    store.apply_shell_changes(&server, &mut history).await?;
    let turn_one = &history.turns[0].items;
    assert_changes(item_changes(&turn_one[0])?, &[overlay]);
    assert_changes(item_changes(&turn_one[1])?, &[native]);
    assert!(item_changes(&turn_one[2])?.is_empty());
    assert!(item_changes(&history.turns[1].items[0])?.is_empty());
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn duplicate_native_item_ids_across_turns_are_not_attached() -> TestResult {
    let root = tempfile::tempdir()?;
    let (store, server) = setup(root.path()).await?;
    let overlay = change("/workspace/reused.txt", "new");
    store
        .save_shell_changes(&server, "thread", "reused", std::slice::from_ref(&overlay))
        .await?;
    let mut history = page(
        "thread",
        json!([
            {"id":"turn-one","status":"completed","items":[command_item("reused", vec![])]},
            {"id":"turn-two","status":"completed","items":[command_item(
                "reused",
                vec![change("/workspace/native.txt", "native")]
            )]}
        ]),
    )?;
    store.apply_shell_changes(&server, &mut history).await?;
    assert!(item_changes(&history.turns[0].items[0])?.is_empty());
    assert_changes(
        item_changes(&history.turns[1].items[0])?,
        &[change("/workspace/native.txt", "native")],
    );
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn removing_workspace_cleans_shell_overlays_with_session() -> TestResult {
    let root = tempfile::tempdir()?;
    let (store, server) = setup(root.path()).await?;
    store
        .save_session(&remote_codex_core::session::SessionBinding {
            server_id: server.clone(),
            remote_identity: "identity".into(),
            environment_id: "environment".into(),
            codex_home: "/home/test".into(),
            codex_version: "test".into(),
            execution_mode: "remote".into(),
            revision: 1,
            session: remote_codex_core::session::Session {
                id: "thread".into(),
                title: "test".into(),
                cwd: "/workspace".into(),
                created_at: 1,
                updated_at: 1,
                archived: false,
                state: "idle".into(),
            },
        })
        .await?;
    store
        .save_shell_changes(
            &server,
            "thread",
            "item",
            &[change("/workspace/file.txt", "patch")],
        )
        .await?;

    store.remove_workspace(&server, "/workspace").await?;
    assert!(
        store
            .shell_changes(&server, "thread", "turn", "item")
            .await?
            .is_empty()
    );
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn turn_binding_survives_reopen_and_identical_replay() -> TestResult {
    let root = tempfile::tempdir()?;
    let state_dir = root.path().join("state");
    let (store, server) = setup(root.path()).await?;
    let patch = change("/workspace/persisted.txt", "persisted");
    store
        .save_shell_changes(&server, "thread", "item", std::slice::from_ref(&patch))
        .await?;
    assert_changes(
        &store
            .shell_changes(&server, "thread", "turn-one", "item")
            .await?,
        std::slice::from_ref(&patch),
    );
    store.close().await;

    let store = LocalStore::open(&state_dir).await?;
    store
        .save_shell_changes(&server, "thread", "item", std::slice::from_ref(&patch))
        .await?;
    assert_changes(
        &store
            .shell_changes(&server, "thread", "turn-one", "item")
            .await?,
        std::slice::from_ref(&patch),
    );
    assert!(
        store
            .shell_changes(&server, "thread", "turn-two", "item")
            .await?
            .is_empty()
    );
    assert!(
        store
            .shell_changes(&server, "thread", "turn-one", "item")
            .await?
            .is_empty()
    );
    store.close().await;
    Ok(())
}

#[tokio::test]
async fn schema_14_and_13_migrate_to_overlay_tables() -> TestResult {
    for version in [14, 13] {
        let root = tempfile::tempdir()?;
        let (store, server) = setup(root.path()).await?;
        store.close().await;
        let db_path = root.path().join("state/state.sqlite3");
        let mut db =
            sqlx::SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&db_path))
                .await?;
        sqlx::query("DROP TRIGGER shell_change_overlays_session_delete")
            .execute(&mut db)
            .await?;
        sqlx::query("DROP TABLE shell_change_overlays")
            .execute(&mut db)
            .await?;
        if version == 13 {
            sqlx::query("DROP INDEX extension_route_scope")
                .execute(&mut db)
                .await?;
            sqlx::query("DROP TABLE extension_routes")
                .execute(&mut db)
                .await?;
        }
        sqlx::QueryBuilder::<Sqlite>::new("PRAGMA user_version = ")
            .push(version)
            .build()
            .execute(&mut db)
            .await?;
        db.close().await?;
        let store = LocalStore::open(&root.path().join("state")).await?;
        store
            .save_shell_changes(&server, "thread", "item", &[change("/workspace/a", "b")])
            .await?;
        assert_eq!(
            store
                .shell_changes(&server, "thread", "turn", "item")
                .await?
                .len(),
            1
        );
        store.close().await;
    }
    Ok(())
}

fn assert_changes(actual: &[FileChange], expected: &[FileChange]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.path, expected.path);
        assert_eq!(actual.diff, expected.diff);
    }
}

fn item_changes(item: &remote_codex_core::session::HistoryItem) -> TestResult<&[FileChange]> {
    item.tool
        .as_ref()
        .map(|tool| tool.changes.as_slice())
        .ok_or_else(|| "history command has no projected tool item".into())
}

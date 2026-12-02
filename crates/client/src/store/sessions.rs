use super::{LocalStore, servers::remember_workspace_in};
use crate::{ClientError, Result};
use remote_codex_core::session::SessionBinding;
use sqlx::{Sqlite, Transaction};

pub(crate) use remote_codex_core::session::CachedSession;

async fn save_session_in(
    tx: &mut Transaction<'static, Sqlite>,
    binding: &SessionBinding,
) -> Result<()> {
    let updated = sqlx::query("INSERT INTO local_sessions(id,server,record) VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET record=excluded.record,updated_at=unixepoch() WHERE local_sessions.server=excluded.server")
        .bind(&binding.session.id)
        .bind(&binding.server_id)
        .bind(serde_json::to_string(binding)?)
        .execute(&mut **tx)
        .await?;
    if updated.rows_affected() != 1 {
        return Err(ClientError::Argument(
            "session is already bound to another server",
        ));
    }
    Ok(())
}

impl LocalStore {
    /// A history reader refreshes display data without changing the live execution binding.
    pub(crate) async fn save_summary(
        &self,
        server: &str,
        session: &remote_codex_core::session::Session,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        let mut tx = self.begin_write().await?;
        let value = serde_json::to_string(session)?;
        let changed = sqlx::query("UPDATE local_sessions SET record=json_set(record,'$.session',json(?)),updated_at=unixepoch() WHERE id=? AND server=? AND json_extract(record,'$.session')<>json(?)")
            .bind(&value).bind(&session.id).bind(server).bind(&value).execute(&mut *tx).await?;
        if !allowed() {
            tx.rollback().await?;
            return Ok(false);
        }
        tx.commit().await?;
        Ok(changed.rows_affected() > 0)
    }

    /// Publish a replacement owner's binding without recreating a removed session.
    pub(crate) async fn update_session(
        &self,
        binding: &SessionBinding,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        let mut tx = self.begin_write().await?;
        let value = serde_json::to_string(binding)?;
        let changed = sqlx::query("UPDATE local_sessions SET record=?,updated_at=unixepoch() WHERE id=? AND server=? AND record<>?")
            .bind(&value).bind(&binding.session.id).bind(&binding.server_id).bind(&value).execute(&mut *tx).await?;
        if !allowed() {
            tx.rollback().await?;
            return Ok(false);
        }
        tx.commit().await?;
        Ok(changed.rows_affected() > 0)
    }

    pub(crate) async fn save_session(&self, binding: &SessionBinding) -> Result<()> {
        let mut tx = self.begin_write().await?;
        save_session_in(&mut tx, binding).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn save_synced_session(&self, binding: &SessionBinding) -> Result<()> {
        let mut tx = self.begin_write().await?;
        save_session_in(&mut tx, binding).await?;
        remember_workspace_in(&mut tx, &binding.server_id, &binding.session.cwd).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn session_binding(&self, id: &str) -> Result<SessionBinding> {
        let value: Option<String> =
            sqlx::query_scalar("SELECT record FROM local_sessions WHERE id=?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(serde_json::from_str(&value.ok_or(ClientError::NotFound)?)?)
    }
    pub(crate) async fn composer_threads(
        &self,
        server: &str,
        identity: &str,
        home: &str,
        cwd: &str,
        current: Option<&str>,
    ) -> Result<Vec<remote_codex_core::composer::ComposerReference>> {
        use remote_codex_core::composer::{ComposerReference, ReferenceKind};
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT id,json_extract(record,'$.session.title') FROM local_sessions
             WHERE server=? AND json_extract(record,'$.remote_identity')=?
             AND json_extract(record,'$.codex_home')=? AND json_extract(record,'$.session.cwd')=?
             AND json_extract(record,'$.session.archived')=0 AND id<>coalesce(?, '')
             ORDER BY json_extract(record,'$.session.updated_at') DESC,id",
        )
        .bind(server)
        .bind(identity)
        .bind(home)
        .bind(cwd)
        .bind(current)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, title)| ComposerReference {
                kind: ReferenceKind::Thread,
                path: format!("thread://{id}"),
                name: if title.is_empty() { id } else { title },
            })
            .collect())
    }
    pub(crate) async fn cached_sessions(
        &self,
        server: Option<&str>,
        archived: bool,
    ) -> Result<Vec<CachedSession>> {
        let rows: Vec<(String,String,i64)> = sqlx::query_as("SELECT s.record,c.name,s.updated_at FROM local_sessions s JOIN connections c ON c.id=s.server WHERE (? IS NULL OR s.server=?) ORDER BY CASE WHEN json_extract(s.record,'$.session.updated_at') BETWEEN 1 AND 8640000000000 THEN json_extract(s.record,'$.session.updated_at') ELSE 0 END DESC,s.id")
            .bind(server).bind(server).fetch_all(&self.pool).await?;
        let mut result = Vec::new();
        for (record, server, checked_at) in rows {
            let binding: SessionBinding = serde_json::from_str(&record)?;
            if binding.session.archived != archived {
                continue;
            }
            result.push(CachedSession {
                server_id: binding.server_id,
                server,
                remote_identity: binding.remote_identity,
                checked_at,
                session: binding.session,
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::LocalStore;
    use serde_json::json;

    #[tokio::test]
    async fn chat_mentions_are_scoped_before_titles_are_listed() -> crate::Result<()> {
        let directory = tempfile::tempdir()?;
        let store = LocalStore::open(&directory.path().join("state")).await?;
        let mut tx = store.begin_write().await?;
        for server in ["one", "two"] {
            sqlx::query("INSERT INTO server_revisions(id) VALUES (?)")
                .bind(server)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO connections(id,name,endpoint) VALUES (?,?, '{}')")
                .bind(server)
                .bind(server)
                .execute(&mut *tx)
                .await?;
        }
        for (id, server, identity, home, cwd, archived) in [
            ("visible", "one", "host", "/account", "/project", false),
            ("current", "one", "host", "/account", "/project", false),
            ("archived", "one", "host", "/account", "/project", true),
            ("elsewhere", "two", "host", "/account", "/project", false),
            ("other-host", "one", "host2", "/account", "/project", false),
            (
                "other-account",
                "one",
                "host",
                "/account2",
                "/project",
                false,
            ),
            ("subdir", "one", "host", "/account", "/project/sub", false),
        ] {
            let record = json!({"remote_identity": identity, "codex_home": home,
                "session": {"title": id, "cwd": cwd, "archived": archived, "updated_at": 1}});
            sqlx::query("INSERT INTO local_sessions(id,server,record) VALUES (?,?,?)")
                .bind(id)
                .bind(server)
                .bind(record.to_string())
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        let items = store
            .composer_threads("one", "host", "/account", "/project", Some("current"))
            .await?;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "visible");
        assert_eq!(items[0].path, "thread://visible");
        Ok(())
    }
}

use super::LocalStore;
use crate::{
    ClientError, Result,
    extensions::routing::{ExtensionRouteChange, ScopedExtensionRules},
};

impl LocalStore {
    pub(crate) async fn extension_rules(
        &self,
        server: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<ScopedExtensionRules> {
        let rows: Vec<(Option<String>, String, String, String, String)> = sqlx::query_as(
            "SELECT server_id, workspace_path, kind, name, route FROM extension_routes
             WHERE server_id IS NULL OR (server_id = ? AND (workspace_path = '' OR workspace_path = ?))",
        )
        .bind(server)
        .bind(workspace)
        .fetch_all(&self.pool)
        .await?;
        let mut rules = ScopedExtensionRules::default();
        for (server_id, workspace_path, kind, name, route) in rows {
            let scope = if !workspace_path.is_empty() {
                &mut rules.workspace
            } else if server_id.is_some() {
                &mut rules.server
            } else {
                &mut rules.global
            };
            let raw = serde_json::Value::String(route);
            match kind.as_str() {
                "mcp" => {
                    scope.mcp.insert(name, serde_json::from_value(raw)?);
                }
                "skill" => {
                    scope.skills.insert(name, serde_json::from_value(raw)?);
                }
                _ => return Err(ClientError::Schema),
            };
        }
        Ok(rules)
    }

    pub(crate) async fn save_extension_rules(
        &self,
        server: Option<&str>,
        workspace: Option<&str>,
        changes: &[ExtensionRouteChange],
    ) -> Result<()> {
        let mut tx = self.begin_write().await?;
        for change in changes {
            change.validate()?;
            let (kind, name, route) = match change {
                ExtensionRouteChange::Mcp { name, route } => {
                    ("mcp", name, serde_json::to_value(route)?)
                }
                ExtensionRouteChange::Skill { name, route } => {
                    ("skill", name, serde_json::to_value(route)?)
                }
            };
            let workspace = workspace.unwrap_or("");
            if let Some(route) = route.as_str() {
                sqlx::query(
                    "INSERT INTO extension_routes(server_id, workspace_path, kind, name, route)
                     VALUES (?, ?, ?, ?, ?) ON CONFLICT DO UPDATE SET route = excluded.route",
                )
                .bind(server)
                .bind(workspace)
                .bind(kind)
                .bind(name)
                .bind(route)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "DELETE FROM extension_routes
                     WHERE server_id IS ? AND workspace_path = ? AND kind = ? AND name = ?",
                )
                .bind(server)
                .bind(workspace)
                .bind(kind)
                .bind(name)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connection::SshEndpoint,
        extensions::routing::{McpRoute, SkillRoute},
    };

    #[tokio::test]
    async fn scoped_routes_inherit_and_reset_without_affecting_other_workspaces() -> Result<()> {
        let root = tempfile::tempdir()?;
        let store = LocalStore::open(&root.path().join("state")).await?;
        let server = store
            .save_connection(&SshEndpoint::parse("example.invalid", None)?, Some("dev"))
            .await?;
        let assign = |route| ExtensionRouteChange::Mcp {
            name: "shared".into(),
            route,
        };
        store
            .save_extension_rules(None, None, &[assign(Some(McpRoute::Local))])
            .await?;
        store
            .save_extension_rules(
                Some(&server.id),
                None,
                &[
                    assign(Some(McpRoute::Remote)),
                    ExtensionRouteChange::Skill {
                        name: "selected".into(),
                        route: Some(SkillRoute::LocalSync),
                    },
                ],
            )
            .await?;
        store
            .save_extension_rules(
                Some(&server.id),
                Some("/one"),
                &[assign(Some(McpRoute::Off))],
            )
            .await?;
        let one = store
            .extension_rules(Some(&server.id), Some("/one"))
            .await?
            .effective();
        let two = store
            .extension_rules(Some(&server.id), Some("/two"))
            .await?
            .effective();
        assert_eq!(one.mcp.get("shared"), Some(&McpRoute::Off));
        assert_eq!(two.mcp.get("shared"), Some(&McpRoute::Remote));
        assert_eq!(one.skills.get("selected"), Some(&SkillRoute::LocalSync));
        store
            .save_extension_rules(Some(&server.id), Some("/one"), &[assign(None)])
            .await?;
        let one = store
            .extension_rules(Some(&server.id), Some("/one"))
            .await?
            .effective();
        assert_eq!(one.mcp.get("shared"), Some(&McpRoute::Remote));
        assert_eq!(
            store
                .extension_rules(None, None)
                .await?
                .effective()
                .mcp
                .get("shared"),
            Some(&McpRoute::Local)
        );
        Ok(())
    }
}

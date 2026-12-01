use super::{Client, ComposerCatalog, ComposerReference, ExtensionSource, ReferenceKind};
use crate::{Result, extensions::routing::SkillRoute};
use std::collections::BTreeMap;

impl Client {
    /// Before a thread exists, project the same local/remote skill routing that
    /// the session will use. Submission validates the selection on the live thread.
    pub async fn draft_skills(
        &self,
        server: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<ComposerCatalog> {
        let catalog = self.extension_catalog(server, workspace).await?;
        let rules = catalog.rules.effective();
        let mut remote = BTreeMap::new();
        let mut local = Vec::new();
        for item in catalog.skills {
            if !item.enabled {
                continue;
            }
            let Some(path) = item.path else { continue };
            let route = rules.skills.get(&item.name);
            if route == Some(&SkillRoute::Off) {
                continue;
            }
            let reference = ComposerReference {
                kind: ReferenceKind::Skill,
                name: item.name.clone(),
                path,
            };
            match item.source {
                ExtensionSource::Local if route != Some(&SkillRoute::Remote) => {
                    local.push(reference)
                }
                ExtensionSource::RemoteWorkspace if route != Some(&SkillRoute::LocalSync) => {
                    remote.insert(item.name, reference);
                }
                ExtensionSource::RemoteUser if route != Some(&SkillRoute::LocalSync) => {
                    remote.entry(item.name).or_insert(reference);
                }
                _ => {}
            }
        }
        local.retain(|r| !remote.contains_key(&r.name));
        local.extend(remote.into_values());
        Ok(ComposerCatalog {
            items: local,
            warnings: catalog.warnings,
        })
    }
}

pub(crate) async fn add_role_mentions(catalog: &mut ComposerCatalog, home: std::path::PathBuf) {
    match tokio::task::spawn_blocking(move || super::composer_roles::discover(&home)).await {
        Ok(Ok(roles)) => {
            catalog.items.extend(roles.items);
            catalog.warnings.extend(roles.warnings);
        }
        Ok(Err(err)) => catalog.warnings.push(err.to_string()),
        Err(err) => catalog.warnings.push(err.to_string()),
    }
}

impl Client {
    pub async fn draft_mentions(
        &self,
        native: &super::NativeHandle,
        workspace: Option<&super::WorkspaceHandle>,
        scope: Option<&str>,
    ) -> Result<ComposerCatalog> {
        let mut catalog = native.mentions().await;
        super::composer_host::add_mentions(&mut catalog, scope).await;
        let home = crate::local::codex_home()?;
        add_role_mentions(&mut catalog, home.clone()).await;
        if let Some(w) = workspace {
            catalog.items.extend(
                self.0
                    .store
                    .composer_threads(
                        w.files().server_id(),
                        w.files().remote_identity(),
                        &home.to_string_lossy(),
                        w.path(),
                        None,
                    )
                    .await?,
            );
        }
        Ok(catalog)
    }
}

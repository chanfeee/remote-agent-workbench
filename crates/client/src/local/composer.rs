use super::{Generation, LocalRuntime};
use crate::{ClientError, Result};
use remote_codex_core::composer::{CatalogKind, ComposerCatalog, ComposerReference, ReferenceKind};
use std::path::Path;

impl LocalRuntime {
    pub(crate) async fn composer_catalog(&self, kind: CatalogKind) -> Result<ComposerCatalog> {
        let generation = self.current()?;
        self.generation_catalog(&generation, kind).await
    }

    async fn generation_catalog(
        &self,
        generation: &Generation,
        kind: CatalogKind,
    ) -> Result<ComposerCatalog> {
        if kind == CatalogKind::Mentions {
            let mut catalog = generation.native.mentions().await;
            crate::application::composer_host::add_mentions(
                &mut catalog,
                Some(&self.binding.session.id),
            )
            .await;
            crate::application::composer::add_role_mentions(&mut catalog, self.recipe.home.clone())
                .await;
            catalog.items.extend(
                self.store
                    .composer_threads(
                        &self.binding.server_id,
                        &self.binding.remote_identity,
                        &self.binding.codex_home,
                        &self.binding.session.cwd,
                        Some(&self.binding.session.id),
                    )
                    .await?,
            );
            return Ok(catalog);
        }
        let mut catalog = ComposerCatalog::default();
        match generation.native.composer_skills().await {
            Ok(skills) => catalog.items.extend(skills.into_iter().filter(|item| {
                let path = Path::new(&item.path);
                crate::extensions::routing::valid_skill_path(path)
                    && generation.skills.allows_local(path)
                    && !self.recipe.program.disabled_skills.contains(path)
            })),
            Err(err) => catalog.warnings.push(err.message),
        }
        catalog.items.extend(
            generation
                .skills
                .remote_entries()
                .map(|r| ComposerReference {
                    kind: ReferenceKind::Skill,
                    name: r.name.clone(),
                    path: r.path.clone(),
                }),
        );
        Ok(catalog)
    }

    pub(super) async fn validate_references(
        &self,
        generation: &Generation,
        refs: &[ComposerReference],
    ) -> Result<()> {
        if refs.len() > 128 {
            return Err(ClientError::Argument(
                "Too many composer references in one message.",
            ));
        }
        for kind in [CatalogKind::Skills, CatalogKind::Mentions] {
            let want_skill = kind == CatalogKind::Skills;
            if !refs
                .iter()
                .any(|r| (r.kind == ReferenceKind::Skill) == want_skill)
            {
                continue;
            }
            let catalog = self.generation_catalog(generation, kind).await?;
            if refs.iter().any(|r| {
                (r.kind == ReferenceKind::Skill) == want_skill && !catalog_contains(&catalog, r)
            }) {
                return Err(ClientError::Argument(
                    "A selected reference is unavailable in this session. Remove it or select it again.",
                ));
            }
        }
        Ok(())
    }
}

fn catalog_contains(catalog: &ComposerCatalog, reference: &ComposerReference) -> bool {
    if reference.kind == ReferenceKind::Tab {
        return remote_codex_adapter::desktop::tab_plugin(reference).is_some_and(|parent| {
            catalog
                .items
                .iter()
                .any(|item| item.kind == ReferenceKind::Plugin && item.path == parent)
        });
    }
    catalog.items.contains(reference)
}

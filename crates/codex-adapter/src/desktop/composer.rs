mod agents;
mod resource;
pub(super) mod tab;
use super::NativeAccount;
use crate::{engine::Engine, thread::Thread};
use remote_codex_core::composer::{ComposerCatalog, ComposerReference, ReferenceKind};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::collections::BTreeSet;

impl NativeAccount {
    pub async fn mentions(&self) -> ComposerCatalog {
        mentions(&self.engine, None).await
    }
}

impl Thread {
    pub async fn mentions(&self) -> ComposerCatalog {
        let (mut catalog, agents) = tokio::join!(
            mentions(&self.codex.engine, Some(&self.binding.session.id)),
            agents::named_descendants(&self.codex.engine, &self.binding.session.id),
        );
        match agents {
            Ok(items) => catalog.items.extend(items),
            Err(err) => catalog.warnings.push(err.message),
        }
        catalog
    }

    pub async fn composer_skills(&self) -> Result<Vec<ComposerReference>, Fault> {
        let home = std::path::Path::new(&self.binding.codex_home);
        let value = self
            .codex
            .engine
            .call("skills/list", json!({"cwds":[home]}))
            .await?;
        let mut skills = Vec::new();
        for group in array(&value, "data")? {
            for item in array(group, "skills")? {
                if item["enabled"] == true
                    && let Some(path) = item["path"].as_str()
                    && let Some(name) = item["name"].as_str()
                {
                    skills.push(ComposerReference {
                        kind: ReferenceKind::Skill,
                        name: name.into(),
                        path: path.into(),
                    });
                }
            }
        }
        Ok(skills)
    }
}

async fn mentions(engine: &Engine, thread: Option<&str>) -> ComposerCatalog {
    let (apps, plugins, resources) = tokio::join!(
        apps(engine, thread),
        engine.call("plugin/installed", json!({})),
        resources(engine, thread)
    );
    let mut catalog = ComposerCatalog::default();
    for result in [
        apps,
        plugins.and_then(|value| plugin_references(&value)),
        resources,
    ] {
        match result {
            Ok(items) => catalog.items.extend(items),
            Err(error) => catalog.warnings.push(error.message),
        }
    }
    let mut paths = BTreeSet::new();
    catalog.items.retain(|item| paths.insert(item.path.clone()));
    catalog
}

async fn apps(engine: &Engine, thread: Option<&str>) -> Result<Vec<ComposerReference>, Fault> {
    let value = engine
        .call(
            "app/installed",
            json!({"threadId":thread,"forceRefresh":false}),
        )
        .await?;
    Ok(array(&value, "apps")?
        .iter()
        .filter_map(app_reference)
        .collect())
}

async fn resources(engine: &Engine, thread: Option<&str>) -> Result<Vec<ComposerReference>, Fault> {
    let Some(thread) = thread else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    loop {
        let response = engine
            .call(
                "mcpServerStatus/list",
                json!({"threadId":thread,"cursor":cursor,"limit":100}),
            )
            .await?;
        result.extend(resource_references(&response)?);
        let Some(next) = response["nextCursor"].as_str() else {
            return Ok(result);
        };
        if !cursors.insert(next.to_string()) {
            return Err(Fault::new(
                "NATIVE_CATALOG",
                "MCP status repeated a pagination cursor",
            ));
        }
        cursor = Some(next.to_string());
    }
}

fn resource_references(value: &Value) -> Result<Vec<ComposerReference>, Fault> {
    let mut items = Vec::new();
    for server in array(value, "data")? {
        let Some(name) = server["name"].as_str() else {
            continue;
        };
        for resource in array(server, "resources")? {
            let (Some(uri), Some(label)) = (
                resource["uri"].as_str(),
                resource["title"]
                    .as_str()
                    .or_else(|| resource["name"].as_str()),
            ) else {
                continue;
            };
            let segment = |s: &str| {
                s.bytes()
                    .map(|b| {
                        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                            char::from(b).to_string()
                        } else {
                            format!("%{b:02X}")
                        }
                    })
                    .collect::<String>()
            };
            items.push(ComposerReference {
                kind: ReferenceKind::Resource,
                name: label.into(),
                path: format!("mcp-resource://{}/{}", segment(name), segment(uri)),
            });
        }
    }
    Ok(items)
}

fn app_reference(item: &Value) -> Option<ComposerReference> {
    if item["enabled"] != true || item["callable"] != true {
        return None;
    }
    reference(
        item,
        ReferenceKind::App,
        "app://",
        item["runtimeName"].as_str().or_else(|| item["id"].as_str()),
    )
}

fn plugin_references(value: &Value) -> Result<Vec<ComposerReference>, Fault> {
    let mut references = Vec::new();
    for market in array(value, "marketplaces")? {
        for item in array(market, "plugins")? {
            if item["installed"] != true || item["enabled"] != true {
                continue;
            }
            if let Some(reference) = reference(
                item,
                ReferenceKind::Plugin,
                "plugin://",
                item.pointer("/interface/displayName")
                    .and_then(Value::as_str)
                    .or_else(|| item["name"].as_str()),
            ) {
                references.push(reference);
            }
        }
    }
    Ok(references)
}

fn array<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>, Fault> {
    value[field].as_array().ok_or_else(|| {
        Fault::new(
            "NATIVE_CATALOG",
            &format!("Missing {field} in the native Codex catalog"),
        )
    })
}

fn reference(
    item: &Value,
    kind: ReferenceKind,
    scheme: &str,
    name: Option<&str>,
) -> Option<ComposerReference> {
    let id = item["id"].as_str()?.trim();
    let name = name?.trim();
    if id.is_empty()
        || name.is_empty()
        || id.chars().any(char::is_control)
        || name.chars().any(char::is_control)
    {
        return None;
    }
    Some(ComposerReference {
        kind,
        name: name.into(),
        path: format!("{scheme}{id}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_available_mentions_keep_the_native_ids() -> Result<(), Fault> {
        assert!(
            app_reference(
                &json!({"callable":false,"enabled":true,"runtimeName":"Hidden","id":"1"})
            )
            .is_none()
        );
        assert!(
            app_reference(
                &json!({"callable":true,"enabled":false,"runtimeName":"Hidden","id":"1"})
            )
            .is_none()
        );
        let app = app_reference(
            &json!({"callable":true,"enabled":true,"runtimeName":"Calendar","id":"calendar"}),
        );
        assert_eq!(
            app.as_ref().map(|x| x.path.as_str()),
            Some("app://calendar")
        );
        let plugins = plugin_references(&json!({"marketplaces":[{"plugins":[
            {"id":"calendar@official","name":"calendar","enabled":true,"installed":true,"interface":{"displayName":"Calendar"}},
            {"id":"disabled@official","name":"unused","installed":true,"enabled":false}]}]}))?;
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].path, "plugin://calendar@official");
        Ok(())
    }
}

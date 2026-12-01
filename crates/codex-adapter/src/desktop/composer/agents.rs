use crate::engine::Engine;
use remote_codex_core::composer::{ComposerReference, ReferenceKind};
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(super) async fn named_descendants(
    engine: &Engine,
    root: &str,
) -> Result<Vec<ComposerReference>, Fault> {
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    let mut metadata = BTreeMap::new();
    loop {
        let page = engine
            .call(
                "thread/list",
                json!({
                    "ancestorThreadId":root, "sourceKinds":["subAgentThreadSpawn"],
                    "archived":false, "limit":100, "cursor":cursor
                }),
            )
            .await?;
        for thread in super::array(&page, "data")? {
            let Some(id) = thread["id"].as_str() else {
                continue;
            };
            let Some(parent) = thread
                .pointer("/source/subAgent/thread_spawn/parent_thread_id")
                .and_then(Value::as_str)
            else {
                continue;
            };
            metadata.insert(
                id.to_owned(),
                (
                    parent.to_owned(),
                    thread["agentNickname"].as_str().map(str::to_owned),
                ),
            );
        }
        let Some(next) = page["nextCursor"].as_str() else {
            break;
        };
        if !seen.insert(next.to_owned()) {
            return Err(Fault::new(
                "NATIVE_CATALOG",
                "The subagent cursor was repeated.",
            ));
        }
        cursor = Some(next.to_owned());
    }
    Ok(descendants(root, &metadata))
}

fn descendants(
    root: &str,
    metadata: &BTreeMap<String, (String, Option<String>)>,
) -> Vec<ComposerReference> {
    metadata
        .iter()
        .filter_map(|(id, (_, name))| {
            let name = name.as_ref().filter(|value| !value.is_empty())?;
            let mut visited = BTreeSet::new();
            let mut current = id;
            while current != root {
                if !visited.insert(current) {
                    return None;
                }
                current = &metadata.get(current)?.0;
            }
            Some(ComposerReference {
                kind: ReferenceKind::Subagent,
                name: name.clone(),
                path: format!("agent://{id}"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_descendants_of_the_bound_thread_are_offered() {
        let tree = BTreeMap::from([
            ("child".into(), ("root".into(), Some("Ada".into()))),
            ("nested".into(), ("child".into(), Some("Lin".into()))),
            ("foreign".into(), ("different".into(), Some("Bo".into()))),
            ("loop".into(), ("loop".into(), Some("Xi".into()))),
        ]);
        let paths: Vec<_> = descendants("root", &tree)
            .into_iter()
            .map(|r| r.path)
            .collect();
        assert_eq!(paths, ["agent://child", "agent://nested"]);
    }
}

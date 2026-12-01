use crate::engine::Engine;
use remote_codex_protocol::Fault;
use serde_json::{Value, json};
use std::{collections::BTreeSet, future::Future};

pub(super) async fn list<T>(
    engine: &Engine,
    thread: &str,
    project: impl FnMut(&[Value]) -> Result<Vec<T>, Fault>,
) -> Result<Vec<T>, Fault> {
    collect(
        |cursor| {
            engine.call(
                "mcpServerStatus/list",
                json!({"threadId":thread,"cursor":cursor,"limit":100}),
            )
        },
        project,
    )
    .await
}

async fn collect<T, F: Future<Output = Result<Value, Fault>>>(
    mut read: impl FnMut(Option<String>) -> F,
    mut project: impl FnMut(&[Value]) -> Result<Vec<T>, Fault>,
) -> Result<Vec<T>, Fault> {
    let mut result = Vec::new();
    let mut cursor = None;
    let mut seen = BTreeSet::new();
    loop {
        let response = read(cursor).await?;
        let servers = response["data"].as_array().ok_or_else(|| {
            Fault::new("NATIVE_CATALOG", "Missing data in the native Codex catalog")
        })?;
        result.extend(project(servers)?);
        cursor = match &response["nextCursor"] {
            Value::Null => return Ok(result),
            Value::String(next) if next.is_empty() => return Ok(result),
            Value::String(next) if seen.insert(next.clone()) => Some(next.clone()),
            Value::String(_) => {
                return Err(Fault::new(
                    "NATIVE_CATALOG",
                    "MCP status repeated a pagination cursor",
                ));
            }
            _ => {
                return Err(Fault::new(
                    "NATIVE_CATALOG",
                    "MCP status returned an invalid pagination cursor",
                ));
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::ready;

    #[tokio::test]
    async fn follows_cursors_across_empty_pages_in_native_order() -> Result<(), Fault> {
        let server = |name| json!({"name":name,"tools":{},"resources":[],"resourceTemplates":[],"authStatus":"notLoggedIn"});
        let mut requested = Vec::new();
        let servers = collect(
            |cursor| {
                let page = match cursor.as_deref() {
                    None => json!({"data":[server("first")], "nextCursor":"empty"}),
                    Some("empty") => json!({"data":[], "nextCursor":"last"}),
                    Some("last") => {
                        json!({"data":[server("third"), server("fourth")], "nextCursor":null})
                    }
                    _ => unreachable!(),
                };
                requested.push(cursor);
                ready(Ok(page))
            },
            |servers| {
                Ok(servers
                    .iter()
                    .map(|server| server["name"].clone())
                    .collect())
            },
        )
        .await?;
        assert_eq!(requested, [None, Some("empty".into()), Some("last".into())]);
        assert_eq!(servers, [json!("first"), json!("third"), json!("fourth")]);
        Ok(())
    }

    #[tokio::test]
    async fn rejects_repeated_cursors_and_preserves_native_errors() {
        let repeated = collect(
            |_| ready(Ok(json!({"data":[], "nextCursor":"same"}))),
            |servers| Ok(servers.to_vec()),
        )
        .await;
        assert!(matches!(repeated, Err(error) if error.message.contains("repeated")));

        let failure = collect(
            |cursor| {
                ready(if cursor.is_none() {
                    Ok(json!({"data":[], "nextCursor":"fail"}))
                } else {
                    Err(Fault::new("FIXTURE_ERROR", "MCP request failed"))
                })
            },
            |servers| Ok(servers.to_vec()),
        )
        .await;
        assert!(matches!(failure, Err(error) if error.code == "FIXTURE_ERROR"));
    }
}

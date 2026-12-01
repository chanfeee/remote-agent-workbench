use crate::thread::Thread;
use remote_codex_core::composer::ComposerReference;
use remote_codex_protocol::Fault;
use serde_json::{Value, json};

impl Thread {
    pub async fn resource_context(&self, reference: &ComposerReference) -> Result<Value, Fault> {
        let (server, uri) = coordinates(&reference.path)
            .ok_or_else(|| Fault::new("NATIVE_CATALOG", "Invalid MCP resource reference."))?;
        let result = self
            .codex
            .engine
            .call(
                "mcpServer/resource/read",
                json!({"threadId":self.binding.session.id,"server":server,"uri":uri}),
            )
            .await?;
        let mut remaining = 2000;
        let mut contents = Vec::new();
        let mut truncated = false;
        for item in super::array(&result, "contents")? {
            if contents.len() == 16 {
                truncated = true;
                break;
            }
            let mut value = json!({"uri":item["uri"],"mimeType":item["mimeType"]});
            if let Some(source) = item["text"].as_str() {
                let text: String = source.chars().take(remaining).collect();
                remaining -= text.chars().count();
                truncated |= text.len() != source.len();
                value["text"] = json!(text);
            } else if item["blob"].is_string() {
                value["binaryContentAvailableViaResourceRead"] = json!(true);
            }
            contents.push(value);
        }
        Ok(
            json!({"name":reference.name,"server":server,"uri":uri,"contents":contents,"truncated":truncated}),
        )
    }
}

fn coordinates(path: &str) -> Option<(String, String)> {
    let (server, uri) = path.strip_prefix("mcp-resource://")?.split_once('/')?;
    if [server, uri]
        .iter()
        .any(|s| s.is_empty() || s.contains(['&', '+', '=', '/']))
    {
        return None;
    }
    // Both components were encoded as URI components when the native catalog was read.
    let encoded = format!("server={server}&uri={uri}");
    let mut fields = url::form_urlencoded::parse(encoded.as_bytes());
    let (_, server) = fields.next()?;
    let (_, uri) = fields.next()?;
    Some((server.into_owned(), uri.into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_the_native_server_and_opaque_resource_uri() {
        assert_eq!(
            coordinates("mcp-resource://test%2Bserver/note%3A%2F%2Fa%2Bb%3Fq%3D%26"),
            Some(("test+server".into(), "note://a+b?q=&".into()))
        );
        assert_eq!(coordinates("mcp-resource://test/first&other=x"), None);
    }
}

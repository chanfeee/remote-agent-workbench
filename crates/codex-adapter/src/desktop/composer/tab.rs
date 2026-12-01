use remote_codex_core::composer::{ComposerReference, ReferenceKind};
use std::collections::BTreeMap;

const BROWSER_BUNDLED: &str = "plugin://browser@openai-bundled";
const BROWSER_CURATED: &str = "plugin://browser@openai-curated-remote";
const CHROME_BUNDLED: &str = "plugin://chrome@openai-bundled";
const CHROME_INTERNAL_BUNDLED: &str = "plugin://chrome-internal@openai-bundled";
const CHROME_DEV_BUNDLED: &str = "plugin://chrome-dev@openai-bundled";

/// Return the only installed-plugin owner allowed to receive this static browser-tab mention.
/// The plugin itself must still be checked against the current enabled catalog before handoff.
pub fn tab_plugin(reference: &ComposerReference) -> Option<&'static str> {
    if reference.kind != ReferenceKind::Tab || reference.path.len() > 16 * 1024 {
        return None;
    }

    let (owner, query) = reference.path.split_once('?')?;
    if query.contains('#') || reference.path.contains(['\r', '\n', '\0']) {
        return None;
    }
    let owner_plugin = match owner {
        BROWSER_BUNDLED => BROWSER_BUNDLED,
        BROWSER_CURATED => BROWSER_CURATED,
        CHROME_BUNDLED => CHROME_BUNDLED,
        CHROME_INTERNAL_BUNDLED => CHROME_INTERNAL_BUNDLED,
        CHROME_DEV_BUNDLED => CHROME_DEV_BUNDLED,
        _ => return None,
    };

    let mut fields = BTreeMap::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if fields
            .insert(key.into_owned(), value.into_owned())
            .is_some()
        {
            return None;
        }
    }
    let source = fields.remove("source");
    let supported_source = matches!(
        (owner_plugin, source.as_deref()),
        (BROWSER_BUNDLED, None | Some("extension"))
            | (
                BROWSER_CURATED | CHROME_BUNDLED | CHROME_INTERNAL_BUNDLED | CHROME_DEV_BUNDLED,
                None
            )
    );
    if !supported_source
        || fields.len() != 5
        || fields.get("mention").map(String::as_str) != Some("tab-v1")
    {
        return None;
    }

    for field in ["browserId", "tabId", "title", "url"] {
        let value = fields.get(field)?;
        if value.chars().any(char::is_control) {
            return None;
        }
        if matches!(field, "browserId" | "tabId" | "url") && value.trim().is_empty() {
            return None;
        }
    }
    let expected_name = fields
        .get("title")
        .filter(|title| !title.is_empty())
        .or_else(|| fields.get("url"))?;
    if reference.name != expected_name.as_str() {
        return None;
    }
    Some(owner_plugin)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(owner: &str, query: &str) -> ComposerReference {
        let mut title = None;
        let mut url = None;
        for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
            match key.as_ref() {
                "title" => title = Some(value.into_owned()),
                "url" => url = Some(value.into_owned()),
                _ => {}
            }
        }
        ComposerReference {
            kind: ReferenceKind::Tab,
            name: title
                .filter(|title| !title.is_empty())
                .or(url)
                .unwrap_or_default(),
            path: format!("{owner}?{query}"),
        }
    }

    const SNAPSHOT: &str = "mention=tab-v1&browserId=b-1&tabId=t-2&title=Example%20page&url=https%3A%2F%2Fexample.test%2F";

    #[test]
    fn accepts_only_documented_owner_and_source_combinations() {
        let owners = [
            (BROWSER_BUNDLED, BROWSER_BUNDLED),
            (BROWSER_CURATED, BROWSER_CURATED),
            (CHROME_BUNDLED, CHROME_BUNDLED),
            (CHROME_INTERNAL_BUNDLED, CHROME_INTERNAL_BUNDLED),
            (CHROME_DEV_BUNDLED, CHROME_DEV_BUNDLED),
        ];
        for (owner, expected) in owners {
            assert_eq!(tab_plugin(&reference(owner, SNAPSHOT)), Some(expected));
        }
        assert_eq!(
            tab_plugin(&reference(
                BROWSER_BUNDLED,
                &format!("{SNAPSHOT}&source=extension")
            )),
            Some(BROWSER_BUNDLED)
        );
        assert_eq!(
            tab_plugin(&reference(
                BROWSER_CURATED,
                &format!("{SNAPSHOT}&source=extension")
            )),
            None
        );
    }

    #[test]
    fn rejects_unknown_owner_kind_or_snapshot_fields() {
        assert_eq!(
            tab_plugin(&reference("plugin://unknown@openai-bundled", SNAPSHOT)),
            None
        );

        let mut wrong_kind = reference(BROWSER_BUNDLED, SNAPSHOT);
        wrong_kind.kind = ReferenceKind::Plugin;
        assert_eq!(tab_plugin(&wrong_kind), None);

        for query in [
            "mention=tab-v2&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.test",
            "mention=tab-v1&browserId=b&tabId=t&title=x",
            "mention=tab-v1&browserId=b&tabId=t&title=x&url=https%3A%2F%2Fexample.test&extra=1",
            "mention=tab-v1&browserId=b&browserId=other&tabId=t&title=x&url=https%3A%2F%2Fexample.test",
            "mention=tab-v1&browserId=&tabId=t&title=x&url=https%3A%2F%2Fexample.test",
            "mention=tab-v1&browserId=%20&tabId=t&title=x&url=https%3A%2F%2Fexample.test",
            "mention=tab-v1&browserId=b&tabId=%20&title=x&url=https%3A%2F%2Fexample.test",
            "mention=tab-v1&browserId=b&tabId=t&title=x&url=%20",
        ] {
            assert_eq!(
                tab_plugin(&reference(BROWSER_BUNDLED, query)),
                None,
                "{query}"
            );
        }
    }

    #[test]
    fn keeps_the_snapshot_exact_and_rejects_control_characters() {
        let link = format!(
            "{BROWSER_BUNDLED}?mention=tab-v1&browserId=b%2B1&tabId=t%2F2&title=Example%20page&url=https%3A%2F%2Fexample.test%2F%3Fa%3D1%26b%3D2"
        );
        let snapshot = ComposerReference {
            kind: ReferenceKind::Tab,
            name: "Example page".into(),
            path: link.clone(),
        };
        let query = snapshot.path.split_once('?').map_or("", |(_, query)| query);
        let fields = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect::<BTreeMap<_, _>>();
        assert_eq!(fields.get("browserId").map(String::as_str), Some("b+1"));
        assert_eq!(fields.get("tabId").map(String::as_str), Some("t/2"));
        assert_eq!(
            fields.get("title").map(String::as_str),
            Some(snapshot.name.as_str())
        );
        assert_eq!(tab_plugin(&snapshot), Some(BROWSER_BUNDLED));

        let control = reference(
            BROWSER_BUNDLED,
            "mention=tab-v1&browserId=b&tabId=t&title=bad%0Atitle&url=https%3A%2F%2Fexample.test",
        );
        assert_eq!(tab_plugin(&control), None);
    }

    #[test]
    fn binds_the_reference_name_to_snapshot_title_or_url_fallback() {
        let mut mismatched = reference(BROWSER_BUNDLED, SNAPSHOT);
        mismatched.name = "A different page".into();
        assert_eq!(tab_plugin(&mismatched), None);

        let fallback = reference(
            BROWSER_BUNDLED,
            "mention=tab-v1&browserId=b-1&tabId=t-2&title=&url=https%3A%2F%2Fexample.test%2F",
        );
        assert_eq!(fallback.name, "https://example.test/");
        assert_eq!(tab_plugin(&fallback), Some(BROWSER_BUNDLED));

        let mut wrong_fallback = fallback;
        wrong_fallback.name = "Untitled page".into();
        assert_eq!(tab_plugin(&wrong_fallback), None);
    }
}

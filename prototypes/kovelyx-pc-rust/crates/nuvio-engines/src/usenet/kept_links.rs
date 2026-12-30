//! `UsenetKeptLinks.kt`: a built-in release's NZB link as Reuse Last Link keeps it, outside the
//! sources: each indexer API key in it is replaced by a reference to its indexer, wherever the
//! indexer put the key in the link. [`with_api_keys`] puts today's key back. NuvioTV's form.

use std::sync::LazyLock;

use regex::Regex;

use super::model::{UsenetIndexer, UsenetSourceConfiguration};

// Braces are never left bare in a URL, so a reference cannot be mistaken for part of one.
const KEY_REFERENCE: &str = "{indexer-key:";
static KEY_REFERENCES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{indexer-key:([^}]+)\}").expect("key references"));
/// Shorter values could match unrelated parts of a link.
const MIN_REFERENCED_KEY: usize = 8;

/// `withoutApiKeys`.
pub fn without_api_keys(nzb_url: &str, config: &UsenetSourceConfiguration) -> String {
    let mut indexers: Vec<&UsenetIndexer> = config
        .indexers
        .iter()
        .filter(|indexer| indexer.api_key.encode_utf16().count() >= MIN_REFERENCED_KEY)
        .collect();
    indexers.sort_by_key(|indexer| std::cmp::Reverse(indexer.api_key.encode_utf16().count()));
    indexers.into_iter().fold(nzb_url.to_owned(), |url, indexer| {
        url.replace(&indexer.api_key, &format!("{KEY_REFERENCE}{}}}", indexer.id))
    })
}

/// `withApiKeys`: `None` when a referenced indexer was removed or has no key any more.
pub fn with_api_keys(stored: &str, config: &UsenetSourceConfiguration) -> Option<String> {
    let mut missing = false;
    let url = KEY_REFERENCES.replace_all(stored, |captures: &regex::Captures<'_>| {
        let key = config
            .indexers
            .iter()
            .find(|indexer| indexer.id == captures[1])
            .map(|indexer| indexer.api_key.clone())
            .unwrap_or_default();
        if key.is_empty() {
            missing = true;
        }
        key
    });
    (!missing).then(|| url.into_owned())
}

/// `indexerOf`: the indexer a kept link names, if it is still set up.
pub fn indexer_of<'a>(stored: &str, config: &'a UsenetSourceConfiguration) -> Option<&'a UsenetIndexer> {
    let id = KEY_REFERENCES.captures(stored)?.get(1)?.as_str().to_owned();
    config.indexers.iter().find(|indexer| indexer.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    // `UsenetKeptLinksTest`.
    #[test]
    fn keys_leave_kept_links_and_come_back() {
        let config = UsenetSourceConfiguration {
            indexers: vec![UsenetIndexer {
                id: "idx".into(),
                api_key: "SECRETKEY123".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let kept = without_api_keys("https://indexer.example/get?id=1&apikey=SECRETKEY123", &config);
        assert_eq!(kept, "https://indexer.example/get?id=1&apikey={indexer-key:idx}");
        assert_eq!(
            with_api_keys(&kept, &config).as_deref(),
            Some("https://indexer.example/get?id=1&apikey=SECRETKEY123")
        );
        assert_eq!(indexer_of(&kept, &config).map(|i| i.id.as_str()), Some("idx"));
        assert_eq!(with_api_keys(&kept, &UsenetSourceConfiguration::default()), None);
        // Short keys are left alone.
        let short = UsenetSourceConfiguration {
            indexers: vec![UsenetIndexer {
                api_key: "abc".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            without_api_keys("https://x.example/abc", &short),
            "https://x.example/abc"
        );
    }
}

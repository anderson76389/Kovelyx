//! `BuiltInUsenetOrder.kt`: where built-in Usenet sits among the installed addons. Its place is
//! kept with the device-local Usenet sources, never in the synced addon order, as the addons
//! placed above it: it follows the lowest of those still installed. NuvioTV's rules.

use std::collections::HashSet;

fn key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_lowercase()
}

/// `index`: where in `addon_urls` built-in Usenet is listed; after them all when never moved.
pub fn index(addon_urls: &[String], addons_above: Option<&[String]>) -> usize {
    let Some(above) = addons_above else {
        return addon_urls.len();
    };
    let above: HashSet<String> = above.iter().map(|url| key(url)).collect();
    addon_urls
        .iter()
        .rposition(|url| above.contains(&key(url)))
        .map_or(0, |last| last + 1)
}

/// `sourceOrder`: `addon_names` in stream-source order, with `usenet_name` at its place.
pub fn source_order(
    addon_names: &[String],
    addon_urls: &[String],
    usenet_name: Option<&str>,
    addons_above: Option<&[String]>,
) -> Vec<String> {
    let mut names = addon_names.to_vec();
    if let Some(name) = usenet_name {
        let at = index(addon_urls, addons_above).min(names.len());
        names.insert(at, name.to_owned());
    }
    names
}

/// `Move`: the addon order, and the addons now above built-in Usenet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub addon_urls: Vec<String>,
    pub addons_above: Vec<String>,
}

/// `move`: moves the addon `url`, or built-in Usenet when `url` is `None`, one place up (-1) or
/// down (+1). `None` when it is already at that end.
pub fn move_item(
    addon_urls: &[String],
    usenet_index: usize,
    url: Option<&str>,
    direction: i32,
) -> Option<Move> {
    let mut combined: Vec<Option<String>> = addon_urls.iter().cloned().map(Some).collect();
    combined.insert(usenet_index.min(combined.len()), None);
    let from = combined.iter().position(|item| item.as_deref() == url)?;
    let to = from as i64 + i64::from(direction);
    if to < 0 || to >= combined.len() as i64 {
        return None;
    }
    let item = combined.remove(from);
    combined.insert(to as usize, item);
    let usenet_at = combined.iter().position(Option::is_none).unwrap_or(0);
    Some(Move {
        addon_urls: combined.iter().flatten().cloned().collect(),
        addons_above: combined[..usenet_at].iter().flatten().cloned().collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn urls(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    // `BuiltInUsenetOrderTest`.
    #[test]
    fn follows_the_lowest_addon_above_it() {
        let addons = urls(&["https://a.example/", "https://b.example", "https://c.example"]);
        assert_eq!(index(&addons, None), 3);
        assert_eq!(index(&addons, Some(&urls(&["HTTPS://B.example/"]))), 2);
        assert_eq!(index(&addons, Some(&urls(&["https://gone.example"]))), 0);
        assert_eq!(
            source_order(
                &urls(&["A", "B", "C"]),
                &addons,
                Some("Built-in Usenet"),
                Some(&urls(&["https://a.example"]))
            ),
            urls(&["A", "Built-in Usenet", "B", "C"])
        );
    }

    #[test]
    fn moves_usenet_or_an_addon() {
        let addons = urls(&["a", "b"]);
        let moved = move_item(&addons, 2, None, -1).unwrap();
        assert_eq!(moved.addon_urls, urls(&["a", "b"]));
        assert_eq!(moved.addons_above, urls(&["a"]));
        let moved = move_item(&addons, 1, Some("b"), -1).unwrap();
        assert_eq!(moved.addon_urls, urls(&["a", "b"]));
        assert_eq!(moved.addons_above, urls(&["a", "b"]));
        assert!(move_item(&addons, 0, None, -1).is_none());
    }
}

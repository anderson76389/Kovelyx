//! Round trips of the collections JSON against upstream (cloud sync audit CS-03, review finding
//! RCS-01).
//!
//! `upstream_collections()` is the array upstream pushes (`CollectionJsonPreserver.merge` with
//! `Json { encodeDefaults = true }`, explicit nulls, `CollectionModels.kt` @ `9419c682c`): every
//! property, each folder's `sources` / `catalogSources` as its resolved lists, and keys another
//! client wrote at collection, folder, source and catalog-source level.

use super::*;
use serde_json::{Value, json};

fn filters() -> Value {
    json!({
        "withGenres": "28", "withoutGenres": null, "releaseDateGte": "2020-01-01",
        "releaseDateLte": null, "voteAverageGte": 7.0, "voteAverageLte": null,
        "voteCountGte": 100, "withOriginalLanguage": "en", "withOriginCountry": null,
        "withKeywords": null, "withoutKeywords": null, "withCompanies": null,
        "withoutCompanies": null, "withNetworks": null, "year": 2021, "watchRegion": "PT",
        "withWatchProviders": "8", "withoutWatchProviders": null
    })
}

fn addon_source() -> Value {
    json!({"provider": "addon", "addonId": "org.a", "type": "movie", "catalogId": "top",
        "genre": "Action", "tmdbSourceType": null, "title": "Top", "tmdbId": null,
        "traktListId": null, "mediaType": null, "sortBy": null, "sortHow": null, "filters": null})
}

fn upstream_collections() -> Value {
    let mut tmdb = json!({"provider": "tmdb", "addonId": null, "type": null, "catalogId": null,
        "genre": null, "tmdbSourceType": "DISCOVER", "title": "Best", "tmdbId": null,
        "traktListId": null, "mediaType": "movie", "sortBy": "popularity.desc", "sortHow": null,
        "filters": filters(), "tvBadge": 1});
    tmdb["filters"]["voteAverageGte"] = json!(7.5);
    let trakt = json!({"provider": "trakt", "addonId": null, "type": null, "catalogId": null,
        "genre": null, "tmdbSourceType": null, "title": "List", "tmdbId": null,
        "traktListId": 12345, "mediaType": "movie", "sortBy": "rank", "sortHow": "asc",
        "filters": null});
    json!([
        {"id": "c1", "title": "Movies", "backdropImageUrl": null, "pinToTop": true,
         "viewMode": "ROWS", "showAllTab": false, "tvOnlyLayout": {"rows": 2},
         "folders": [
            {"id": "f1", "title": "Mixed", "coverImageUrl": "https://img/c.jpg", "focusGifUrl": null,
             "focusGifEnabled": false, "coverEmoji": null, "tileShape": "landscape",
             "hideTitle": true, "sources": [addon_source(), tmdb, trakt],
             "catalogSources": [{"addonId": "org.a", "type": "movie", "catalogId": "top",
                "genre": "Action", "tvPinned": true}],
             "heroBackdropUrl": null, "heroVideoUrl": "https://v/h.mp4", "titleLogoUrl": null,
             "tvFocusEffect": "glow"}
         ]},
        {"id": "c2", "title": "Empty", "backdropImageUrl": "https://img/b.jpg", "pinToTop": false,
         "viewMode": "TABBED_GRID", "showAllTab": true, "folders": []}
    ])
}

/// CS-03 round trip: an upstream array pulled by the port (`applyFromRemote`) and saved again
/// without edits is byte-for-byte the same value; a local edit changes only what it edits.
#[test]
fn upstream_collections_survive_a_pull_and_a_local_save() {
    let remote = upstream_collections();
    let pulled = deduplicated_by_id(decode_collections(&remote.to_string()).unwrap());
    let stored = merge_collections_json(&remote, &pulled);
    assert_eq!(stored, remote);

    let mut edited = decode_collections(&stored.to_string()).unwrap();
    edited[0].title = "Films".into();
    edited[0].folders[0].sources.pop(); // remove the Trakt list
    let pushed = merge_collections_json(&stored, &edited);
    let mut expected = remote.clone();
    expected[0]["title"] = json!("Films");
    expected[0]["folders"][0]["sources"].as_array_mut().unwrap().pop();
    assert_eq!(pushed, expected);
}

/// Data written by the port is readable by upstream: a collection created on the port (no raw
/// JSON) carries every `CollectionModels.kt` property with the kotlinx JSON kind.
#[test]
fn port_collections_carry_every_upstream_property() {
    let created: Vec<Collection> = serde_json::from_value(json!([{"id": "n1", "title": "New",
        "folders": [{"id": "nf", "title": "Folder", "sources": [
            {"provider": "tmdb", "tmdbSourceType": "LIST", "tmdbId": 42, "mediaType": "tv",
             "filters": {"year": 2020, "unknownFilter": 1}},
            {"provider": "addon", "addonId": "org.a", "type": "series", "catalogId": "x",
             "genre": " none "}]}]}]))
    .unwrap();
    let pushed = merge_collections_json(&json!([]), &created);
    let keys = |value: &Value| {
        let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    };
    let sorted = |names: &[&str]| {
        let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        names.sort();
        names
    };
    assert_eq!(
        keys(&pushed[0]),
        sorted(&[
            "id",
            "title",
            "backdropImageUrl",
            "pinToTop",
            "viewMode",
            "showAllTab",
            "folders"
        ])
    );
    let folder = &pushed[0]["folders"][0];
    assert_eq!(
        keys(folder),
        sorted(&[
            "id",
            "title",
            "coverImageUrl",
            "focusGifUrl",
            "focusGifEnabled",
            "coverEmoji",
            "tileShape",
            "hideTitle",
            "sources",
            "catalogSources",
            "heroBackdropUrl",
            "heroVideoUrl",
            "titleLogoUrl"
        ])
    );
    assert_eq!(folder["focusGifEnabled"], json!(true));
    assert_eq!(folder["tileShape"], json!("poster"));
    let tmdb = &folder["sources"][0];
    assert_eq!(keys(tmdb).len(), 13);
    assert_eq!(keys(&tmdb["filters"]).len(), 18);
    assert!(tmdb["filters"].get("unknownFilter").is_none());
    assert_eq!(tmdb["tmdbId"], json!(42));
    // `addonCatalogSource` normalizes the genre ("none" is no genre).
    assert_eq!(
        folder["catalogSources"],
        json!([{"addonId": "org.a", "type": "series", "catalogId": "x", "genre": null}])
    );
}

/// Review finding RCS-01 (regression of CS-03): the editor removes a source from `sources` only
/// (`CollectionsPage.svelte` `removeFolderSourceAt`). Upstream edits through `withSources`, which
/// rewrites `catalogSources` from the new list (`CollectionEditorRepository.kt:884-887`); before the
/// fix, removing every source saved `sources: []` with the old `catalogSources`, `resolvedSources`
/// fell back to them and the removed source was pushed again.
#[test]
fn removing_every_source_in_the_editor_does_not_resurrect_it() {
    let stored = json!([{"id": "c", "title": "C", "folders": [{"id": "f", "title": "F",
        "sources": [addon_source()],
        "catalogSources": [{"addonId": "org.a", "type": "movie", "catalogId": "top",
            "genre": "Action"}]}]}]);
    // `collections_list`, then what the editor sends: the folder with `sources` filtered.
    let mut ui = collections_for_editor(decode_collections(&stored.to_string()).unwrap());
    ui[0].folders[0].sources.clear();
    // `collections_save`.
    let pushed = merge_collections_json(&stored, &collections_from_editor(ui));
    assert_eq!(pushed[0]["folders"][0]["sources"], json!([]));
    assert_eq!(pushed[0]["folders"][0]["catalogSources"], json!([]));
}

/// Review finding RCS-01: a folder with only legacy `catalogSources` is edited from its resolved
/// sources (`folder.resolvedSources + source`, `CollectionEditorRepository.kt:266`), so toggling a
/// catalog keeps the legacy ones.
#[test]
fn toggling_a_catalog_keeps_the_legacy_sources_of_a_folder() {
    let stored = json!([{"id": "c", "title": "C", "folders": [{"id": "f", "title": "F",
        "sources": [],
        "catalogSources": [{"addonId": "org.b", "type": "series", "catalogId": "b",
            "genre": null, "otherClient": 1}]}]}]);
    let mut ui = collections_for_editor(decode_collections(&stored.to_string()).unwrap());
    assert_eq!(ui[0].folders[0].sources.len(), 1);
    assert_eq!(ui[0].folders[0].sources[0].addon_id.as_deref(), Some("org.b"));
    // `toggleFolderCatalog` appends to `sources`.
    let mut added = ui[0].folders[0].sources[0].clone();
    added.addon_id = Some("org.c".into());
    added.catalog_id = Some("c".into());
    ui[0].folders[0].sources.push(added);
    let pushed = merge_collections_json(&stored, &collections_from_editor(ui));
    let folder = &pushed[0]["folders"][0];
    let ids = |list: &Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|source| source["addonId"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&folder["sources"]), ["org.b", "org.c"]);
    assert_eq!(ids(&folder["catalogSources"]), ["org.b", "org.c"]);
    // The other client's key on the legacy catalog source survives.
    assert_eq!(folder["catalogSources"][0]["otherClient"], json!(1));
}

/// Reading upstream collections for the editor and saving them untouched changes nothing.
#[test]
fn an_untouched_editor_save_keeps_upstream_collections() {
    let remote = upstream_collections();
    let ui = collections_for_editor(decode_collections(&remote.to_string()).unwrap());
    assert_eq!(
        merge_collections_json(&remote, &collections_from_editor(ui)),
        remote
    );
}

/// Review RCOL-05: `CollectionMobileSettingsRepository` keeps the "Show GIF when configured"
/// overrides apart from the collections JSON, in upstream's payload shape.
#[test]
fn folder_gif_overrides_follow_collection_mobile_settings() {
    // `StoredCollectionMobileSettingsPayload` as kotlinx writes it (`encodeDefaults = true`).
    let payload = r#"{"folder_gif_overrides":[{"collection_id":"c1","folder_id":"f2","enabled":false},{"collection_id":"","folder_id":"x","enabled":false}]}"#;
    let mut settings = CollectionMobileSettings::decode(Some(payload));
    assert!(!settings.is_folder_gif_enabled(" c1 ", "f2"));
    assert!(settings.is_folder_gif_enabled("c1", "f1"));
    assert_eq!(
        settings.encode(),
        r#"{"folder_gif_overrides":[{"collection_id":"c1","folder_id":"f2","enabled":false}]}"#
    );
    assert_eq!(
        CollectionMobileSettings::decode(Some("not json")),
        CollectionMobileSettings::default()
    );

    let remote = upstream_collections();
    let mut collections = settings.apply_to_collections(decode_collections(&remote.to_string()).unwrap());
    assert!(collections[0].folders[0].mobile_focus_gif_enabled);
    // The override never enters the collections JSON, and `focusGifEnabled` stays as loaded.
    collections[0].folders[0].mobile_focus_gif_enabled = false;
    assert_eq!(merge_collections_json(&remote, &collections), remote);

    settings.replace_collection_folder_gif_settings("c1", &collections[0].folders);
    assert!(!settings.is_folder_gif_enabled("c1", "f1"));
    assert!(settings.is_folder_gif_enabled("c1", "f2"));
    collections[0].folders[0].mobile_focus_gif_enabled = true;
    settings.replace_collection_folder_gif_settings("c1", &collections[0].folders);
    assert_eq!(settings.encode(), "");
}

//! The adapter against a server that answers as `services/kovelyx-cloudflare` does.
use crate::{Accounts, AuthError, tests::account_with_key};
use nuvio_storage::Database;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

const TOKEN: &str = "lasting-session-token";
const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";

fn row(seq: i64, category: &str, key: &str, payload: Value) -> Value {
    json!({ "category": category, "itemKey": key, "payload": payload, "revision": 1,
        "deleted": false, "updatedAt": 1_000 + seq, "syncSeq": seq })
}

async fn server(rows: Vec<Value>) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/auth/sign-in/email"))
        .and(header("origin", server.uri().as_str()))
        .and(body_json(
            json!({ "email": "me@example.invalid", "password": "fixture" }),
        ))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-auth-token", TOKEN)
                .set_body_json(
                    json!({ "token": "short", "user": { "id": "u1", "email": "me@example.invalid" } }),
                ),
        )
        .mount(&server)
        .await;
    let session = format!("Bearer {TOKEN}");
    Mock::given(method("GET"))
        .and(path("/v1/profiles"))
        .and(header("authorization", session.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "profiles": [
            { "id": FIRST, "displayName": "Salon", "avatarPath": "a1", "backgroundPath": null, "pinEnabled": false },
            { "id": SECOND, "displayName": "Chambre", "avatarPath": null, "backgroundPath": "b2", "pinEnabled": true }
        ]})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/sync"))
        .and(query_param("mode", "delta"))
        .and(query_param("profileId", SECOND))
        .respond_with(move |request: &Request| {
            let since: i64 = request
                .url
                .query_pairs()
                .find(|(name, _)| name == "since")
                .unwrap()
                .1
                .parse()
                .unwrap();
            let left: Vec<_> = rows
                .iter()
                .filter(|row| row["syncSeq"].as_i64().unwrap() > since)
                .collect();
            let page: Vec<_> = left.iter().take(25).collect();
            let next = page.last().map_or(json!(since), |row| row["syncSeq"].clone());
            ResponseTemplate::new(200).set_body_json(json!({
                "syncVersion": 1, "items": page, "nextSince": next, "partial": left.len() > 25
            }))
        })
        .mount(&server)
        .await;
    server
}

async fn signed_in(server: &MockServer) -> Accounts {
    let accounts = account_with_key(server, super::KEY);
    let user = accounts.sign_in("me@example.invalid", "fixture").await.unwrap();
    assert_eq!(user.id, "u1");
    accounts
}

/// Whatever the app did, the account only ever saw questions.
async fn only_read(server: &MockServer) {
    for request in server.received_requests().await.unwrap() {
        let allowed = ["/api/auth/sign-in/email", "/v1/profile-pin/verify"];
        assert!(
            request.method.as_str() == "GET" || allowed.contains(&request.url.path()),
            "{} {}",
            request.method,
            request.url
        );
    }
}

#[tokio::test]
async fn profiles_follow_the_order_of_the_account_with_their_private_pictures() {
    let server = server(vec![]).await;
    let accounts = signed_in(&server).await;
    let state = accounts.pull_profiles().await.unwrap();
    let found: Vec<_> = state
        .profiles
        .iter()
        .map(|p| (p.profile_index, p.name.as_str(), p.pin_enabled))
        .collect();
    assert_eq!(found, [(1, "Salon", false), (2, "Chambre", true)]);
    let avatar = state.profiles[0].avatar_url.clone().unwrap();
    assert_eq!(
        avatar,
        format!(
            "{}/v1/profile-media?profileId={FIRST}&kind=avatar&version=a1",
            server.uri()
        )
    );
    assert!(!avatar.contains(TOKEN));
    assert_eq!(state.profiles[0].profile_background_url, None);
    assert!(
        state.profiles[1]
            .profile_background_url
            .as_deref()
            .unwrap()
            .contains("kind=background")
    );
    only_read(&server).await;
}

#[tokio::test]
async fn a_wrong_password_is_said_in_words() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth/sign-in/email"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "code": "INVALID" })))
        .mount(&server)
        .await;
    let accounts = account_with_key(&server, super::KEY);
    let error = accounts.sign_in("me@example.invalid", "no").await.unwrap_err();
    assert!(matches!(error, AuthError::RejectedDetail(401, words) if words.contains("mot de passe")));
}

#[tokio::test]
async fn the_rows_of_the_profile_are_translated_and_nothing_is_written() {
    let mut rows = vec![
        row(
            1,
            "addons",
            "installed",
            json!({ "items": [
            { "url": "https://b.invalid/manifest.json", "name": "B", "enabled": false },
            { "url": "https://a.invalid/manifest.json", "name": "", "enabled": true }] }),
        ),
        row(
            2,
            "profile_settings",
            "plugin_repositories_v1",
            json!({ "repositories": [
            { "url": "https://tv.invalid/m.json", "repo_type": "EXTERNAL_DEX" },
            { "url": "https://p.invalid/m.json" }] }),
        ),
        row(
            3,
            "watch_progress",
            "tt1_s1e2",
            json!({ "contentType": "series", "parentMetaId": "tt1",
            "parentMetaType": "series", "videoId": "tt1:1:2", "title": "T", "lastPositionMs": 5000,
            "durationMs": 10000, "lastUpdatedEpochMs": 77, "isCompleted": false, "seasonNumber": 1, "episodeNumber": 2 }),
        ),
        row(
            4,
            "watched_items",
            "movie:tt2:-1:-1",
            json!({ "id": "tt2", "type": "movie", "name": "Vu", "markedAtEpochMs": 9 }),
        ),
    ];
    for n in 5..60 {
        rows.push(row(n, "library", &format!("movie:tt{n}"), json!({ "id": format!("tt{n}"), "type": "movie",
            "name": "Film", "savedAtEpochMs": n, "banner": "https://i.invalid/b.jpg", "imdbRating": "7.5", "genres": ["Drame"] })));
    }
    let server = server(rows).await;
    let accounts = signed_in(&server).await;
    let addons = accounts.pull_addon_rows(2).await.unwrap();
    assert_eq!(
        addons
            .iter()
            .map(|a| (a.url.as_str(), a.enabled, a.sort_order))
            .collect::<Vec<_>>(),
        [
            ("https://b.invalid/manifest.json", false, 0),
            ("https://a.invalid/manifest.json", true, 1)
        ]
    );
    let plugins = accounts.pull_plugin_rows(2).await.unwrap();
    assert_eq!(plugins.len(), 1);
    let progress = accounts.pull_watch_progress(2).await.unwrap();
    assert_eq!(
        (
            progress[0].content_id.as_str(),
            progress[0].season,
            progress[0].position
        ),
        ("tt1", Some(1), 5000)
    );
    assert_eq!(progress[0].progress_key, "tt1_s1e2");
    let watched = accounts.pull_watched(2, 100).await.unwrap();
    assert_eq!((watched[0].content_id.as_str(), watched[0].season), ("tt2", None));
    let database = Database::open_in_memory().unwrap();
    assert!(accounts.pull_library(&database, 2).await.unwrap());
    assert_eq!(database.load_library(2).unwrap().len(), 55);
    assert_eq!(accounts.watched_delta_cursor(2).await.unwrap(), 59);
    // One reading of the account answered all of it: 59 rows are three pages.
    let asked = server.received_requests().await.unwrap();
    assert_eq!(asked.iter().filter(|r| r.url.path() == "/v1/sync").count(), 3);

    accounts.push_addons(2, &[]).await.unwrap();
    accounts.push_watch_progress(2, &progress).await.unwrap();
    accounts.push_watched(2, &watched).await.unwrap();
    accounts
        .delete_watch_progress(2, &["tt1_s1e2".into()])
        .await
        .unwrap();
    assert!(accounts.delete_profile(2).await.is_err());
    only_read(&server).await;
}

#[test]
fn a_removed_row_is_named_by_its_key() {
    let removed = |key: &str| super::Row {
        key: key.into(),
        payload: json!({}),
        deleted: true,
        updated: 5,
        seq: 6,
    };
    let watched = super::watched_row(&removed("series:kitsu:12:1:3")).unwrap();
    assert_eq!(
        (&watched["content_id"], &watched["season"], &watched["episode"]),
        (&json!("kitsu:12"), &json!(1), &json!(3))
    );
    assert_eq!(
        super::watched_row(&removed("movie:tt1:-1:-1")).unwrap()["season"],
        Value::Null
    );
    assert_eq!(
        super::library_row(&removed("movie:tmdb:4")).unwrap()["content_id"],
        "tmdb:4"
    );
    let progress = super::progress_row(&removed("tt1_s1e2")).unwrap();
    assert_eq!(
        (&progress["progress_key"], &progress["last_watched"]),
        (&json!("tt1_s1e2"), &json!(5))
    );
}

async fn with_collections(text: &str, pieces: [&str; 2]) -> MockServer {
    let hash: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let head = json!({ "schema": 1, "sha256": hash, "parts": 2, "utf8Bytes": text.len() });
    let server = server(vec![row(1, "preferences", "catalogue_collections", head)]).await;
    Mock::given(path("/v1/sync"))
        .and(query_param("snapshotKind", "collections"))
        .and(query_param("snapshotHash", hash.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "partial": false, "items": [
            { "payload": { "index": 1, "text": pieces[1] } }, { "payload": { "index": 0, "text": pieces[0] } }] })))
        .with_priority(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn the_collections_are_put_together_and_checked() {
    let text = r#"[{"id":"été","title":"Ma collection","folders":[{"id":"f","title":"F","sources":[{"provider":"tmdb","tmdbSourceType":"LIST","tmdbId":"8687275","title":"12"}]}]}]"#;
    let good = with_collections(text, [&text[..11], &text[11..]]).await;
    let accounts = signed_in(&good).await;
    let found = accounts.pull_collections(2).await.unwrap().unwrap();
    assert_eq!(found[0]["title"], "Ma collection");
    let source = &found[0]["folders"][0]["sources"][0];
    assert_eq!(
        (&source["tmdbId"], &source["title"]),
        (&json!(8_687_275), &json!("12"))
    );
    only_read(&good).await;

    let damaged = with_collections(text, [&text[..11], "]"]).await;
    let accounts = signed_in(&damaged).await;
    assert!(accounts.pull_collections(2).await.is_err());
}

#[tokio::test]
async fn an_ended_session_signs_out() {
    let server = MockServer::start().await;
    Mock::given(path("/v1/me"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({ "error": "Authentification requise" })),
        )
        .mount(&server)
        .await;
    let client = reqwest::Client::new();
    let request = client
        .post(format!("{}/auth/v1/token?grant_type=refresh_token", server.uri()))
        .json(&json!({ "refresh_token": TOKEN }))
        .build()
        .unwrap();
    let answer = super::Kovelyx::default().answer(&client, &request).await.unwrap();
    assert_eq!(answer.status(), 400);
    assert!(crate::invalid_refresh(&answer.text().await.unwrap()));
}

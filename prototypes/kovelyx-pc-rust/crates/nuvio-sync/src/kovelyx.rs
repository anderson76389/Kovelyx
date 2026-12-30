//! Kovelyx: the account server of Kovelyx (`services/kovelyx-cloudflare`) behind the questions this
//! app asks. The rest of the crate keeps speaking the dialect of Nuvio's server; what it asks a
//! Kovelyx server is answered here from the `/v1` endpoints.
//!
//! This is a trial beside the released app, so it only ever reads. Nothing in this file writes to
//! the account: what the app wants to send is acknowledged and stays on this computer, and what
//! needs an answer from the account (a new profile, a PIN) is refused in words.

use nuvio_core::private_media;
use reqwest::{Client, Request, Response, StatusCode, Url};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;

/// The public identifier that every Kovelyx server announces (`/.well-known/kovelyx`).
pub(super) const KEY: &str = "kovelyx-cloud";

/// The account is asked again for changes at most this often; one sync asks about ten questions.
const FRESH: Duration = Duration::from_secs(15);
const PAGE: usize = 25;
const MAX_ROWS: usize = 100_000;
/// `CATALOGUE_MAX_BYTES`, `CATALOGUE_MAX_PARTS` (`CatalogueSnapshotEngine.kt`).
const CATALOGUE_MAX_BYTES: u64 = 4_000_000;
const CATALOGUE_MAX_PARTS: u64 = 700;

const READ_ONLY: &str = "Version d’essai : elle ne modifie pas ton compte. Fais ce changement dans l’application Kovelyx habituelle.";

/// What cannot be answered: the status and the words for the app.
#[derive(Debug)]
struct Refused {
    status: StatusCode,
    body: Value,
    retry_after: Option<String>,
}

#[derive(Debug)]
enum Trouble {
    Refused(Refused),
    Transport(reqwest::Error),
}
type Answer<T = Value> = Result<T, Trouble>;

impl From<reqwest::Error> for Trouble {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error)
    }
}

fn refuse(status: StatusCode, words: &str) -> Trouble {
    Trouble::Refused(Refused {
        status,
        body: json!({ "error": words, "msg": words, "message": words }),
        retry_after: None,
    })
}
fn unreadable() -> Trouble {
    refuse(StatusCode::BAD_GATEWAY, "Réponse du serveur Kovelyx illisible.")
}

/// One row of the account (`kv_sync`).
#[derive(Clone, Debug)]
struct Row {
    key: String,
    payload: Value,
    deleted: bool,
    updated: i64,
    seq: i64,
}

/// The rows of one profile as last read.
struct Mirror {
    rows: HashMap<(String, String), Row>,
    cursor: i64,
    /// The server numbers its changes. An older one does not, and is read whole each time.
    numbered: bool,
    asked: Instant,
}

#[derive(Default)]
struct State {
    /// The account that everything below belongs to.
    token: String,
    /// The profiles in the order of the account: the first is number 1, as in the released app.
    profiles: Vec<Value>,
    mirrors: HashMap<String, Mirror>,
    /// The collections and the Home layout, by profile, kind and checksum.
    documents: HashMap<(String, &'static str), (String, Value)>,
}

#[derive(Default)]
pub(super) struct Kovelyx {
    state: Mutex<State>,
}

struct Call<'a> {
    client: &'a Client,
    base: String,
    token: String,
}

impl Call<'_> {
    fn url(&self, path: &str, query: &[(&str, &str)]) -> Answer<Url> {
        let mut url = Url::parse(&format!("{}{path}", self.base)).map_err(|_| unreadable())?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }

    async fn read(&self, request: reqwest::RequestBuilder) -> Answer {
        let response = request.send().await?;
        let status = response.status();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let text = response.text().await?;
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(body);
        }
        if status == StatusCode::UNAUTHORIZED {
            // The words `authorized_for_bounded` ends a session on after asking for a new one.
            return Err(refuse(status, "JWT expired"));
        }
        let words = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Le serveur Kovelyx n’a pas répondu.");
        let Trouble::Refused(mut refused) = refuse(status, words) else {
            unreachable!()
        };
        refused.retry_after = retry_after;
        Err(Trouble::Refused(refused))
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Answer {
        let url = self.url(path, query)?;
        self.read(self.client.get(url).bearer_auth(&self.token)).await
    }

    fn profile(&self, index: usize, row: &Value) -> Value {
        let id = text(row, "id");
        let picture = |field: &str, kind: &str| {
            let version = row.get(field)?.as_str().filter(|v| !v.trim().is_empty())?;
            let query = [("profileId", id), ("kind", kind), ("version", version)];
            let path = private_media::PATH.trim_end_matches('?');
            Some(self.url(path, &query).ok()?.to_string())
        };
        json!({
            "id": id,
            "profile_index": index + 1,
            "name": text(row, "displayName"),
            "avatar_url": picture("avatarPath", "avatar"),
            "profile_background_url": picture("backgroundPath", "background"),
            "pin_enabled": row.get("pinEnabled").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

fn text<'a>(row: &'a Value, field: &str) -> &'a str {
    row.get(field).and_then(Value::as_str).unwrap_or_default()
}
fn whole(row: &Value, field: &str) -> i64 {
    let number = |value: &Value| value.as_i64().or_else(|| value.as_f64().map(|n| n as i64));
    row.get(field).and_then(number).unwrap_or_default()
}

impl State {
    fn belongs_to(&mut self, token: &str) {
        if self.token != token {
            *self = Self {
                token: token.to_owned(),
                ..Self::default()
            };
        }
    }

    async fn read_profiles(&mut self, call: &Call<'_>) -> Answer<()> {
        let found = call.get("/v1/profiles", &[]).await?;
        let rows = found
            .get("profiles")
            .and_then(Value::as_array)
            .ok_or_else(unreadable)?;
        self.profiles = rows.iter().take(crate::MAX_PROFILES as usize).cloned().collect();
        Ok(())
    }

    /// The account's identifier of the profile with this number.
    async fn profile_id(&mut self, call: &Call<'_>, index: i64) -> Answer<String> {
        if self.profiles.is_empty() {
            self.read_profiles(call).await?;
        }
        let place = usize::try_from(index - 1).ok();
        let row = place.and_then(|place| self.profiles.get(place));
        row.map(|row| text(row, "id").to_owned())
            .filter(|id| !id.is_empty())
            .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "Profil introuvable."))
    }

    /// Brings the rows of a profile up to date (`CloudflareAccountClient.synchronizeAll`).
    async fn rows(&mut self, call: &Call<'_>, id: &str) -> Answer<&Mirror> {
        let known = self.mirrors.get(id);
        if known.is_none_or(|mirror| mirror.asked.elapsed() >= FRESH) {
            let next = match self.mirrors.remove(id).filter(|mirror| mirror.numbered) {
                Some(mirror) => changes(call, id, mirror).await?,
                None => None,
            };
            let next = match next {
                Some(mirror) => mirror,
                None => everything(call, id).await?,
            };
            self.mirrors.insert(id.to_owned(), next);
        }
        self.mirrors.get(id).ok_or_else(unreadable)
    }

    /// The collections or the Home layout, which the account keeps in checked pieces.
    async fn document(&mut self, call: &Call<'_>, id: &str, kind: &'static str) -> Answer<Option<Value>> {
        let item = format!("catalogue_{kind}");
        let mirror = self.rows(call, id).await?;
        let Some(head) = mirror.get("preferences", &item).map(|row| row.payload.clone()) else {
            return Ok(None);
        };
        let hash = text(&head, "sha256").to_owned();
        let size = whole(&head, "utf8Bytes") as u64;
        let parts = whole(&head, "parts") as u64;
        let valid = whole(&head, "schema") == 1
            && hash.len() == 64
            && size <= CATALOGUE_MAX_BYTES
            && (1..=CATALOGUE_MAX_PARTS).contains(&parts);
        if !valid {
            return Err(unreadable());
        }
        let place = (id.to_owned(), kind);
        if let Some((known, document)) = self.documents.get(&place)
            && *known == hash
        {
            return Ok(Some(document.clone()));
        }
        let mut pieces: Vec<Option<String>> = vec![None; parts as usize];
        let mut offset = 0;
        loop {
            let from = offset.to_string();
            let query = [
                ("profileId", id),
                ("limit", "25"),
                ("offset", &from),
                ("snapshotKind", kind),
                ("snapshotHash", &hash),
            ];
            let page = call.get("/v1/sync", &query).await?;
            let items = page
                .get("items")
                .and_then(Value::as_array)
                .ok_or_else(unreadable)?;
            for item in items {
                let payload = item.get("payload").ok_or_else(unreadable)?;
                let index = usize::try_from(whole(payload, "index")).map_err(|_| unreadable())?;
                let piece = payload
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(unreadable)?;
                *pieces.get_mut(index).ok_or_else(unreadable)? = Some(piece.to_owned());
            }
            if items.len() < PAGE || page.get("partial").and_then(Value::as_bool) != Some(true) {
                break;
            }
            offset += items.len();
        }
        let pieces: Option<Vec<String>> = pieces.into_iter().collect();
        let whole_text = pieces.ok_or_else(unreadable)?.concat();
        let sum: String = Sha256::digest(whole_text.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if whole_text.len() as u64 != size || sum != hash {
            return Err(unreadable());
        }
        let mut document: Value = serde_json::from_str(&whole_text).map_err(|_| unreadable())?;
        if kind == "collections" {
            unquote_numbers(&mut document);
        }
        self.documents.insert(place, (hash, document.clone()));
        Ok(Some(document))
    }
}

impl Mirror {
    fn get(&self, category: &str, key: &str) -> Option<&Row> {
        self.rows
            .get(&(category.to_owned(), key.to_owned()))
            .filter(|row| !row.deleted)
    }

    fn put(&mut self, items: &[Value]) -> Answer<()> {
        for item in items {
            let updated = whole(item, "updatedAt");
            let row = Row {
                key: text(item, "itemKey").to_owned(),
                payload: item.get("payload").cloned().unwrap_or(Value::Null),
                deleted: item.get("deleted").and_then(Value::as_bool).unwrap_or(false),
                updated,
                seq: item.get("syncSeq").and_then(Value::as_i64).unwrap_or(updated),
            };
            self.cursor = self.cursor.max(row.seq);
            self.rows
                .insert((text(item, "category").to_owned(), row.key.clone()), row);
        }
        if self.rows.len() > MAX_ROWS {
            return Err(unreadable());
        }
        Ok(())
    }

    /// The rows of a category in the order they changed.
    fn all(&self, category: &str) -> Vec<&Row> {
        let mut rows: Vec<_> = self
            .rows
            .iter()
            .filter(|((of, _), _)| of == category)
            .map(|(_, row)| row)
            .collect();
        rows.sort_by(|a, b| (a.seq, &a.key).cmp(&(b.seq, &b.key)));
        rows
    }
}

fn items(page: &Value) -> Answer<&Vec<Value>> {
    page.get("items").and_then(Value::as_array).ok_or_else(unreadable)
}

/// What changed since `mirror`. Nothing when the server starts over and has to be read whole.
async fn changes(call: &Call<'_>, id: &str, mut mirror: Mirror) -> Answer<Option<Mirror>> {
    loop {
        let since = mirror.cursor.to_string();
        let query = [("profileId", id), ("mode", "delta"), ("since", &since)];
        let page = call.get("/v1/sync", &query).await?;
        let reset = page.get("reset").and_then(Value::as_bool) == Some(true);
        if reset || whole(&page, "syncVersion") != 1 {
            return Ok(None);
        }
        let before = mirror.cursor;
        mirror.put(items(&page)?)?;
        if page.get("partial").and_then(Value::as_bool) != Some(true) {
            mirror.asked = Instant::now();
            return Ok(Some(mirror));
        }
        if mirror.cursor <= before {
            return Err(unreadable());
        }
    }
}

async fn everything(call: &Call<'_>, id: &str) -> Answer<Mirror> {
    let empty = || Mirror {
        rows: HashMap::new(),
        cursor: 0,
        numbered: true,
        asked: Instant::now(),
    };
    if let Some(mirror) = changes(call, id, empty()).await? {
        return Ok(mirror);
    }
    let mut mirror = Mirror {
        numbered: false,
        ..empty()
    };
    let mut cursor = String::from("start");
    loop {
        let query = [("profileId", id), ("limit", "25"), ("profileCursor", &cursor)];
        let page = call.get("/v1/sync", &query).await?;
        mirror.put(items(&page)?)?;
        match page.get("nextCursor").and_then(Value::as_str) {
            Some(next) if next != cursor => cursor = next.to_owned(),
            Some(_) => return Err(unreadable()),
            None => break,
        }
    }
    mirror.asked = Instant::now();
    Ok(mirror)
}

/// Some lists of Ma-Collection have their number between quotes. The released app reads both; here
/// a single one would refuse all the collections.
fn unquote_numbers(value: &mut Value) {
    const NUMBERS: [&str; 6] = [
        "tmdbId",
        "traktListId",
        "voteAverageGte",
        "voteAverageLte",
        "voteCountGte",
        "year",
    ];
    match value {
        Value::Array(items) => items.iter_mut().for_each(unquote_numbers),
        Value::Object(fields) => {
            for (name, value) in fields {
                if let Some(text) = value.as_str().filter(|_| NUMBERS.contains(&name.as_str())) {
                    let number = serde_json::from_str(text.trim()).ok().filter(Value::is_number);
                    *value = number.unwrap_or(Value::Null);
                } else {
                    unquote_numbers(value);
                }
            }
        }
        _ => {}
    }
}

/// A number the account keeps as text, such as a rating.
fn decimal(row: &Value, field: &str) -> Value {
    match row.get(field) {
        Some(Value::Number(number)) => Value::Number(number.clone()),
        Some(Value::String(text)) => text.trim().parse::<f32>().map_or(Value::Null, |n| json!(n)),
        _ => Value::Null,
    }
}

fn library_row(row: &Row) -> Option<Map<String, Value>> {
    let from = &row.payload;
    let mut out = Map::new();
    if row.deleted {
        // `libraryItemKey`: the type, then the identifier, which can hold colons itself.
        let (kind, id) = row.key.split_once(':')?;
        out.insert("content_id".into(), json!(id));
        out.insert("content_type".into(), json!(kind));
        return Some(out);
    }
    if text(from, "id").is_empty() {
        return None;
    }
    let copied = [
        ("content_id", "id"),
        ("content_type", "type"),
        ("name", "name"),
        ("poster", "poster"),
        ("background", "banner"),
        ("logo", "logo"),
        ("description", "description"),
        ("release_info", "releaseInfo"),
        ("addon_base_url", "addonBaseUrl"),
    ];
    for (to, name) in copied {
        if let Some(value) = from.get(name).filter(|value| value.is_string()) {
            out.insert(to.into(), value.clone());
        }
    }
    let shape = Some(text(from, "posterShape")).filter(|shape| !shape.is_empty());
    out.insert("poster_shape".into(), json!(shape.unwrap_or("Poster")));
    out.insert("imdb_rating".into(), decimal(from, "imdbRating"));
    let genres = from.get("genres").filter(|genres| genres.is_array());
    out.insert("genres".into(), genres.cloned().unwrap_or(json!([])));
    out.insert("added_at".into(), json!(whole(from, "savedAtEpochMs")));
    Some(out)
}

fn progress_row(row: &Row) -> Option<Map<String, Value>> {
    let from = &row.payload;
    let mut out = Map::new();
    out.insert("progress_key".into(), json!(row.key));
    if row.deleted {
        out.insert("last_watched".into(), json!(row.updated));
        return Some(out);
    }
    if text(from, "parentMetaId").is_empty() {
        return None;
    }
    let kind = Some(text(from, "parentMetaType")).filter(|kind| !kind.is_empty());
    let kind = kind.unwrap_or_else(|| text(from, "contentType"));
    out.insert("content_id".into(), json!(text(from, "parentMetaId")));
    out.insert("content_type".into(), json!(kind));
    out.insert("video_id".into(), json!(text(from, "videoId")));
    for (to, name) in [("season", "seasonNumber"), ("episode", "episodeNumber")] {
        if let Some(number) = from.get(name).filter(|value| value.is_i64()) {
            out.insert(to.into(), number.clone());
        }
    }
    let duration = whole(from, "durationMs");
    let done = from.get("isCompleted").and_then(Value::as_bool) == Some(true);
    let position = whole(from, "lastPositionMs");
    // The position is all this app gets, so a film marked as seen has to be at its end.
    let position = if done { position.max(duration) } else { position };
    out.insert("position".into(), json!(position));
    out.insert("duration".into(), json!(duration));
    out.insert("last_watched".into(), json!(whole(from, "lastUpdatedEpochMs")));
    Some(out)
}

fn watched_row(row: &Row) -> Option<Map<String, Value>> {
    let from = &row.payload;
    let mut out = Map::new();
    if row.deleted {
        // `watchedKey`: type:identifier:season:episode, with -1 for none.
        let mut ends = row.key.rsplitn(3, ':');
        let episode: i32 = ends.next()?.parse().ok()?;
        let season: i32 = ends.next()?.parse().ok()?;
        let (kind, id) = ends.next()?.split_once(':')?;
        out.insert("content_id".into(), json!(id));
        out.insert("content_type".into(), json!(kind));
        out.insert("season".into(), json!((season >= 0).then_some(season)));
        out.insert("episode".into(), json!((episode >= 0).then_some(episode)));
        out.insert("watched_at".into(), json!(row.updated));
        return Some(out);
    }
    if text(from, "id").is_empty() {
        return None;
    }
    out.insert("content_id".into(), json!(text(from, "id")));
    out.insert("content_type".into(), json!(text(from, "type")));
    out.insert("title".into(), json!(text(from, "name")));
    for name in ["season", "episode"] {
        if let Some(number) = from.get(name).filter(|value| value.is_i64()) {
            out.insert(name.into(), number.clone());
        }
    }
    out.insert("watched_at".into(), json!(whole(from, "markedAtEpochMs")));
    Some(out)
}

type Shape = fn(&Row) -> Option<Map<String, Value>>;

fn snapshot(mirror: &Mirror, category: &str, shape: Shape, skip: i64, take: i64) -> Value {
    let rows = mirror
        .all(category)
        .into_iter()
        .filter(|row| !row.deleted)
        .filter_map(shape)
        .skip(usize::try_from(skip).unwrap_or(0))
        .take(usize::try_from(take).unwrap_or(usize::MAX));
    Value::Array(rows.map(Value::Object).collect())
}

fn delta(mirror: &Mirror, category: &str, shape: Shape, since: i64, take: i64) -> Value {
    let rows = mirror
        .all(category)
        .into_iter()
        .filter(|row| row.seq > since)
        .filter_map(|row| {
            let mut out = shape(row)?;
            let operation = if row.deleted { "delete" } else { "upsert" };
            out.insert("event_id".into(), json!(row.seq));
            out.insert("operation".into(), json!(operation));
            Some(Value::Object(out))
        })
        .take(usize::try_from(take).unwrap_or(usize::MAX));
    Value::Array(rows.collect())
}

/// The rows an address list (addons, plugin repositories) has in this app.
fn addresses(list: Option<&Value>) -> Value {
    let list = list.and_then(Value::as_array).into_iter().flatten();
    let rows = list
        .filter(|item| !text(item, "url").trim().is_empty())
        // `synchronizeCloudPlugins`: those only a television can run.
        .filter(|item| text(item, "repo_type") != "EXTERNAL_DEX")
        .enumerate();
    let rows = rows.map(|(place, item)| {
        json!({
            "url": text(item, "url"),
            "name": item.get("name").filter(|name| name.is_string()),
            "enabled": item.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            "sort_order": place,
        })
    });
    Value::Array(rows.collect())
}

fn session(id: &str, email: &str, token: &str) -> Value {
    json!({
        "access_token": token,
        // A Kovelyx session is one lasting token. "Refreshing" it is asking whether it still holds.
        "refresh_token": token,
        "expires_in": 3600,
        "user": { "id": id, "email": email, "is_anonymous": false },
    })
}

impl Kovelyx {
    /// Answers `request` in the words of Nuvio's server.
    pub(super) async fn answer(
        &self,
        client: &Client,
        request: &Request,
    ) -> Result<Response, reqwest::Error> {
        let (status, body, retry_after) = match self.route(client, request).await {
            Ok(body) => (StatusCode::OK, body, None),
            Err(Trouble::Refused(refused)) => (refused.status, refused.body, refused.retry_after),
            Err(Trouble::Transport(error)) => return Err(error),
        };
        let mut response = http::Response::builder()
            .status(status)
            .header("content-type", "application/json");
        if let Some(wait) = retry_after {
            response = response.header("retry-after", wait);
        }
        let response = response
            .body(body.to_string())
            .unwrap_or_else(|_| http::Response::new(String::new()));
        Ok(Response::from(response))
    }

    async fn route(&self, client: &Client, request: &Request) -> Answer {
        let url = request.url();
        let token = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or_default();
        let asked: Value = request
            .body()
            .and_then(reqwest::Body::as_bytes)
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or(Value::Null);
        let path = url.path();
        let Some((prefix, path)) = ["/auth/v1/", "/rest/v1/", "/functions/v1/", "/storage/v1/"]
            .iter()
            .find_map(|part| {
                path.split_once(part)
                    .map(|(prefix, rest)| (prefix, (*part, rest)))
            })
        else {
            return Err(refuse(StatusCode::NOT_FOUND, "Route inconnue."));
        };
        let call = Call {
            client,
            base: format!("{}{prefix}", url.origin().ascii_serialization()),
            token: token.to_owned(),
        };
        match path {
            ("/auth/v1/", "token") => self.sign_in(call, &asked).await,
            ("/auth/v1/", "user") => {
                let me = call.get("/v1/me", &[]).await?;
                Ok(json!({ "id": text(&me, "id"), "email": text(&me, "email"), "is_anonymous": false }))
            }
            ("/auth/v1/", "logout") => {
                private_media::set(None);
                *self.state.lock().await = State::default();
                let url = call.url("/api/auth/sign-out", &[])?;
                let request = client
                    .post(url)
                    .bearer_auth(&call.token)
                    .header("origin", &call.base);
                call.read(request.json(&json!({}))).await?;
                Ok(Value::Null)
            }
            ("/auth/v1/", "signup") => Err(refuse(
                StatusCode::FORBIDDEN,
                "Version d’essai : connecte-toi avec ton compte Kovelyx habituel.",
            )),
            ("/rest/v1/", path) => self.data(&call, url, path, &asked).await,
            _ => Err(refuse(StatusCode::CONFLICT, READ_ONLY)),
        }
    }

    async fn sign_in(&self, mut call: Call<'_>, asked: &Value) -> Answer {
        if let Some(token) = asked.get("refresh_token").and_then(Value::as_str) {
            call.token = token.to_owned();
            let me = match call.get("/v1/me", &[]).await {
                Err(Trouble::Refused(refused)) if refused.status == StatusCode::UNAUTHORIZED => {
                    return Err(refuse(StatusCode::BAD_REQUEST, "invalid_grant"));
                }
                me => me?,
            };
            private_media::set(Some((&call.base, token)));
            return Ok(session(text(&me, "id"), text(&me, "email"), token));
        }
        let url = call.url("/api/auth/sign-in/email", &[])?;
        let body = json!({
            "email": text(asked, "email").trim(),
            "password": text(asked, "password"),
        });
        // The server only accepts a sign-in that says it comes from its own address.
        let request = call.client.post(url).header("origin", &call.base).json(&body);
        let response = request.send().await?;
        let status = response.status();
        let header = |name: &str| {
            let value = response.headers().get(name)?.to_str().ok()?;
            Some(value.to_owned())
        };
        let (lasting, retry_after) = (header("set-auth-token"), header("retry-after"));
        let found: Value = serde_json::from_str(&response.text().await?).unwrap_or(Value::Null);
        if !status.is_success() {
            let words = match status.as_u16() {
                400 | 401 => "Adresse e-mail ou mot de passe incorrect.",
                403 => "Ce compte n’a pas accès à ce serveur Kovelyx.",
                429 => "Trop d’essais. Réessaie dans une minute.",
                _ => "Le serveur Kovelyx n’a pas répondu.",
            };
            let Trouble::Refused(mut refused) = refuse(status, words) else {
                unreachable!()
            };
            refused.retry_after = retry_after;
            return Err(Trouble::Refused(refused));
        }
        let user = found.get("user").unwrap_or(&Value::Null);
        let token = lasting
            .filter(|token| !token.trim().is_empty())
            .unwrap_or_else(|| text(&found, "token").to_owned());
        if text(user, "id").is_empty() || token.len() < 16 {
            return Err(unreadable());
        }
        private_media::set(Some((&call.base, &token)));
        Ok(session(text(user, "id"), text(user, "email"), &token))
    }

    async fn data(&self, call: &Call<'_>, url: &Url, path: &str, asked: &Value) -> Answer {
        let mut state = self.state.lock().await;
        state.belongs_to(&call.token);
        let state = &mut *state;
        let index = whole(asked, "p_profile_id");
        let number = |field: &str, default: i64| asked.get(field).and_then(Value::as_i64).unwrap_or(default);
        if matches!(path, "addons" | "plugins") {
            let index = url
                .query_pairs()
                .find(|(name, _)| name == "profile_id")
                .and_then(|(_, value)| value.strip_prefix("eq.")?.parse().ok())
                .unwrap_or_default();
            let id = state.profile_id(call, index).await?;
            let mirror = state.rows(call, &id).await?;
            return Ok(if path == "addons" {
                let row = mirror.get("addons", "installed");
                addresses(row.and_then(|row| row.payload.get("items")))
            } else {
                let row = mirror.get("profile_settings", "plugin_repositories_v1");
                addresses(row.and_then(|row| row.payload.get("repositories")))
            });
        }
        let Some(name) = path.strip_prefix("rpc/") else {
            return Err(refuse(StatusCode::CONFLICT, READ_ONLY));
        };
        let library: (&str, Shape) = ("library", library_row);
        let progress: (&str, Shape) = ("watch_progress", progress_row);
        let watched: (&str, Shape) = ("watched_items", watched_row);
        let rows = match name {
            "sync_pull_library" | "sync_pull_library_delta" => Some(library),
            "sync_pull_watch_progress" | "sync_pull_watch_progress_delta" => Some(progress),
            "sync_pull_watched_items" | "sync_pull_watched_items_delta" => Some(watched),
            _ => None,
        };
        if let Some((category, shape)) = rows {
            let id = state.profile_id(call, index).await?;
            let mirror = state.rows(call, &id).await?;
            if name.ends_with("_delta") {
                let since = number("p_since_event_id", 0);
                return Ok(delta(mirror, category, shape, since, number("p_limit", i64::MAX)));
            }
            let size = number("p_page_size", number("p_limit", i64::MAX));
            let skip = number("p_offset", (number("p_page", 1) - 1).max(0).saturating_mul(size));
            return Ok(snapshot(mirror, category, shape, skip, size));
        }
        match name {
            "sync_pull_profiles" => {
                state.read_profiles(call).await?;
                let rows = state.profiles.iter().enumerate();
                Ok(rows.map(|(place, row)| call.profile(place, row)).collect())
            }
            "sync_pull_profile_locks" => {
                state.read_profiles(call).await?;
                let rows = state.profiles.iter().enumerate().map(|(place, row)| {
                    let locked = row.get("pinEnabled").and_then(Value::as_bool);
                    json!({ "profile_index": place + 1, "pin_enabled": locked.unwrap_or(false) })
                });
                Ok(rows.collect())
            }
            "verify_profile_pin" => {
                let id = state.profile_id(call, index).await?;
                let url = call.url("/v1/profile-pin/verify", &[])?;
                let body = json!({ "profileId": id, "pin": text(asked, "p_pin") });
                let request = call.client.post(url).bearer_auth(&call.token).json(&body);
                let found = call.read(request).await?;
                Ok(json!({
                    "unlocked": found.get("unlocked").and_then(Value::as_bool).unwrap_or(false),
                    "retry_after_seconds": whole(&found, "retryAfterSeconds"),
                }))
            }
            "sync_get_library_delta_cursor"
            | "sync_get_watch_progress_delta_cursor"
            | "sync_get_watched_items_delta_cursor" => {
                let id = state.profile_id(call, index).await?;
                Ok(json!(state.rows(call, &id).await?.cursor))
            }
            "sync_pull_collections" => {
                let id = state.profile_id(call, index).await?;
                let found = state.document(call, &id, "collections").await?;
                Ok(found.map_or_else(|| json!([]), |found| json!([{ "collections_json": found }])))
            }
            "sync_pull_home_catalog_settings" => {
                let id = state.profile_id(call, index).await?;
                let found = state.document(call, &id, "layout").await?;
                Ok(found.map_or_else(|| json!([]), |found| json!([{ "settings_json": found }])))
            }
            "sync_pull_provider_credentials" => {
                let id = state.profile_id(call, index).await?;
                let found = match call.get("/v1/catalogue-access", &[("profileId", &id)]).await {
                    Ok(found) => found,
                    // The keys were shared by another account or have to be shared again.
                    Err(Trouble::Refused(refused)) if matches!(refused.status.as_u16(), 403 | 404 | 409) => {
                        Value::Null
                    }
                    Err(trouble) => return Err(trouble),
                };
                private_media::set_trakt_lists(text(&found, "traktClientId"));
                let key = text(&found, "tmdbKey");
                Ok(if key.is_empty() {
                    json!([])
                } else {
                    json!([{ "provider": "tmdb", "credential_json": { "api_key": key } }])
                })
            }
            // Asks the account for an answer that acknowledging would fake.
            "sync_push_profiles" | "sync_delete_profile_data" => Err(refuse(StatusCode::CONFLICT, READ_ONLY)),
            // Kept on this computer only.
            _ if name.starts_with("sync_push_") || name.starts_with("sync_delete_") => Ok(Value::Null),
            "register_current_device" => Ok(Value::Null),
            // What this server does not have: member gifts, media servers, the avatar catalog.
            _ if name.starts_with("sync_pull_") || name.starts_with("get_") => Ok(json!([])),
            _ => Err(refuse(StatusCode::CONFLICT, READ_ONLY)),
        }
    }
}

#[cfg(test)]
mod tests;

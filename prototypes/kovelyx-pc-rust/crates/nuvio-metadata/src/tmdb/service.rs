//! `TmdbService`: TMDB ↔ IMDb id resolution with in-memory caches.

use std::collections::HashMap;
use std::sync::Mutex;

use nuvio_net::HttpClient;
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// The TMDB API root `buildTmdbUrl` uses.
pub const TMDB_API_BASE: &str = "https://api.themoviedb.org/3/";

/// `buildTmdbUrl`: `api_key` first, then the non-blank query values, unencoded as upstream.
pub fn build_tmdb_url(base: &str, endpoint: &str, api_key: &str, query: &[(&str, &str)]) -> String {
    let mut params: Vec<(&str, &str)> = vec![("api_key", api_key)];
    for (key, value) in query {
        if value.trim().is_empty() {
            continue;
        }
        match params.iter_mut().find(|(existing, _)| existing == key) {
            Some(entry) => entry.1 = value,
            None => params.push((key, value)),
        }
    }
    let query = params
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    format!("{base}{}?{query}", endpoint.trim_start_matches('/'))
}

/// `normalizeMediaType`: `movie` / `tv`, anything else lower-cased.
pub fn normalize_media_type(media_type: &str) -> String {
    let lowered = media_type.trim().to_lowercase();
    match lowered.as_str() {
        "movie" | "film" => "movie".into(),
        "tv" | "series" | "show" | "tvshow" => "tv".into(),
        _ => lowered,
    }
}

#[derive(Deserialize)]
struct TmdbFindResponse {
    #[serde(rename = "movie_results", default)]
    movie_results: Vec<TmdbExternalResult>,
    #[serde(rename = "tv_results", default)]
    tv_results: Vec<TmdbExternalResult>,
}

#[derive(Deserialize)]
struct TmdbExternalResult {
    id: i64,
}

#[derive(Deserialize)]
struct TmdbExternalIdsResponse {
    #[serde(rename = "imdb_id", default)]
    imdb_id: Option<String>,
}

/// `TmdbService`. The caches live for the process, like the upstream object.
pub struct TmdbService {
    http: HttpClient,
    base: String,
    imdb_to_tmdb: Mutex<HashMap<String, String>>,
    tmdb_to_imdb: Mutex<HashMap<String, String>>,
}

impl TmdbService {
    pub fn new(http: HttpClient) -> Self {
        Self::with_base(http, TMDB_API_BASE)
    }

    /// A service against another API root (tests).
    pub fn with_base(http: HttpClient, base: &str) -> Self {
        Self {
            http,
            base: base.to_owned(),
            imdb_to_tmdb: Mutex::new(HashMap::new()),
            tmdb_to_imdb: Mutex::new(HashMap::new()),
        }
    }

    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    /// `buildTmdbUrl` against this service's root.
    pub fn url(&self, endpoint: &str, api_key: &str, query: &[(&str, &str)]) -> String {
        build_tmdb_url(&self.base, endpoint, api_key, query)
    }

    /// `fetch`: the decoded body, or `None` after logging the failure. The log names the
    /// endpoint only, so the API key in the URL never reaches it.
    pub async fn fetch<T: DeserializeOwned>(
        &self,
        endpoint: &str,
        api_key: &str,
        query: &[(&str, &str)],
    ) -> Option<T> {
        let url = self.url(endpoint, api_key, query);
        let result = match self.http.get_text(&url, &[], false).await {
            Ok(body) => serde_json::from_str::<T>(&body).map_err(|error| error.to_string()),
            Err(nuvio_net::NetError::Status { status, .. }) => Err(format!("HTTP {status}")),
            Err(nuvio_net::NetError::Timeout(_)) => Err("timed out".into()),
            Err(_) => Err("request failed".into()),
        };
        result
            .inspect_err(|error| log::warn!("TMDB request failed for {endpoint}: {error}"))
            .ok()
    }

    /// `ensureTmdbId`: a numeric id as is, an IMDb id (or the meta's IMDb fallback) through
    /// `find`, otherwise `None`.
    pub async fn ensure_tmdb_id(
        &self,
        api_key: &str,
        video_id: &str,
        media_type: &str,
        fallback_imdb_id: Option<&str>,
    ) -> Option<String> {
        let stripped = video_id.strip_prefix("tmdb:").unwrap_or(video_id);
        let stripped = stripped.strip_prefix("movie:").unwrap_or(stripped);
        let stripped = stripped.strip_prefix("series:").unwrap_or(stripped);
        let normalized = stripped
            .split(':')
            .next()
            .unwrap_or_default()
            .split('/')
            .next()
            .unwrap_or_default()
            .trim();
        if normalized.is_empty() {
            return None;
        }
        if normalized.chars().all(|c| c.is_ascii_digit()) {
            return Some(normalized.to_owned());
        }
        if starts_with_tt(normalized) {
            return self.imdb_to_tmdb(normalized, media_type, api_key).await;
        }
        let fallback = fallback_imdb_id
            .map(|id| id.trim().split(':').next().unwrap_or_default())
            .filter(|id| starts_with_tt(id));
        match fallback {
            Some(imdb_id) => self.imdb_to_tmdb(imdb_id, media_type, api_key).await,
            None => None,
        }
    }

    /// `tmdbToImdb`.
    pub async fn tmdb_to_imdb(&self, api_key: &str, tmdb_id: i64, media_type: &str) -> Option<String> {
        let media_type = normalize_media_type(media_type);
        let cache_key = format!("{tmdb_id}:{media_type}");
        if let Some(cached) = self.tmdb_to_imdb.lock().expect("tmdb cache").get(&cache_key) {
            return Some(cached.clone());
        }
        let endpoint = match media_type.as_str() {
            "tv" => format!("tv/{tmdb_id}/external_ids"),
            _ => format!("movie/{tmdb_id}/external_ids"),
        };
        let body: TmdbExternalIdsResponse = self.fetch(&endpoint, api_key, &[]).await?;
        let imdb_id = body
            .imdb_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())?;
        self.tmdb_to_imdb
            .lock()
            .expect("tmdb cache")
            .insert(cache_key, imdb_id.clone());
        self.imdb_to_tmdb
            .lock()
            .expect("tmdb cache")
            .insert(format!("{imdb_id}:{media_type}"), tmdb_id.to_string());
        Some(imdb_id)
    }

    async fn imdb_to_tmdb(&self, imdb_id: &str, media_type: &str, api_key: &str) -> Option<String> {
        let media_type = normalize_media_type(media_type);
        let cache_key = format!("{imdb_id}:{media_type}");
        if let Some(cached) = self.imdb_to_tmdb.lock().expect("tmdb cache").get(&cache_key) {
            return Some(cached.clone());
        }
        let body: TmdbFindResponse = self
            .fetch(
                &format!("find/{imdb_id}"),
                api_key,
                &[("external_source", "imdb_id")],
            )
            .await?;
        let first_movie = body.movie_results.first().map(|result| result.id);
        let first_tv = body.tv_results.first().map(|result| result.id);
        let result = match media_type.as_str() {
            "movie" => first_movie,
            "tv" => first_tv,
            _ => first_movie.or(first_tv),
        }
        .filter(|id| *id > 0)
        .map(|id| id.to_string());
        match &result {
            Some(id) => {
                self.imdb_to_tmdb
                    .lock()
                    .expect("tmdb cache")
                    .insert(cache_key, id.clone());
                self.tmdb_to_imdb
                    .lock()
                    .expect("tmdb cache")
                    .insert(format!("{id}:{media_type}"), imdb_id.to_owned());
            }
            None => log::debug!("No TMDB ID found for {imdb_id} ({media_type})"),
        }
        result
    }
}

fn starts_with_tt(value: &str) -> bool {
    value
        .get(..2)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("tt"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::NetConfig;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Serves canned JSON responses on 127.0.0.1 and returns the API root and the request lines.
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/3/", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap();
                let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                requests.push(request.lines().next().unwrap_or_default().to_owned());
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (base, handle)
    }

    fn service(base: &str) -> TmdbService {
        TmdbService::with_base(HttpClient::new(NetConfig::default()).unwrap(), base)
    }

    #[test]
    fn urls_put_the_key_first_and_skip_blank_values() {
        assert_eq!(
            build_tmdb_url(
                TMDB_API_BASE,
                "/find/tt1",
                "k",
                &[("external_source", "imdb_id"), ("language", " ")]
            ),
            "https://api.themoviedb.org/3/find/tt1?api_key=k&external_source=imdb_id"
        );
    }

    #[test]
    fn media_types_are_normalized() {
        assert_eq!(normalize_media_type(" Series "), "tv");
        assert_eq!(normalize_media_type("film"), "movie");
        assert_eq!(normalize_media_type("Anime"), "anime");
    }

    #[tokio::test]
    async fn numeric_ids_need_no_request() {
        let service = service("http://127.0.0.1:9/3/");
        assert_eq!(
            service
                .ensure_tmdb_id("k", "tmdb:603:1:2", "movie", None)
                .await
                .as_deref(),
            Some("603")
        );
        assert_eq!(
            service
                .ensure_tmdb_id("k", "series:1399/x", "tv", None)
                .await
                .as_deref(),
            Some("1399")
        );
        assert_eq!(service.ensure_tmdb_id("k", "kitsu:1", "tv", None).await, None);
        assert_eq!(service.ensure_tmdb_id("k", " ", "tv", None).await, None);
    }

    #[tokio::test]
    async fn imdb_ids_resolve_once_and_fill_both_caches() {
        let (base, server) = serve(vec![(
            200,
            r#"{"movie_results":[{"id":603}],"tv_results":[{"id":1399}]}"#,
        )]);
        let service = service(&base);
        assert_eq!(
            service
                .ensure_tmdb_id("k", "tt0133093:1:2", "series", None)
                .await
                .as_deref(),
            Some("1399")
        );
        // The second lookup is served from the cache: the canned server answers only once.
        assert_eq!(
            service
                .ensure_tmdb_id("k", "tt0133093", "tv", None)
                .await
                .as_deref(),
            Some("1399")
        );
        assert_eq!(
            service.tmdb_to_imdb("k", 1399, "tv").await.as_deref(),
            Some("tt0133093")
        );
        let requests = server.join().unwrap();
        assert_eq!(
            requests,
            ["GET /3/find/tt0133093?api_key=k&external_source=imdb_id HTTP/1.1"]
        );
    }

    #[tokio::test]
    async fn fallback_imdb_id_and_external_ids_are_used() {
        let (base, server) = serve(vec![
            (200, r#"{"movie_results":[{"id":0}],"tv_results":[]}"#),
            (200, r#"{"movie_results":[{"id":603}]}"#),
            (200, r#"{"imdb_id":" tt0133093 "}"#),
            (404, r#"{"status_code":34}"#),
        ]);
        let service = service(&base);
        assert_eq!(service.ensure_tmdb_id("k", "tt1", "movie", None).await, None);
        assert_eq!(
            service
                .ensure_tmdb_id("k", "kitsu:1", "movie", Some(" tt2:1 "))
                .await
                .as_deref(),
            Some("603")
        );
        assert_eq!(
            service.tmdb_to_imdb("k", 604, "movie").await.as_deref(),
            Some("tt0133093")
        );
        assert_eq!(service.tmdb_to_imdb("k", 605, "film").await, None);
        let requests = server.join().unwrap();
        assert_eq!(
            requests[1],
            "GET /3/find/tt2?api_key=k&external_source=imdb_id HTTP/1.1"
        );
        assert_eq!(requests[2], "GET /3/movie/604/external_ids?api_key=k HTTP/1.1");
        assert_eq!(requests[3], "GET /3/movie/605/external_ids?api_key=k HTTP/1.1");
    }
}

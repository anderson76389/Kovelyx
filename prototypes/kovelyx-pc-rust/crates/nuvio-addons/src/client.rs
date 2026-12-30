//! Addon HTTP client: manifest, catalog, meta and streams, with cancellation.

use nuvio_core::addons::{AddonCatalog, AddonManifest};
use nuvio_core::meta::MetaDetails;
use nuvio_core::streams::StreamItem;
use nuvio_net::HttpClient;
use tokio_util::sync::CancellationToken;

use crate::AddonError;
use crate::catalog::{CatalogPage, parse_catalog};
use crate::manifest::parse_manifest;
use crate::meta::parse_meta;
use crate::streams::parse_streams;
use crate::transport::{catalog_url, normalize_manifest_url, resource_url};

/// Extras for one catalog page, as `CatalogData` sends them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CatalogRequest {
    pub genre: Option<String>,
    pub search: Option<String>,
    pub skip: Option<u32>,
}

/// Fetches addon resources. Cheap to clone; the HTTP connection pool is shared.
#[derive(Debug, Clone)]
pub struct AddonClient {
    http: HttpClient,
}

impl AddonClient {
    pub fn new(http: HttpClient) -> Self {
        Self { http }
    }

    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    /// Normalizes the URL, downloads the manifest and parses it. `force_refresh` bypasses HTTP
    /// caches, as the addons screen does when the user asks for a refresh.
    pub async fn fetch_manifest(
        &self,
        raw_url: &str,
        force_refresh: bool,
    ) -> Result<AddonManifest, AddonError> {
        let url = normalize_manifest_url(raw_url)?;
        let payload = self.get_text(&url, force_refresh, None).await?;
        parse_manifest(&url, &payload)
    }

    /// Refreshes an already normalized manifest URL.
    pub async fn refresh_manifest(&self, manifest_url: &str) -> Result<AddonManifest, AddonError> {
        self.reload_manifest(manifest_url, true).await
    }

    /// `fetchAddonResponseText(url, forceRefresh)` + `AddonManifestParser.parse` for an installed
    /// (already normalized) manifest URL.
    pub async fn reload_manifest(
        &self,
        manifest_url: &str,
        force_refresh: bool,
    ) -> Result<AddonManifest, AddonError> {
        let payload = self.get_text(manifest_url, force_refresh, None).await?;
        parse_manifest(manifest_url, &payload)
    }

    pub async fn fetch_catalog(
        &self,
        manifest: &AddonManifest,
        catalog: &AddonCatalog,
        request: &CatalogRequest,
        cancel: Option<&CancellationToken>,
    ) -> Result<CatalogPage, AddonError> {
        let url = catalog_url(
            &manifest.transport_url,
            &catalog.kind,
            &catalog.id,
            request.genre.as_deref(),
            request.search.as_deref(),
            request.skip,
        );
        let payload = self.get_text(&url, false, cancel).await?;
        parse_catalog(&payload)
    }

    pub async fn fetch_meta(
        &self,
        manifest: &AddonManifest,
        kind: &str,
        id: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<MetaDetails, AddonError> {
        let url = resource_url(&manifest.transport_url, "meta", kind, id, None);
        let payload = self.get_text(&url, false, cancel).await?;
        parse_meta(&payload)
    }

    /// `fetchAddonResponseText(url, forceRefresh)`: a reload asks with `Cache-Control: no-cache`,
    /// so a cache in front of the addon answers afresh.
    pub async fn fetch_streams(
        &self,
        manifest: &AddonManifest,
        kind: &str,
        id: &str,
        force_refresh: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<StreamItem>, AddonError> {
        let url = resource_url(&manifest.transport_url, "stream", kind, id, None);
        let request = self.http.get_text_timed(&url, &[], force_refresh);
        let (payload, timing) = match cancel {
            Some(token) => tokio::select! {
                biased;
                () = token.cancelled() => return Err(AddonError::Cancelled),
                result = request => result?,
            },
            None => request.await?,
        };
        let parse_started = std::time::Instant::now();
        let streams = parse_streams(
            &payload,
            &manifest.name,
            &manifest.id,
            manifest.logo_url.as_deref(),
        );
        // One line per addon and search (TST-18): where an addon's time goes, without its URL.
        log::info!(
            target: "nuvio::streams",
            "addon \"{}\" {kind} {id}: headers after {} ms, {} bytes after {} ms ({}, {}), {} streams parsed in {} ms",
            manifest.name,
            timing.headers.as_millis(),
            timing.bytes,
            timing.total.as_millis(),
            timing.http_version,
            timing.family(),
            streams.as_ref().map_or(0, Vec::len),
            parse_started.elapsed().as_millis(),
        );
        streams
    }

    async fn get_text(
        &self,
        url: &str,
        force_refresh: bool,
        cancel: Option<&CancellationToken>,
    ) -> Result<String, AddonError> {
        let request = self.http.get_text(url, &[], force_refresh);
        match cancel {
            Some(token) => tokio::select! {
                biased;
                () = token.cancelled() => Err(AddonError::Cancelled),
                result = request => Ok(result?),
            },
            None => Ok(request.await?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::{HttpClient, NetConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Serves canned responses on 127.0.0.1 and returns the base URL plus a request log.
    fn serve(responses: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap();
                requests.push(String::from_utf8_lossy(&buffer[..read]).into_owned());
                let (content_type, body) = if status == 200 {
                    ("application/json", body)
                } else {
                    ("text/plain", body)
                };
                let response = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
            requests
        });
        (base, handle)
    }

    fn client() -> AddonClient {
        AddonClient::new(HttpClient::new(NetConfig::default()).unwrap())
    }

    const MANIFEST: &str = r#"{
        "id": "org.example.addon", "version": "1.0.0", "name": "Example",
        "resources": ["catalog", "meta", "stream"], "types": ["movie"],
        "catalogs": [{"type": "movie", "id": "top", "name": "Top"}]
    }"#;

    #[tokio::test]
    async fn fetches_and_parses_the_manifest() {
        let (base, server) = serve(vec![(200, MANIFEST)]);
        let client = client();
        let manifest = client
            .fetch_manifest(&format!("{base}/manifest.json"), true)
            .await
            .unwrap();
        assert_eq!(manifest.id, "org.example.addon");
        assert_eq!(manifest.transport_url, format!("{base}/manifest.json"));
        let requests = server.join().unwrap();
        assert!(requests[0].starts_with("GET /manifest.json "));
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("accept: application/json")
        );
    }

    #[tokio::test]
    async fn catalog_urls_carry_extras_and_parse_into_pages() {
        let (base, server) = serve(vec![(
            200,
            r#"{"metas":[{"id":"tt1","type":"movie","name":"One"}]}"#,
        )]);
        let client = client();
        let mut manifest = parse_manifest(&format!("{base}/manifest.json"), MANIFEST).unwrap();
        manifest.transport_url = format!("{base}/manifest.json");
        let request = CatalogRequest {
            genre: Some("Sci-Fi".into()),
            search: None,
            skip: Some(100),
        };
        let page = client
            .fetch_catalog(&manifest, &manifest.catalogs[0], &request, None)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, "tt1");
        let requests = server.join().unwrap();
        assert!(
            requests[0].starts_with("GET /catalog/movie/top/genre=Sci-Fi&skip=100.json "),
            "{}",
            requests[0]
        );
    }

    #[tokio::test]
    async fn meta_and_streams_use_the_manifest_transport_url() {
        let (base, server) = serve(vec![
            (200, r#"{"meta":{"id":"tt1","type":"movie","name":"One"}}"#),
            (200, r#"{"streams":[{"url":"https://cdn.invalid/a.mkv"}]}"#),
        ]);
        let client = client();
        let mut manifest = parse_manifest(&format!("{base}/conf/manifest.json?x=1"), MANIFEST).unwrap();
        manifest.transport_url = format!("{base}/conf/manifest.json?x=1");
        let meta = client.fetch_meta(&manifest, "movie", "tt1", None).await.unwrap();
        assert_eq!(meta.name, "One");
        let streams = client
            .fetch_streams(&manifest, "movie", "tt1", false, None)
            .await
            .unwrap();
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].addon_name, "Example");
        assert_eq!(streams[0].addon_id, "org.example.addon");
        let requests = server.join().unwrap();
        assert!(
            !requests[1].to_ascii_lowercase().contains("cache-control"),
            "{}",
            requests[1]
        );
        assert!(
            requests[0].starts_with("GET /conf/meta/movie/tt1.json?x=1 "),
            "{}",
            requests[0]
        );
        assert!(
            requests[1].starts_with("GET /conf/stream/movie/tt1.json?x=1 "),
            "{}",
            requests[1]
        );
    }

    /// TST-27: the Streams screen's Refresh (`StreamsRepository.reload`) asks each addon with
    /// `Cache-Control: no-cache`, as `fetchAddonResponseText(url, forceRefresh = true)` does.
    #[tokio::test]
    async fn a_stream_reload_asks_without_cached_copies() {
        let (base, server) = serve(vec![(200, r#"{"streams":[]}"#)]);
        let client = client();
        let mut manifest = parse_manifest(&format!("{base}/manifest.json"), MANIFEST).unwrap();
        manifest.transport_url = format!("{base}/manifest.json");
        client
            .fetch_streams(&manifest, "movie", "tt1", true, None)
            .await
            .unwrap();
        let requests = server.join().unwrap();
        assert!(
            requests[0]
                .to_ascii_lowercase()
                .contains("cache-control: no-cache"),
            "{}",
            requests[0]
        );
    }

    #[tokio::test]
    async fn cancellation_wins_over_a_slow_response() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let body = MANIFEST;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        });
        let client = client();
        let token = CancellationToken::new();
        let cancel = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            cancel.cancel();
        });
        let error = client
            .fetch_meta(
                &parse_manifest(&format!("{base}/manifest.json"), MANIFEST).unwrap(),
                "movie",
                "tt1",
                Some(&token),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, AddonError::Cancelled));
    }

    #[tokio::test]
    async fn http_errors_are_reported() {
        let (base, server) = serve(vec![(404, "missing")]);
        let error = client()
            .fetch_manifest(&format!("{base}/manifest.json"), false)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("404"), "{error}");
        server.join().unwrap();
    }
}

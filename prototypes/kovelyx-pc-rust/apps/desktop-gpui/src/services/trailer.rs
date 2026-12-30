//! Where the trailers that play inside the app come from (`TrailerPlaybackResolver`). A video on
//! the addon's own host is fetched whole, with nothing that tells who asked. The others are looked
//! up on the site that has them. None of it touches the watch history.
use super::{Data, HttpClient, NetConfig, err};
use nuvio_addons::AddonClient;
use nuvio_core::{
    addons::AddonManifest,
    hero_trailer::{select_hero_trailer, youtube_playback_url},
    media_source::is_allowed_player_source,
    meta::{MetaDetails, MetaPreview, MetaTrailer},
};
use nuvio_metadata::trailer::{TrailerPlaybackResolver, TrailerPlaybackSource};
use nuvio_net::target_guard::LocalTargetGuard;
use std::{
    collections::HashMap,
    io::Write,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
use url::Url;

const LIMIT: usize = 24 * 1024 * 1024;
const REQUEST_TIME: Duration = Duration::from_secs(8);
/// Everything a trailer needs before it can play.
const LOOKUP_TIME: Duration = Duration::from_secs(35);
/// How long the address of a video is good for (`HomeHeroTrailerSources.MAX_AGE_MS`).
const KEPT: Duration = Duration::from_secs(30 * 60);

/// What the player opens.
pub(crate) enum Clip {
    File(NamedTempFile),
    Address(TrailerPlaybackSource),
}

struct Lookups {
    resolver: Option<TrailerPlaybackResolver>,
    kept: Mutex<HashMap<String, (Instant, TrailerPlaybackSource)>>,
}

/// The picture of a video and its sound, as the release asks for them. The one address with both lists
/// every size there is, and the player opens each of them before it shows anything: 8 s instead of 0.3.
async fn look_up(page: &str) -> Option<TrailerPlaybackSource> {
    static LOOKUPS: OnceLock<Lookups> = OnceLock::new();
    let lookups = LOOKUPS.get_or_init(|| Lookups {
        resolver: TrailerPlaybackResolver::new().ok(),
        kept: Default::default(),
    });
    let kept = || lookups.kept.lock().unwrap_or_else(PoisonError::into_inner);
    {
        let mut kept = kept();
        kept.retain(|_, (since, _)| since.elapsed() < KEPT);
        if let Some((_, address)) = kept.get(page) {
            return Some(address.clone());
        }
    }
    let resolver = lookups.resolver.as_ref()?;
    let address = resolver.resolve_from_youtube_url(page).await?;
    kept().insert(page.to_owned(), (Instant::now(), address.clone()));
    Some(address)
}

/// The picture of a trailer, when it comes from the site that has the video.
pub(crate) fn thumbnail(trailer: &MetaTrailer) -> Option<String> {
    let known = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-');
    let id = Some(trailer.key.as_str()).filter(|key| key.len() == 11 && key.bytes().all(known));
    match &trailer.url {
        Some(_) => trailer.thumbnail.clone(),
        None => id.map(|id| format!("https://img.youtube.com/vi/{id}/hqdefault.jpg")),
    }
}

fn preview_of(m: &MetaDetails) -> MetaPreview {
    MetaPreview {
        id: m.id.clone(),
        kind: m.kind.clone(),
        name: m.name.clone(),
        ..Default::default()
    }
}

fn video_url(origin: &Url, trailer: &MetaTrailer) -> Option<Url> {
    let source = origin.join(trailer.url.as_deref()?).ok()?;
    if source.origin() != origin.origin()
        || !source.username().is_empty()
        || source.password().is_some()
        || source.query().is_some()
        || source.fragment().is_some()
        || !source.path().to_ascii_lowercase().ends_with(".mp4")
    {
        return None;
    }
    Some(source)
}

fn valid_mp4(bytes: &[u8]) -> bool {
    bytes.len() > 16 && bytes.get(4..8) == Some(b"ftyp")
}

impl Data {
    /// `trailer_resolve_for_meta`: the trailer behind a featured title.
    pub(crate) async fn featured_trailer(&self, item: &MetaPreview) -> Option<Clip> {
        let find = async {
            let meta = self.meta(&item.kind, &item.id).await.ok()?;
            self.find_trailer(item, select_hero_trailer(&meta.trailers)?)
                .await
        };
        tokio::time::timeout(LOOKUP_TIME, find).await.ok()?
    }

    /// Looks up the next featured title's trailer, so that it starts without the wait.
    pub(crate) async fn prepare_trailer(&self, item: &MetaPreview) {
        let find = async {
            let meta = self.meta(&item.kind, &item.id).await.ok()?;
            let trailer = select_hero_trailer(&meta.trailers)?;
            match trailer.url {
                Some(_) => None,
                None => look_up(&youtube_playback_url(trailer)).await,
            }
        };
        let _ = tokio::time::timeout(LOOKUP_TIME, find).await;
    }

    /// The trailer the user chose on the page of a title, or the one behind the page
    /// (`trailer_resolve_hero`).
    pub(crate) async fn trailer(&self, m: &MetaDetails, chosen: Option<&MetaTrailer>) -> Option<Clip> {
        let trailer = chosen.or_else(|| select_hero_trailer(&m.trailers))?;
        let item = preview_of(m);
        let find = self.find_trailer(&item, trailer);
        tokio::time::timeout(LOOKUP_TIME, find).await.ok()?
    }

    async fn find_trailer(&self, item: &MetaPreview, trailer: &MetaTrailer) -> Option<Clip> {
        let Some(url) = &trailer.url else {
            return look_up(&youtube_playback_url(trailer)).await.map(Clip::Address);
        };
        if let Ok(Some(file)) = self.direct_trailer(item, trailer).await {
            return Some(Clip::File(file));
        }
        let (_, guard) = self.guarded_addons().ok()?;
        let address = Url::parse(url).ok()?;
        let open = matches!(address.scheme(), "https" | "http")
            && is_allowed_player_source(url)
            && guard.check_url(&address).is_ok();
        open.then(|| {
            Clip::Address(TrailerPlaybackSource {
                video_url: url.clone(),
                audio_url: None,
            })
        })
    }

    /// Only addresses already granted by the account's enabled add-ons can reach private LAN hosts.
    fn guarded_addons(&self) -> super::Result<(Vec<AddonManifest>, Arc<LocalTargetGuard>)> {
        let manifests = self.addons().active_manifests().map_err(err)?;
        let origins: Vec<_> = manifests.iter().map(|m| m.transport_url.clone()).collect();
        let guard = LocalTargetGuard::with_source(Arc::new(move || origins.clone()));
        Ok((manifests, guard))
    }

    async fn direct_trailer(
        &self,
        item: &MetaPreview,
        selected: &MetaTrailer,
    ) -> super::Result<Option<NamedTempFile>> {
        if !matches!(item.kind.as_str(), "movie" | "series")
            || nuvio_core::library::is_server_item_id(Some(&item.id))
        {
            return Ok(None);
        }
        // The video is still tied to the exact origin and port that names it.
        let (manifests, guard) = self.guarded_addons()?;
        let http = HttpClient::guarded_no_redirect(NetConfig::default(), &guard).map_err(err)?;
        let client = AddonClient::new(http.clone());
        for manifest in manifests
            .iter()
            .filter(|m| m.supports_resource("meta", &item.kind, &item.id))
            .take(8)
        {
            let Ok(origin) = Url::parse(&manifest.transport_url) else {
                continue;
            };
            if !matches!(origin.scheme(), "https" | "http") || guard.check_url(&origin).is_err() {
                continue;
            }
            let Ok(Ok(meta)) = tokio::time::timeout(
                REQUEST_TIME,
                client.fetch_meta(manifest, &item.kind, &item.id, None),
            )
            .await
            else {
                continue;
            };
            if meta.id != item.id || meta.kind != item.kind {
                continue;
            }
            let eligible: Vec<_> = meta
                .trailers
                .into_iter()
                .filter(|trailer| video_url(&origin, trailer).is_some())
                .take(32)
                .collect();
            let choice = eligible
                .iter()
                .find(|trailer| trailer.key == selected.key && trailer.url == selected.url);
            let Some(source) = choice.and_then(|trailer| video_url(&origin, trailer)) else {
                // Never fall back to another trailer or to a different provider on click.
                return Ok(None);
            };
            if guard.check_url(&source).is_err() {
                return Ok(None);
            }
            let Ok(media) = http
                .request_raw_bytes("GET", source.as_str(), &[], "", LIMIT, Some(REQUEST_TIME))
                .await
            else {
                return Ok(None);
            };
            if media.status != 200
                || media.truncated
                || !valid_mp4(&media.bytes)
                || !media.headers.iter().any(|(name, value)| {
                    name.eq_ignore_ascii_case("content-type")
                        && value
                            .split(';')
                            .next()
                            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("video/mp4"))
                })
            {
                return Ok(None);
            }
            // No remote URL, token, manifest headers, or redirect are handed to libmpv.
            let file = tokio::task::spawn_blocking(move || {
                let mut file = tempfile::Builder::new()
                    .prefix("nuvio-hero-")
                    .suffix(".mp4")
                    .tempfile()?;
                file.write_all(&media.bytes)?;
                Ok::<_, std::io::Error>(file)
            })
            .await
            .map_err(err)?
            .map_err(err)?;
            return Ok(Some(file));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_trailer_has_the_picture_of_its_video_or_its_own() {
        let of = |key: &str, url: Option<&str>| {
            thumbnail(&MetaTrailer {
                key: key.into(),
                url: url.map(str::to_owned),
                thumbnail: Some("own".into()),
                ..Default::default()
            })
        };
        let known = Some("https://img.youtube.com/vi/aB_4-56cdEf/hqdefault.jpg");
        assert_eq!(of("aB_4-56cdEf", None).as_deref(), known);
        assert_eq!(of("../../elsewhere", None), None);
        assert_eq!(
            of("aB_4-56cdEf", Some("https://a.invalid/t.mp4")).as_deref(),
            Some("own")
        );
    }
    #[test]
    fn only_direct_credential_free_same_origin_mp4_is_eligible() {
        let origin = Url::parse("https://addon.invalid/manifest.json").unwrap();
        let read = |source: &str| {
            video_url(
                &origin,
                &MetaTrailer {
                    url: Some(source.into()),
                    ..Default::default()
                },
            )
        };
        assert!(read("/public/trailer.mp4").is_some());
        for wrong in [
            "https://www.youtube.com/watch?v=abcdefghijk",
            "https://other.invalid/trailer.mp4",
            "https://addon.invalid:884/trailer.mp4",
            "/public/trailer.mp4?token=private",
            "https://user@addon.invalid/public/trailer.mp4",
            "file:///tmp/trailer.mp4",
            "/public/trailer.m3u8",
        ] {
            assert!(read(wrong).is_none());
        }
        assert!(!valid_mp4(b"#EXTM3U\nlocal playlist or HTML is not accepted"));
    }
}

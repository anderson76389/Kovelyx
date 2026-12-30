//! Disposable, byte-bounded disk cache for HTTP artwork.
//!
//! Files are keyed by URL; last-use timestamps are updated periodically. When the
//! cache exceeds its budget it prunes the oldest entries to 90% of the limit.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime};

use image::{GenericImageView, ImageEncoder};

use crate::target_guard::LocalTargetGuard;
use crate::{BinaryResponse, HttpClient, NetError};

/// Default budget for the image cache (512 MiB).
pub const DEFAULT_IMAGE_CACHE_BYTES: u64 = 512 * 1024 * 1024;
/// How exactly the LRU knows when an entry was used last: a page draws the same images many times.
const TOUCHED: Duration = Duration::from_secs(10 * 60);
/// A download that was never finished is this old at least.
const ABANDONED: Duration = Duration::from_secs(60 * 60);

/// Held while one image is on its way. Whoever else wants it waits, and then finds it on disk.
type Turn = tokio::sync::Mutex<()>;

/// A cached image: its bytes and the content type the server sent.
#[derive(Debug, Clone)]
pub struct CachedImage {
    pub bytes: Vec<u8>,
    pub content_type: Option<String>,
    /// `true` when the image came from disk instead of the network.
    pub from_cache: bool,
}

/// A decoded `nuvio-img://` request: the source URL and its optional long-edge resize hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRequestSpec {
    pub url: String,
    pub max_long_edge: Option<u32>,
}

/// Ephemeral fetch override resolved at network time for URLs whose stored form intentionally
/// omits credentials or current server host (such as `#nuvio-plex=<connection_id>` links).
#[derive(Clone, PartialEq, Eq)]
pub struct ImageFetchRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for ImageFetchRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageFetchRequest")
            .field("url", &crate::redact_url(&self.url))
            .field("headers", &self.headers.len())
            .finish()
    }
}

/// Optional resolver mapping a public cacheable URL to an ephemeral authenticated fetch target.
pub type ImageRequestResolver = Arc<dyn Fn(&str) -> Option<ImageFetchRequest> + Send + Sync>;

/// An on-disk LRU cache of downloaded images.
#[derive(Clone)]
pub struct ImageCache {
    client: HttpClient,
    dir: PathBuf,
    max_bytes: Arc<AtomicU64>,
    activity: Arc<ImageActivity>,
    /// Refuses loopback/LAN images unless the host is a configured addon or media server (SEC-04).
    guard: Option<Arc<LocalTargetGuard>>,
    /// Resolves ephemeral authenticated URLs/headers without polluting cache keys or logs.
    resolver: Option<(ImageRequestResolver, HttpClient)>,
}

impl std::fmt::Debug for ImageCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageCache")
            .field("dir", &self.dir)
            .field("has_guard", &self.guard.is_some())
            .field("has_resolver", &self.resolver.is_some())
            .finish()
    }
}

#[derive(Debug, Default)]
struct ImageActivity {
    in_flight_requests: AtomicUsize,
    in_flight_bytes: AtomicU64,
    peak_in_flight_bytes: AtomicU64,
    /// Written to the folder since it was last looked through.
    added_bytes: AtomicU64,
    priority: Mutex<HashMap<String, u8>>,
    pruning: Mutex<()>,
    scheduled: std::sync::atomic::AtomicBool,
    turns: Mutex<HashMap<String, Weak<Turn>>>,
}

impl ImageActivity {
    fn turn(&self, key: &str) -> Arc<Turn> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(turn) = turns.get(key).and_then(Weak::upgrade) {
            return turn;
        }
        turns.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::new(Turn::default());
        turns.insert(key.to_owned(), Arc::downgrade(&turn));
        turn
    }
}

struct ImageActivityGuard<'a> {
    activity: &'a ImageActivity,
    bytes: u64,
}

impl<'a> ImageActivityGuard<'a> {
    fn new(activity: &'a ImageActivity) -> Self {
        activity.in_flight_requests.fetch_add(1, Ordering::Relaxed);
        Self { activity, bytes: 0 }
    }

    fn set_bytes(&mut self, bytes: u64) {
        if bytes >= self.bytes {
            self.activity
                .in_flight_bytes
                .fetch_add(bytes - self.bytes, Ordering::Relaxed);
        } else {
            self.activity
                .in_flight_bytes
                .fetch_sub(self.bytes - bytes, Ordering::Relaxed);
        }
        self.bytes = bytes;
        self.activity
            .peak_in_flight_bytes
            .fetch_max(bytes, Ordering::Relaxed);
    }
}

impl Drop for ImageActivityGuard<'_> {
    fn drop(&mut self) {
        self.activity
            .in_flight_bytes
            .fetch_sub(self.bytes, Ordering::Relaxed);
        self.activity.in_flight_requests.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ImageCache {
    /// Creates the cache directory. `dir` is `<cache>/images` under `%LOCALAPPDATA%\Kovelyx-Essai`.
    pub fn new(client: HttpClient, dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self, NetError> {
        let cache = Self::open(client, dir, max_bytes)?;
        cache.remove_poisoned_entries();
        Ok(cache)
    }

    /// Open without scanning the folder. The first read already rejects an
    /// empty entry. Call maintain on a worker once startup priorities are known.
    pub fn open(client: HttpClient, dir: impl Into<PathBuf>, max_bytes: u64) -> Result<Self, NetError> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir).map_err(|error| NetError::Request(error.to_string()))?;
        Ok(Self {
            client,
            dir,
            max_bytes: Arc::new(AtomicU64::new(max_bytes)),
            activity: Arc::new(ImageActivity::default()),
            guard: None,
            resolver: None,
        })
    }

    pub fn maintain(&self) {
        self.remove_poisoned_entries();
        self.evict_to_budget();
    }

    /// Puts every image request behind `guard` (SEC-04): a literal local IP, a redirect to one and
    /// a name that resolves to one are refused unless the host is configured.
    pub fn with_local_target_guard(mut self, guard: Arc<LocalTargetGuard>) -> Result<Self, NetError> {
        self.client = HttpClient::guarded(self.client.config().clone(), &guard)?;
        self.guard = Some(guard);
        Ok(self)
    }

    /// Authenticated image requests stay on the guarded origin, without redirects or proxies.
    pub fn with_request_resolver(mut self, resolver: ImageRequestResolver) -> Result<Self, NetError> {
        let guard = self
            .guard
            .as_ref()
            .ok_or_else(|| NetError::Request("Missing image target guard".into()))?;
        let client = HttpClient::guarded_direct_no_redirect(self.client.config().clone(), guard)?;
        self.resolver = Some((resolver, client));
        Ok(self)
    }

    fn remove_poisoned_entries(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "part") {
                let written = entry.metadata().and_then(|metadata| metadata.modified());
                if written.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > ABANDONED)) {
                    let _ = std::fs::remove_file(&path);
                }
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "img") {
                continue;
            }
            let empty = entry
                .metadata()
                .map(|metadata| metadata.len() == 0)
                .unwrap_or(false);
            if empty {
                let _ = std::fs::remove_file(&path);
                let _ = std::fs::remove_file(path.with_extension("mime"));
            }
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the image, from disk when it is cached, otherwise from the network (and stores it).
    /// Only `http` and `https` URLs are accepted.
    pub async fn get(&self, url: &str) -> Result<CachedImage, NetError> {
        let mut guard = ImageActivityGuard::new(&self.activity);
        let result = self.get_untracked(url).await;
        if let Ok(image) = &result {
            guard.set_bytes(image.bytes.len() as u64);
        }
        result
    }

    async fn get_untracked(&self, url: &str) -> Result<CachedImage, NetError> {
        let lower = url.trim().to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return Err(NetError::InvalidUrl(url.to_string()));
        }
        let resolved = self
            .resolver
            .as_ref()
            .and_then(|(resolve, client)| resolve(url).map(|request| (client, request)));
        let target_url = resolved.as_ref().map_or(url, |(_, req)| req.url.as_str());
        let target_lower = target_url.trim().to_ascii_lowercase();
        if !target_lower.starts_with("http://") && !target_lower.starts_with("https://") {
            return Err(NetError::InvalidUrl(url.to_string()));
        }
        if let Some(guard) = &self.guard {
            let parsed =
                reqwest::Url::parse(target_url.trim()).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
            guard
                .check_url(&parsed)
                .map_err(|blocked| NetError::Request(blocked.to_string()))?;
        }
        let key = cache_key(url);
        if let Some(image) = self.on_disk(&key) {
            return Ok(image);
        }
        let turn = self.activity.turn(&key);
        let _turn = turn.lock().await;
        // Whoever had the turn before may have brought it.
        if let Some(image) = self.on_disk(&key) {
            return Ok(image);
        }
        let BinaryResponse { bytes, content_type } = if let Some((client, resolved)) = resolved {
            client
                .get_binary(&resolved.url, &resolved.headers)
                .await
                .map_err(|err| sanitize_net_error(err, url))?
        } else {
            // Kovelyx: the pictures of the profiles are private to the account.
            let headers: Vec<_> = nuvio_core::private_media::token_for(url)
                .map(|token| ("Authorization".to_owned(), format!("Bearer {token}")))
                .into_iter()
                .collect();
            self.client.get_binary(url, &headers).await?
        };
        if bytes.is_empty() {
            return Err(NetError::Request(format!("empty image response: {url}")));
        }
        self.store(&key, &bytes, content_type.as_deref());
        Ok(CachedImage {
            bytes,
            content_type,
            from_cache: false,
        })
    }

    /// Whether the image is on disk, so that no request is needed for it.
    pub fn has(&self, url: &str) -> bool {
        let path = self.dir.join(format!("{}.img", cache_key(url)));
        path.metadata().is_ok_and(|metadata| metadata.len() > 0)
    }

    /// Removes an image that turned out to be damaged; it is downloaded again when it is asked for.
    pub fn forget(&self, url: &str) {
        self.remove(&cache_key(url));
    }

    fn remove(&self, key: &str) {
        let _ = std::fs::remove_file(self.dir.join(format!("{key}.img")));
        let _ = std::fs::remove_file(self.dir.join(format!("{key}.mime")));
    }

    fn on_disk(&self, key: &str) -> Option<CachedImage> {
        let path = self.dir.join(format!("{key}.img"));
        let bytes = std::fs::read(&path).ok()?;
        if bytes.is_empty() {
            // A zero-byte entry is poison: treat it as a miss and drop it.
            self.remove(key);
            return None;
        }
        touch(&path);
        Some(CachedImage {
            bytes,
            content_type: std::fs::read_to_string(self.dir.join(format!("{key}.mime"))).ok(),
            from_cache: true,
        })
    }

    /// Puts the image in its place once all of it is written: one that was cut off would be shown as a
    /// broken image forever.
    fn store(&self, key: &str, bytes: &[u8], content_type: Option<&str>) {
        static WRITES: AtomicU64 = AtomicU64::new(0);
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        let part = self
            .dir
            .join(format!("{key}.{}-{write}.part", std::process::id()));
        if let Some(content_type) = content_type {
            let _ = std::fs::write(self.dir.join(format!("{key}.mime")), content_type);
        }
        let written = std::fs::write(&part, bytes);
        if written
            .and_then(|()| std::fs::rename(&part, self.dir.join(format!("{key}.img"))))
            .is_err()
        {
            let _ = std::fs::remove_file(&part);
        }
        self.stored(bytes.len() as u64);
    }

    /// Returns the image resized so its long edge is at most `max_long_edge` pixels. The resized
    /// variant is cached separately under the same image cache directory; images already smaller
    /// than the limit, and formats we do not resize (SVG/animated GIF), are returned untouched.
    pub async fn get_sized(&self, url: &str, max_long_edge: Option<u32>) -> Result<CachedImage, NetError> {
        let Some(max_edge) = max_long_edge.filter(|value| *value > 0) else {
            return self.get(url).await;
        };
        let mut guard = ImageActivityGuard::new(&self.activity);
        let source = self.get_untracked(url).await?;
        guard.set_bytes(source.bytes.len() as u64);
        let variant_key = cache_key(&format!("{url}#nuvio-w={max_edge}"));
        if let Some(mut image) = self.on_disk(&variant_key) {
            image.content_type = image.content_type.or_else(|| source.content_type.clone());
            guard.set_bytes(image.bytes.len() as u64);
            return Ok(image);
        }
        let content_type = source
            .content_type
            .clone()
            .unwrap_or_else(|| guess_content_type(url).to_string());
        let source_bytes = source.bytes.clone();
        let resized =
            tokio::task::spawn_blocking(move || resize_encoded(&source_bytes, max_edge, &content_type))
                .await
                .ok()
                .flatten();
        let Some((bytes, mime)) = resized else {
            return Ok(source);
        };
        guard.set_bytes(bytes.len() as u64);
        self.store(&variant_key, &bytes, Some(mime));
        Ok(CachedImage {
            bytes,
            content_type: Some(mime.to_string()),
            from_cache: false,
        })
    }

    /// Counts what was added. Looking for what to remove reads the whole folder, so that waits until
    /// a hundredth of the budget was added since the last time.
    fn stored(&self, bytes: u64) {
        let added = &self.activity.added_bytes;
        if added.fetch_add(bytes, Ordering::Relaxed) + bytes > self.max_bytes.load(Ordering::Relaxed) / 100 {
            if self.activity.scheduled.swap(true, Ordering::AcqRel) {
                return;
            }
            added.store(0, Ordering::Relaxed);
            let cache = self.clone();
            let prune = move || {
                cache.evict_to_budget();
                cache.activity.scheduled.store(false, Ordering::Release);
            };
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn_blocking(prune);
            } else {
                prune();
            }
        }
    }

    /// Updates every handle. Call evict_to_budget on a worker after reducing the limit.
    pub fn set_budget(&self, bytes: u64) {
        self.max_bytes.store(bytes, Ordering::Relaxed);
    }

    /// Higher priority files go last. Keep only URL keys, never image data.
    pub fn prioritize(&self, urls: impl IntoIterator<Item = (String, u8)>) {
        let mut next = HashMap::<String, u8>::new();
        for (url, priority) in urls {
            let rank = next.entry(cache_key(&url)).or_default();
            *rank = (*rank).max(priority);
        }
        *self
            .activity
            .priority
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = next;
    }

    /// Other caches may live beside the image files.
    pub fn clear_images(&self) -> std::io::Result<()> {
        let _turn = self
            .activity
            .pruning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for entry in std::fs::read_dir(&self.dir)? {
            let path = entry?.path();
            if matches!(path.extension().and_then(|e| e.to_str()), Some("img" | "mime"))
                && let Err(e) = std::fs::remove_file(path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        Ok(())
    }

    /// Removes the oldest files until the cache fits the budget (down to 90 % of it).
    pub fn evict_to_budget(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let _turn = self
            .activity
            .pruning
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let budget = self.max_bytes.load(Ordering::Relaxed);
        let priority = self
            .activity
            .priority
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut files = Vec::new();
        let mut total = 0u64;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "img") {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total += metadata.len();
            let rank = path
                .file_stem()
                .and_then(|k| k.to_str())
                .and_then(|k| priority.get(k))
                .copied()
                .unwrap_or_default();
            files.push((rank, modified, path, metadata.len()));
        }
        if total <= budget {
            return;
        }
        files.sort_by_key(|(rank, modified, ..)| (*rank, *modified));
        for (rank, _, path, length) in files {
            // Reserve headroom only at the expense of ordinary images.
            if total <= if rank == 0 { budget / 10 * 9 } else { budget } {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(length);
                let _ = std::fs::remove_file(path.with_extension("mime"));
            }
        }
    }

    /// Current cache size and entry count, for the diagnostics screen.
    pub fn stats(&self) -> (u64, usize) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return (0, 0);
        };
        let mut bytes = 0u64;
        let mut count = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "img") {
                continue;
            }
            if let Ok(metadata) = entry.metadata() {
                bytes += metadata.len();
                count += 1;
            }
        }
        (bytes, count)
    }

    /// In-flight image buffers (current and peak) and the disk cache size, for diagnostics.
    pub fn memory_stats(&self) -> Vec<(&'static str, usize, usize)> {
        let (disk_bytes, disk_files) = self.stats();
        vec![
            (
                "image.in_flight",
                self.activity.in_flight_requests.load(Ordering::Relaxed),
                self.activity.in_flight_bytes.load(Ordering::Relaxed) as usize,
            ),
            (
                "image.peak_in_flight",
                0,
                self.activity.peak_in_flight_bytes.load(Ordering::Relaxed) as usize,
            ),
            ("image.disk", disk_files, disk_bytes as usize),
        ]
    }
}

/// Tells the LRU that this entry is in use, without writing its bytes again.
fn touch(path: &Path) {
    let used = path.metadata().and_then(|metadata| metadata.modified());
    if used.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < TOUCHED)) {
        return;
    }
    let file = std::fs::File::options().write(true).open(path);
    let _ = file.and_then(|file| file.set_modified(SystemTime::now()));
}

/// Downscales an encoded image so its long edge is at most `max_edge`, preserving aspect ratio
/// (matching Coil `Scale.FIT`; display cropping stays in CSS). Returns `None` when no resize is
/// needed, the format is left untouched, or decoding/encoding fails.
fn resize_encoded(bytes: &[u8], max_edge: u32, content_type: &str) -> Option<(Vec<u8>, &'static str)> {
    let lower = content_type.to_ascii_lowercase();
    if lower.contains("svg") || lower.contains("gif") {
        return None;
    }
    let image = image::load_from_memory(bytes).ok()?;
    let (width, height) = image.dimensions();
    let long_edge = width.max(height);
    if long_edge == 0 || long_edge <= max_edge {
        return None;
    }
    let scale = f64::from(max_edge) / f64::from(long_edge);
    let target_width = ((f64::from(width) * scale).round() as u32).max(1);
    let target_height = ((f64::from(height) * scale).round() as u32).max(1);
    let resized = image.resize_exact(target_width, target_height, image::imageops::FilterType::Lanczos3);
    let mut output = Vec::new();
    let rgba = resized.to_rgba8();
    image::codecs::png::PngEncoder::new(&mut output)
        .write_image(
            rgba.as_raw(),
            target_width,
            target_height,
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some((output, "image/png"))
}

/// Decodes an encoded image into `0xAARRGGBB` pixels, as `ImageBitmap.readPixels` returns them
/// for the painter `kmpalette` reads: a fully transparent pixel reads back as `0x00000000`.
pub fn decode_argb_pixels(bytes: &[u8]) -> Option<(Vec<u32>, u32, u32)> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let pixels = image
        .pixels()
        .map(|pixel| {
            let [red, green, blue, alpha] = pixel.0;
            if alpha == 0 {
                0
            } else {
                u32::from(alpha) << 24 | u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue)
            }
        })
        .collect();
    Some((pixels, width, height))
}

/// `kmpalette` dominant colour (`0xAARRGGBB`) of an encoded image, or `None` when it cannot be
/// decoded or every colour is filtered out.
pub fn dominant_color_of(bytes: &[u8]) -> Option<u32> {
    let (pixels, width, height) = decode_argb_pixels(bytes)?;
    nuvio_core::palette::dominant_color(&pixels, width, height)
}

fn sanitize_net_error(error: NetError, public_url: &str) -> NetError {
    match error {
        NetError::InvalidUrl(_) => NetError::InvalidUrl(public_url.to_string()),
        NetError::Status { status, .. } => NetError::Status {
            status,
            url: public_url.to_string(),
        },
        NetError::Timeout(_) => NetError::Timeout(public_url.to_string()),
        NetError::TooLarge(_) => NetError::TooLarge(public_url.to_string()),
        NetError::Request(_) => NetError::Request("Image request failed".into()),
    }
}

/// FNV-1a over the URL: stable across runs and releases, unlike `DefaultHasher`.
fn cache_key(url: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in url.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Decodes an `nuvio-img://` URL into the target HTTP URL. The scheme carries the image as
/// `nuvio-img://local/<percent-encoded http(s) URL>` because WebView2 needs a URL with a host.
pub fn decode_image_url(raw: &str) -> Option<String> {
    // Windows and Android reach custom protocols through `<scheme>.localhost`; WebView2 also
    // rewrites the request to `nuvio-img://localhost/...`, so the host segment is skipped.
    let rest = raw
        .strip_prefix("nuvio-img://")
        .or_else(|| raw.split_once("nuvio-img.localhost/").map(|(_, rest)| rest))?;
    let path = rest.split_once('/').map(|(_, rest)| rest).unwrap_or(rest);
    let path = path.strip_prefix("local/").unwrap_or(path);
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let decoded = percent_decode(path);
    let lower = decoded.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")).then_some(decoded)
}

/// Decodes a `nuvio-img://` request into its source URL and optional `?w=<long-edge px>` hint.
pub fn decode_image_request(raw: &str) -> Option<ImageRequestSpec> {
    let url = decode_image_url(raw)?;
    let mut max_long_edge = None;
    if let Some((_, query)) = raw.split_once('?') {
        let query = query.split('#').next().unwrap_or(query);
        for pair in query.split('&') {
            if let Some(value) = pair.strip_prefix("w=")
                && let Ok(parsed) = value.parse::<u32>()
                && (1..=8192).contains(&parsed)
            {
                max_long_edge = Some(parsed);
            }
        }
    }
    Some(ImageRequestSpec { url, max_long_edge })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        if bytes[index] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[index]);
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Best-effort content type from the file extension, used when the server sent none.
pub fn guess_content_type(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    match path.rsplit('.').next() {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("avif") => "image/avif",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// A tiny map from URL to bytes, used by callers that batch several images.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HttpClient, NetConfig};
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve(count: usize) -> (String, std::thread::JoinHandle<usize>) {
        serve_body(count, b"fake-image-bytes")
    }

    fn serve_body(count: usize, body: &'static [u8]) -> (String, std::thread::JoinHandle<usize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut served = 0;
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                served += 1;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(body);
            }
            served
        });
        (base, handle)
    }

    fn cache(dir: &Path, max_bytes: u64) -> ImageCache {
        ImageCache::new(HttpClient::new(NetConfig::default()).unwrap(), dir, max_bytes).unwrap()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nuvio-img-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[tokio::test]
    async fn second_read_comes_from_disk() {
        let (base, server) = serve(1);
        let dir = temp_dir("hit");
        let cache = cache(&dir, 1024 * 1024);
        let url = format!("{base}/poster.jpg");
        let first = cache.get(&url).await.unwrap();
        assert!(!first.from_cache);
        assert_eq!(first.bytes, b"fake-image-bytes");
        assert_eq!(first.content_type.as_deref(), Some("image/jpeg"));
        let second = cache.get(&url).await.unwrap();
        assert!(second.from_cache);
        assert_eq!(second.bytes, first.bytes);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_image_that_is_asked_for_twice_at_once_is_downloaded_once() {
        let (base, server) = serve(1);
        let dir = temp_dir("once");
        let cache = cache(&dir, 1024 * 1024);
        let url = format!("{base}/backdrop.jpg");
        assert!(!cache.has(&url));
        let (one, two) = (cache.clone(), cache.clone());
        let (one, two, three) = tokio::join!(one.get(&url), two.get(&url), cache.get(&url));
        for image in [one, two, three] {
            assert_eq!(image.unwrap().bytes, b"fake-image-bytes");
        }
        assert_eq!(server.join().unwrap(), 1);
        assert!(cache.has(&url));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_damaged_image_is_downloaded_again_and_an_unfinished_one_is_not_used() {
        let (base, server) = serve(2);
        let dir = temp_dir("damaged");
        let cache = cache(&dir, 1024 * 1024);
        let url = format!("{base}/logo.png");
        cache.get(&url).await.unwrap();
        cache.forget(&url);
        assert!(!cache.has(&url));
        assert!(!cache.get(&url).await.unwrap().from_cache);
        server.join().unwrap();
        // What was being written when the app was closed goes, unless it may still be written.
        let old = dir.join("old.1-1.part");
        std::fs::write(&old, b"half").unwrap();
        let file = std::fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(SystemTime::now() - 2 * ABANDONED).unwrap();
        drop(file);
        std::fs::write(dir.join("new.1-2.part"), b"half").unwrap();
        cache.remove_poisoned_entries();
        assert!(!old.exists() && dir.join("new.1-2.part").exists());
        assert_eq!(cache.stats().1, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn serve_redirect(location: &'static str) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(response.as_bytes());
        });
        (base, handle)
    }

    fn guarded_cache(dir: &Path, configured: &[&str]) -> ImageCache {
        let configured: Vec<String> = configured.iter().map(|url| url.to_string()).collect();
        let guard = LocalTargetGuard::with_source(Arc::new(move || configured.clone()));
        cache(dir, 1024 * 1024).with_local_target_guard(guard).unwrap()
    }

    #[tokio::test]
    async fn guarded_cache_refuses_unconfigured_local_images_without_connecting() {
        let (base, server) = serve(1);
        let port = base.rsplit(':').next().unwrap().to_string();
        let dir = temp_dir("guard-refuse");
        let cache = guarded_cache(&dir, &["https://addon.example.org/manifest.json"]);
        let literal = format!("http://127.0.0.1:{port}/poster.jpg");
        let error = cache.get(&literal).await.unwrap_err().to_string();
        assert!(error.contains("not a configured"), "{error}");
        // A name is refused after resolution (the resolver error is the request's source).
        assert!(
            cache
                .get(&format!("http://localhost:{port}/poster.jpg"))
                .await
                .is_err()
        );
        // Control: the same server answers an unguarded cache, and that is its only request.
        let control_dir = temp_dir("guard-refuse-control");
        let control = super::tests::cache(&control_dir, 1024 * 1024);
        assert!(control.get(&literal).await.is_ok());
        assert_eq!(
            server.join().unwrap(),
            1,
            "the guarded requests never reached the server"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&control_dir);
    }

    #[tokio::test]
    async fn guarded_cache_serves_a_configured_local_server() {
        let (base, server) = serve(2);
        let dir = temp_dir("guard-allow");
        let cache = guarded_cache(&dir, &[&format!("{base}/manifest.json")]);
        let image = cache.get(&format!("{base}/poster.jpg")).await.unwrap();
        assert_eq!(image.bytes, b"fake-image-bytes");
        // Every loopback form reaches the configured local addon.
        let port = base.rsplit(':').next().unwrap();
        let image = cache
            .get(&format!("http://localhost:{port}/other.jpg"))
            .await
            .unwrap();
        assert_eq!(image.bytes, b"fake-image-bytes");
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn guarded_cache_refuses_redirects_to_the_lan_or_other_schemes() {
        for location in ["http://10.255.255.1/x.jpg", "file:///C:/Windows/win.ini"] {
            let (base, server) = serve_redirect(location);
            let dir = temp_dir("guard-redirect");
            let cache = guarded_cache(&dir, &[&format!("{base}/manifest.json")]);
            assert!(
                cache.get(&format!("{base}/poster.jpg")).await.is_err(),
                "{location}"
            );
            server.join().unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn rejects_other_schemes() {
        let dir = temp_dir("scheme");
        let cache = cache(&dir, 1024);
        assert!(matches!(
            cache.get("file:///etc/passwd").await,
            Err(NetError::InvalidUrl(_))
        ));
        assert!(matches!(
            cache.get("data:image/png;base64,xx").await,
            Err(NetError::InvalidUrl(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_poisoned_zero_byte_entry_is_dropped_and_refetched() {
        let (base, server) = serve(1);
        let dir = temp_dir("poisoned");
        std::fs::create_dir_all(&dir).unwrap();
        let url = format!("{base}/poster.webp");
        let key = cache_key(&url);
        let image_path = dir.join(format!("{key}.img"));
        let mime_path = dir.join(format!("{key}.mime"));
        std::fs::write(&image_path, b"").unwrap();
        std::fs::write(&mime_path, "image/webp").unwrap();

        let cache = cache(&dir, 1024 * 1024);
        // The constructor already removes the poisoned pair.
        assert!(!image_path.exists());
        assert!(!mime_path.exists());

        let fetched = cache.get(&url).await.unwrap();
        assert!(!fetched.from_cache);
        assert_eq!(fetched.bytes, b"fake-image-bytes");
        assert!(std::fs::metadata(&image_path).unwrap().len() > 0);

        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_empty_network_body_is_an_error_and_is_not_cached() {
        let (base, server) = serve_body(1, b"");
        let dir = temp_dir("empty-network");
        let cache = cache(&dir, 1024);
        let url = format!("{base}/poster.webp");

        let result = cache.get(&url).await;
        assert!(matches!(result, Err(NetError::Request(_))));
        assert!(!dir.join(format!("{}.img", cache_key(&url))).exists());

        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefers_home_images_but_obeys_a_reduced_budget_and_scoped_clear() {
        let dir = temp_dir("priority");
        let cache = cache(&dir, 30);
        let other = cache.clone();
        for url in ["current", "next", "shelf", "ordinary"] {
            std::fs::write(dir.join(format!("{}.img", cache_key(url))), [1; 10]).unwrap();
        }
        std::fs::write(dir.join("hero.json"), b"{}").unwrap();
        cache.prioritize([("current".into(), 3), ("next".into(), 2), ("shelf".into(), 1)]);
        other.evict_to_budget();
        assert!(cache.has("shelf") && !cache.has("ordinary"));
        cache.set_budget(20);
        other.evict_to_budget();
        assert!(cache.has("next") && !cache.has("shelf"));
        cache.set_budget(10);
        other.evict_to_budget();
        assert!(cache.has("current") && !cache.has("next"));
        other.clear_images().unwrap();
        assert!(dir.join("hero.json").exists());
        assert_eq!(cache.stats(), (0, 0));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn evicts_the_oldest_entries() {
        let dir = temp_dir("evict");
        std::fs::create_dir_all(&dir).unwrap();
        // Four 10-byte images; a 25-byte budget must drop at least two.
        for index in 0..4 {
            let path = dir.join(format!("{index}.img"));
            std::fs::write(&path, [0u8; 10]).unwrap();
            let modified = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(index);
            let _ = filetime_like_touch(&path, modified);
        }
        let cache = cache(&dir, 25);
        cache.evict_to_budget();
        let (bytes, count) = cache.stats();
        assert!(bytes <= 25, "{bytes}");
        assert!(count <= 2, "{count}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `std::fs::File::set_modified` is stable since 1.75; keep the test without extra crates.
    fn filetime_like_touch(path: &Path, modified: SystemTime) -> std::io::Result<()> {
        let file = std::fs::OpenOptions::new().write(true).open(path)?;
        file.set_modified(modified)
    }

    #[test]
    fn decodes_the_protocol_url_and_guesses_types() {
        assert_eq!(
            decode_image_url("nuvio-img://local/https%3A%2F%2Fcdn.invalid%2Fa.jpg").as_deref(),
            Some("https://cdn.invalid/a.jpg")
        );
        // WebView2 keeps the host segment in the request.
        assert_eq!(
            decode_image_url("nuvio-img://localhost/local/https%3A%2F%2Fcdn.invalid%2Fa.jpg").as_deref(),
            Some("https://cdn.invalid/a.jpg")
        );
        assert_eq!(
            decode_image_url("http://nuvio-img.localhost/local/https%3A%2F%2Fcdn.invalid%2Fa.jpg").as_deref(),
            Some("https://cdn.invalid/a.jpg")
        );
        assert_eq!(
            decode_image_url("nuvio-img://local/file%3A%2F%2Fetc%2Fpasswd"),
            None
        );
        assert_eq!(decode_image_url("https://cdn.invalid/a.jpg"), None);
        assert_eq!(guess_content_type("https://cdn.invalid/A.WEBP?x=1"), "image/webp");
        assert_eq!(
            guess_content_type("https://cdn.invalid/a"),
            "application/octet-stream"
        );
        assert_eq!(
            cache_key("https://a.invalid/x.jpg"),
            cache_key("https://a.invalid/x.jpg")
        );
        assert_ne!(
            cache_key("https://a.invalid/x.jpg"),
            cache_key("https://a.invalid/y.jpg")
        );
    }

    #[test]
    fn decodes_the_size_hint_query() {
        let encoded = "http://nuvio-img.localhost/local/https%3A%2F%2Fcdn.invalid%2Fa.jpg?w=640";
        let request = decode_image_request(encoded).unwrap();
        assert_eq!(request.url, "https://cdn.invalid/a.jpg");
        assert_eq!(request.max_long_edge, Some(640));
        let no_hint = decode_image_request("nuvio-img://local/https%3A%2F%2Fcdn.invalid%2Fa.jpg").unwrap();
        assert_eq!(no_hint.max_long_edge, None);
        let invalid =
            decode_image_request("nuvio-img://local/https%3A%2F%2Fcdn.invalid%2Fa.jpg?w=0").unwrap();
        assert_eq!(invalid.max_long_edge, None);
    }

    #[test]
    fn resize_preserves_aspect_and_never_upscales() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
            .write_image(
                &vec![128u8; 400 * 200 * 3],
                400,
                200,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let (resized, mime) = resize_encoded(&bytes, 100, "image/jpeg").unwrap();
        assert_eq!(mime, "image/png");
        let decoded = image::load_from_memory(&resized).unwrap();
        assert_eq!(decoded.dimensions(), (100, 50));
        assert!(resize_encoded(&bytes, 1000, "image/jpeg").is_none());
        assert!(resize_encoded(&bytes, 100, "image/svg+xml").is_none());
    }

    #[tokio::test]
    async fn sized_request_caches_the_resized_variant() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
            .write_image(
                &vec![64u8; 400 * 200 * 3],
                400,
                200,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let body: &'static [u8] = Box::leak(bytes.into_boxed_slice());
        let (base, server) = serve_body(1, body);
        let dir = temp_dir("sized");
        let cache = cache(&dir, 1024 * 1024);
        let url = format!("{base}/poster.jpg");
        let first = cache.get_sized(&url, Some(100)).await.unwrap();
        assert!(!first.from_cache);
        let decoded = image::load_from_memory(&first.bytes).unwrap();
        assert_eq!(decoded.dimensions(), (100, 50));
        let second = cache.get_sized(&url, Some(100)).await.unwrap();
        assert!(second.from_cache);
        assert_eq!(second.bytes, first.bytes);
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn request_resolver_injects_headers_and_caches_under_public_url() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 4096];
                let read = stream.read(&mut buffer).unwrap();
                let req = String::from_utf8_lossy(&buffer[..read]).into_owned();
                let authorized = req.lines().any(|line| {
                    line.to_ascii_lowercase()
                        .starts_with("x-plex-token: secret-plex-token")
                });
                requests.push(req);
                let (status, body) = if authorized {
                    ("200 OK", b"plex-poster-bytes".as_slice())
                } else {
                    ("401 Unauthorized", b"".as_slice())
                };
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
            requests
        });

        let dir = temp_dir("resolver-plex");
        let public_url = format!("{base}/photo/:/transcode?url=%2Fthumb#nuvio-plex=c1");
        let stale_url = "http://192.0.2.50:32400/photo/:/transcode?url=%2Fthumb#nuvio-plex=c1";

        let unauthenticated = guarded_cache(&dir, &[&base]);
        assert!(matches!(
            unauthenticated.get(&public_url).await,
            Err(NetError::Status { status: 401, .. })
        ));

        let current_base = base.clone();
        let authenticated = guarded_cache(&dir, &[&base])
            .with_request_resolver(Arc::new(move |raw| {
                raw.ends_with("#nuvio-plex=c1").then(|| ImageFetchRequest {
                    url: format!(
                        "{current_base}/photo/:/transcode?url=%2Fthumb&X-Plex-Token=secret-plex-token"
                    ),
                    headers: vec![("X-Plex-Token".into(), "secret-plex-token".into())],
                })
            }))
            .unwrap();

        let fetched = authenticated.get(stale_url).await.unwrap();
        assert!(!fetched.from_cache);
        assert_eq!(fetched.bytes, b"plex-poster-bytes");

        // Second read uses the public-URL disk cache without touching the server.
        let cached = authenticated.get(stale_url).await.unwrap();
        assert!(cached.from_cache);
        assert_eq!(cached.bytes, b"plex-poster-bytes");
        assert!(authenticated.has(stale_url));
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains("secret-plex-token"));
        }

        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(!requests[0].contains("secret-plex-token"));
        assert!(requests[1].contains("secret-plex-token"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn resolved_requests_never_follow_redirects_and_honor_local_guard() {
        let (base, server) = serve_redirect("https://evil.example/steal");
        let dir = temp_dir("resolver-redirect");
        let target = base.clone();
        let cache = guarded_cache(&dir, &[&base])
            .with_request_resolver(Arc::new(move |_| {
                Some(ImageFetchRequest {
                    url: format!("{target}/photo/:/transcode?X-Plex-Token=secret-token"),
                    headers: vec![("X-Plex-Token".into(), "secret-token".into())],
                })
            }))
            .unwrap();
        let public = format!("{base}/photo/:/transcode#nuvio-plex=c1");
        let err = cache.get(&public).await.unwrap_err();
        assert!(!format!("{err:?}").contains("secret-token"));
        assert!(matches!(err, NetError::Status { status: 302, .. }));
        server.join().unwrap();

        let blocked_cache = guarded_cache(&dir, &["https://addon.example"])
            .with_request_resolver(Arc::new(move |_| {
                Some(ImageFetchRequest {
                    url: "http://127.0.0.1:32400/photo/:/transcode?X-Plex-Token=secret-token".into(),
                    headers: vec![],
                })
            }))
            .unwrap();
        let err = blocked_cache.get(&public).await.unwrap_err();
        assert!(!format!("{err:?}").contains("secret-token"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

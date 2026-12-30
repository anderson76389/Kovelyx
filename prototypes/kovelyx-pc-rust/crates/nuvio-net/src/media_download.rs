//! Resumable HTTP media transfer shared by the desktop frontends.
//! The caller owns profile policy, persistence, the progress consumer and cancellation.
use crate::target_guard::LocalTargetGuard;
use nuvio_core::downloads::DownloadItem;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::AsyncWriteExt;

pub const MAX_TRANSIENT_RETRIES: u32 = 10;
const PROGRESS_INTERVAL: Duration = Duration::from_secs(1);
const MAX_RETRY_DELAY_MS: u64 = 30_000;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// Create the native media client. Each DNS lookup and redirect is subject to the same guard
/// used for images; callers still verify literal IP targets before the first request.
pub fn guarded_client(
    guard: &Arc<LocalTargetGuard>,
    same_origin_only: bool,
) -> Result<reqwest::Client, TransferError> {
    let redirects = Arc::clone(guard);
    reqwest::Client::builder()
        // The download's own `Referer`, not the redirecting URL.
        .referer(false)
        .connect_timeout(REQUEST_TIMEOUT)
        .read_timeout(REQUEST_TIMEOUT)
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .redirect(reqwest::redirect::Policy::custom(move |hop| {
            let origin_changed = hop
                .previous()
                .last()
                .is_some_and(|from| from.origin() != hop.url().origin());
            if hop.previous().len() >= crate::target_guard::MAX_REDIRECTS {
                return hop.error("Too many download redirects");
            }
            if origin_changed && same_origin_only {
                return hop.error("A protected download redirected to a different origin");
            }
            if !hop.url().username().is_empty()
                || hop.url().password().is_some()
                || redirects.check_url(hop.url()).is_err()
            {
                return hop.error("Download redirected to an untrusted target");
            }
            hop.follow()
        }))
        .dns_resolver(guard.resolver())
        .build()
        .map_err(|_| TransferError::Fatal("Cannot initialize the media download client".into()))
}

fn path_to_file_uri(path: &Path) -> Option<String> {
    reqwest::Url::from_file_path(path).ok().map(String::from)
}

pub fn is_safe_file_name(file_name: &str) -> bool {
    !file_name.is_empty()
        && file_name.trim() == file_name
        && !file_name.ends_with('.')
        && !file_name.contains(['/', '\\', ':', '\0'])
        && Path::new(file_name).file_name().and_then(|name| name.to_str()) == Some(file_name)
}

#[derive(Debug, Clone, Copy)]
pub struct TransferOptions {
    pub progress_interval: Duration,
    pub retry_attempts: u32,
    pub retry_base_ms: Option<u64>,
    pub header_timeout: Duration,
    pub max_bytes: Option<u64>,
}

impl Default for TransferOptions {
    fn default() -> Self {
        Self {
            progress_interval: PROGRESS_INTERVAL,
            retry_attempts: MAX_TRANSIENT_RETRIES,
            retry_base_ms: None,
            header_timeout: REQUEST_TIMEOUT,
            max_bytes: None,
        }
    }
}

impl TransferOptions {
    pub fn retry_delay(&self, failed_attempts: u32) -> Duration {
        if let Some(base) = self.retry_base_ms {
            return Duration::from_millis(base);
        }
        let exponent = failed_attempts.clamp(1, 5);
        let delay_ms = (1000u64 << exponent).min(MAX_RETRY_DELAY_MS);
        Duration::from_millis(delay_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferError {
    Paused,
    Transient(String),
    Fatal(String),
}

/// A cooperative pause. The transfer flushes its current bytes before returning.
#[derive(Clone, Default)]
pub struct TransferPause(Arc<tokio::sync::Notify>);
impl TransferPause {
    /// Wake the transfer even if the request has not begun polling yet.
    pub fn request(&self) {
        self.0.notify_one();
    }
    /// For what goes before the request of the transfer.
    pub async fn requested(&self) {
        self.0.notified().await
    }
}
async fn pause_requested(pause: Option<&TransferPause>) {
    if let Some(pause) = pause {
        pause.0.notified().await
    } else {
        std::future::pending::<()>().await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentRange {
    pub start: u64,
    pub end: u64,
    pub total: Option<u64>,
}

pub fn parse_content_range(header: Option<&str>) -> Option<ContentRange> {
    let header = header?.trim();
    if !header
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bytes "))
    {
        return None;
    }
    let rest = header.get(6..)?;
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start: u64 = start.trim().parse().ok()?;
    let end: u64 = end.trim().parse().ok()?;
    let total = if total.trim() == "*" {
        None
    } else {
        Some(total.trim().parse::<u64>().ok()?)
    };
    if end < start || total.is_some_and(|total| end >= total) {
        return None;
    }
    Some(ContentRange { start, end, total })
}

pub fn parse_content_range_total(header: Option<&str>) -> Option<u64> {
    let value = header?.trim();
    let (_, total) = value.rsplit_once('/')?;
    let total = total.trim();
    if total == "*" {
        return None;
    }
    total.parse::<u64>().ok().filter(|total| *total > 0)
}

pub fn resolve_total_bytes(
    starting_bytes: u64,
    is_partial_resume: bool,
    content_range_header: Option<&str>,
    content_length: Option<u64>,
) -> Option<u64> {
    if let Some(total) = parse_content_range_total(content_range_header) {
        return Some(total);
    }
    let normalized_length = content_length.filter(|length| *length > 0)?;
    if is_partial_resume && starting_bytes > 0 {
        starting_bytes.checked_add(normalized_length)
    } else {
        Some(normalized_length)
    }
}

pub fn partial_length(path: &Path) -> u64 {
    std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

pub type ProgressCallback = Arc<dyn Fn(i64, Option<i64>) + Send + Sync>;

async fn download_attempt(
    client: &reqwest::Client,
    item: &DownloadItem,
    temp_file: &Path,
    progress: Option<&ProgressCallback>,
    options: TransferOptions,
    pause: Option<&TransferPause>,
) -> Result<Option<u64>, TransferError> {
    let mut resume_from = partial_length(temp_file);
    let mut response = tokio::select! {
        biased;
        _=pause_requested(pause)=>return Err(TransferError::Paused),
        response=send_download_request(client,item,(resume_from>0).then_some(resume_from),options.header_timeout)=>response?,
    };
    let mut status = response.status().as_u16();
    if resume_from > 0 {
        let content_range = parse_content_range(
            response
                .headers()
                .get("content-range")
                .and_then(|value| value.to_str().ok()),
        );
        if status == 416 || (status == 206 && content_range.map(|range| range.start) != Some(resume_from)) {
            drop(response);
            resume_from = 0;
            response = tokio::select! { biased; _=pause_requested(pause)=>return Err(TransferError::Paused), response=send_download_request(client,item,None,options.header_timeout)=>response? };
            status = response.status().as_u16();
        }
    }
    let range_end_exclusive = if status == 206 {
        let content_range = parse_content_range(
            response
                .headers()
                .get("content-range")
                .and_then(|value| value.to_str().ok()),
        );
        match content_range {
            Some(range) if range.start == resume_from && range.total.is_some() => Some(range.end + 1),
            _ => {
                return Err(TransferError::Fatal(
                    "Download server returned an unusable byte range for a full request".into(),
                ));
            }
        }
    } else {
        None
    };
    if status != 200 && status != 206 {
        drop(response);
        let message = format!("Download failed with HTTP {status}");
        if status == 408 || status == 429 || (500..=599).contains(&status) {
            return Err(TransferError::Transient(message));
        }
        return Err(TransferError::Fatal(message));
    }
    if response.headers().get("content-encoding").is_some_and(|value| {
        !value
            .to_str()
            .ok()
            .is_some_and(|encoding| encoding.eq_ignore_ascii_case("identity"))
    }) {
        return Err(TransferError::Fatal(
            "The server did not send byte-for-byte media".into(),
        ));
    }
    let is_partial_resume = status == 206 && resume_from > 0;
    let append_to_temp = is_partial_resume;
    let starting_bytes = if append_to_temp { resume_from } else { 0 };
    if !append_to_temp && temp_file.exists() {
        let _ = tokio::fs::remove_file(temp_file).await;
    }
    let content_range_total = parse_content_range_total(
        response
            .headers()
            .get("content-range")
            .and_then(|value| value.to_str().ok()),
    );
    let content_range_total_header = content_range_total.map(|total| format!("bytes 0-0/{total}"));
    let content_length = response
        .headers()
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let total_bytes = resolve_total_bytes(
        starting_bytes,
        is_partial_resume,
        content_range_total_header.as_deref(),
        content_length,
    );
    if let Some(max) = options.max_bytes
        && (starting_bytes > max || total_bytes.is_some_and(|total| total > max))
    {
        return Err(TransferError::Fatal(
            "Download exceeds the maximum supported size".into(),
        ));
    }
    let mut downloaded_bytes = starting_bytes;
    if let Some(callback) = progress {
        callback(downloaded_bytes as i64, total_bytes.map(|total| total as i64));
    }
    let mut file = if append_to_temp {
        tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(temp_file)
            .await
            .map_err(|error| TransferError::Transient(error.to_string()))?
    } else {
        tokio::fs::File::create(temp_file)
            .await
            .map_err(|error| TransferError::Transient(error.to_string()))?
    };
    let mut last_progress_at = Instant::now();
    loop {
        let chunk = tokio::select! {
            biased;
            _ = pause_requested(pause) => {
                file.flush().await.map_err(|_|TransferError::Fatal("Could not save partial download".into()))?;
                return Err(TransferError::Paused);
            },
            chunk = response.chunk() => chunk.map_err(|error| TransferError::Transient(error.without_url().to_string()))?,
        };
        let Some(chunk) = chunk else { break };
        let next = downloaded_bytes
            .checked_add(chunk.len() as u64)
            .ok_or_else(|| TransferError::Fatal("Download exceeds the maximum supported size".into()))?;
        if options.max_bytes.is_some_and(|max| next > max) {
            return Err(TransferError::Fatal(
                "Download exceeds the maximum supported size".into(),
            ));
        }
        if range_end_exclusive.or(total_bytes).is_some_and(|end| next > end) {
            return Err(TransferError::Fatal(
                "Download server returned more bytes than its Content-Range".into(),
            ));
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| TransferError::Transient(error.to_string()))?;
        downloaded_bytes = next;
        if last_progress_at.elapsed() >= options.progress_interval {
            last_progress_at = Instant::now();
            if let Some(callback) = progress {
                callback(downloaded_bytes as i64, total_bytes.map(|total| total as i64));
            }
        }
    }
    file.flush()
        .await
        .map_err(|error| TransferError::Transient(error.to_string()))?;
    file.sync_all()
        .await
        .map_err(|_| TransferError::Fatal("Could not save the download to disk".into()))?;
    drop(file);
    if let Some(callback) = progress {
        callback(downloaded_bytes as i64, total_bytes.map(|total| total as i64));
    }
    if let Some(total) = total_bytes
        && downloaded_bytes < total
    {
        return Err(TransferError::Transient(format!(
            "Connection closed after {downloaded_bytes} of {total} bytes"
        )));
    }
    Ok(total_bytes)
}

async fn send_download_request(
    client: &reqwest::Client,
    item: &DownloadItem,
    range_start: Option<u64>,
    header_timeout: Duration,
) -> Result<reqwest::Response, TransferError> {
    let mut builder = client.get(&item.source_url).header("Accept-Encoding", "identity");
    for (key, value) in &item.source_headers {
        if !key.trim().is_empty() && !value.trim().is_empty() {
            builder = builder.header(key, value);
        }
    }
    if let Some(start) = range_start.filter(|start| *start > 0) {
        builder = builder.header("Range", format!("bytes={start}-"));
    }
    let response = tokio::time::timeout(header_timeout, builder.send())
        .await
        .map_err(|_| TransferError::Transient("Download request timed out".into()))?;
    response.map_err(|error| TransferError::Transient(error.without_url().to_string()))
}

#[derive(Debug)]
pub struct TransferResult {
    pub local_file_uri: String,
    pub total_bytes: Option<u64>,
}

async fn transfer_to_temp(
    client: &reqwest::Client,
    item: &DownloadItem,
    temp_file: &Path,
    progress: Option<&ProgressCallback>,
    options: TransferOptions,
    pause: Option<&TransferPause>,
) -> Result<Option<u64>, TransferError> {
    let mut failed_attempts_without_progress = 0u32;
    loop {
        let bytes_before_attempt = partial_length(temp_file);
        let result = download_attempt(client, item, temp_file, progress, options, pause).await;
        match result {
            Ok(total) => return Ok(total),
            Err(TransferError::Paused) => return Err(TransferError::Paused),
            Err(TransferError::Fatal(message)) => return Err(TransferError::Fatal(message)),
            Err(TransferError::Transient(message)) => {
                if partial_length(temp_file) > bytes_before_attempt {
                    failed_attempts_without_progress = 0;
                }
                failed_attempts_without_progress += 1;
                if failed_attempts_without_progress > options.retry_attempts {
                    let message = if message.trim().is_empty() || message == "closed" {
                        "Connection lost".to_owned()
                    } else {
                        message
                    };
                    return Err(TransferError::Fatal(message));
                }
                tokio::select! {
                    biased;
                    _=pause_requested(pause)=>return Err(TransferError::Paused),
                    _=tokio::time::sleep(options.retry_delay(failed_attempts_without_progress))=>{}
                }
            }
        }
    }
}

pub async fn transfer_item(
    client: &reqwest::Client,
    root: &Path,
    item: &DownloadItem,
    progress: Option<&ProgressCallback>,
    options: TransferOptions,
) -> Result<TransferResult, TransferError> {
    transfer_item_controlled(client, root, item, progress, options, None).await
}

pub async fn transfer_item_controlled(
    client: &reqwest::Client,
    root: &Path,
    item: &DownloadItem,
    progress: Option<&ProgressCallback>,
    options: TransferOptions,
    pause: Option<&TransferPause>,
) -> Result<TransferResult, TransferError> {
    if !is_safe_file_name(&item.file_name) {
        return Err(TransferError::Fatal("Invalid download file name".into()));
    }
    let _ = tokio::fs::create_dir_all(root).await;
    let destination = root.join(&item.file_name);
    let temp_file = root.join(format!("{}.part", item.file_name));
    for path in [&destination, &temp_file] {
        if let Ok(meta) = tokio::fs::symlink_metadata(path).await
            && !meta.file_type().is_file()
        {
            return Err(TransferError::Fatal("Invalid download file".into()));
        }
    }
    let total_bytes = transfer_to_temp(client, item, &temp_file, progress, options, pause).await?;
    let partial = tokio::fs::metadata(&temp_file)
        .await
        .map_err(|_| TransferError::Fatal("Could not read the partial download".into()))?;
    if partial.len() == 0 {
        return Err(TransferError::Fatal(
            "The server returned an empty download".into(),
        ));
    }
    // Both names are in the same directory: never publish a partially copied destination.
    tokio::fs::rename(&temp_file, &destination)
        .await
        .map_err(|_| TransferError::Fatal("Could not finalize the download".into()))?;
    let final_size = tokio::fs::metadata(&destination)
        .await
        .map_err(|_| TransferError::Fatal("Could not read the completed download".into()))?
        .len();
    let local_file_uri =
        path_to_file_uri(&destination).ok_or_else(|| TransferError::Fatal("Invalid download path".into()))?;
    Ok(TransferResult {
        local_file_uri,
        total_bytes: Some(total_bytes.unwrap_or(final_size)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::{
        io::{BufRead, BufReader, Write},
        net::{TcpListener, TcpStream},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Directory(std::path::PathBuf);
    impl Directory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "nuvio-share-transfer-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn accept(listener: &TcpListener) -> (TcpStream, String) {
        listener.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let mut stream = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(8) =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("missing HTTP test request: {e}"),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut all = String::new();
        let mut reader = BufReader::new(&mut stream);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            all.push_str(&line);
        }
        (stream, all)
    }
    fn fixture() -> (TcpListener, String, Arc<LocalTargetGuard>) {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let source = format!("http://{}/video.mp4", socket.local_addr().unwrap());
        let target = source.clone();
        let guard = LocalTargetGuard::with_source(Arc::new(move || vec![target.clone()]));
        (socket, source, guard)
    }
    fn item(source_url: String) -> DownloadItem {
        DownloadItem {
            source_url,
            file_name: "item.mp4".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn pause_retains_partial_then_range_finishes_atomically() {
        let d = Directory::new();
        let (server, source, guard) = fixture();
        let client = guarded_client(&guard, false).unwrap();
        let target = item(source);
        let (ready, got_ready) = tokio::sync::oneshot::channel();
        let (resume, await_resume) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut first, headers) = accept(&server);
            assert!(!headers.to_ascii_lowercase().contains("range:"));
            first
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n1234")
                .unwrap();
            await_resume.recv_timeout(Duration::from_secs(8)).unwrap();
            drop(first);
            let (mut second, headers) = accept(&server);
            assert!(headers.to_ascii_lowercase().contains("range: bytes=4-\r\n"));
            second.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-7/8\r\nContent-Length: 4\r\nConnection: close\r\n\r\n5678").unwrap();
        });
        let cb = std::sync::Mutex::new(Some(ready));
        let progress: ProgressCallback = Arc::new(move |bytes, _| {
            if bytes >= 4
                && let Some(s) = cb.lock().unwrap().take()
            {
                let _ = s.send(());
            }
        });
        let dir = d.0.clone();
        let paused = target.clone();
        let first = client.clone();
        let pause = TransferPause::default();
        let request_pause = pause.clone();
        let task = tokio::spawn(async move {
            transfer_item_controlled(
                &first,
                &dir,
                &paused,
                Some(&progress),
                TransferOptions {
                    progress_interval: Duration::ZERO,
                    ..Default::default()
                },
                Some(&pause),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(5), got_ready)
            .await
            .unwrap()
            .unwrap();
        assert!(!d.0.join("item.mp4").exists());
        request_pause.request();
        assert!(matches!(task.await.unwrap(), Err(TransferError::Paused)));
        assert_eq!(std::fs::read(d.0.join("item.mp4.part")).unwrap(), b"1234");
        resume.send(()).unwrap();
        let complete = transfer_item(&client, &d.0, &target, None, Default::default())
            .await
            .unwrap();
        assert_eq!(complete.total_bytes, Some(8));
        assert_eq!(std::fs::read(d.0.join("item.mp4")).unwrap(), b"12345678");
        assert!(!d.0.join("item.mp4.part").exists());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn guarded_origin_keeps_headers_on_same_origin_and_blocks_cross_origin_forwarding() {
        let d = Directory::new();
        let (server, source, guard) = fixture();
        let (other, other_url, _) = fixture();
        let guarded = guarded_client(&guard, true).unwrap();
        let mut target = item(source);
        target
            .source_headers
            .insert("X-Test-Access".into(), "disposable".into());
        let server = std::thread::spawn(move || {
            let (mut first, headers) = accept(&server);
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("x-test-access: disposable\r\n")
            );
            first.write_all(b"HTTP/1.1 302 Found\r\nLocation: /same.mp4\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            let (mut second, headers) = accept(&server);
            assert!(headers.starts_with("GET /same.mp4"));
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("x-test-access: disposable\r\n")
            );
            write!(second,"HTTP/1.1 302 Found\r\nLocation: {other_url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        assert!(
            transfer_item(
                &guarded,
                &d.0,
                &target,
                None,
                TransferOptions {
                    retry_attempts: 0,
                    ..Default::default()
                }
            )
            .await
            .is_err()
        );
        other.set_nonblocking(true).unwrap();
        assert_eq!(other.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert!(!d.0.join("item.mp4").exists());
        server.join().unwrap();
    }

    #[tokio::test]
    async fn byte_limit_and_invalid_range_never_publish_final_file() {
        for (res, max) in [
            (
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/8\r\nContent-Length: 5\r\nConnection: close\r\n\r\n12345",
                50,
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\n12345678",
                4,
            ),
        ] {
            let d = Directory::new();
            let (server, source, guard) = fixture();
            let thread = std::thread::spawn(move || {
                let (mut conn, _) = accept(&server);
                conn.write_all(res.as_bytes()).unwrap();
            });
            let c = guarded_client(&guard, false).unwrap();
            let result = transfer_item(
                &c,
                &d.0,
                &item(source),
                None,
                TransferOptions {
                    retry_attempts: 0,
                    max_bytes: Some(max),
                    ..Default::default()
                },
            )
            .await;
            assert!(matches!(result, Err(TransferError::Fatal(_))));
            assert!(!d.0.join("item.mp4").exists());
            thread.join().unwrap();
        }
    }
}

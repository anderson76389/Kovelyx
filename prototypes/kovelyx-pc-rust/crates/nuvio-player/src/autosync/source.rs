use reqwest::{
    Client,
    header::{CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, HeaderName, HeaderValue},
};
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

/// Upstream `EmbeddedSubtitleTimelineLoader`: `INITIAL_PROBE_BYTES`, `MAX_TOTAL_DOWNLOAD_BYTES`,
/// `MAX_RANGE_REQUESTS`, `TOTAL_TIMEOUT_MS` and the 5 s per-request cap of `fetchRange`.
const INITIAL_PROBE_BYTES: usize = 512 * 1024;
const MAX_TOTAL_DOWNLOAD_BYTES: usize = 24 * 1024 * 1024;
const MAX_RANGE_REQUESTS: usize = 16;
const TOTAL_TIMEOUT_MS: u64 = 7_000;
const REQUEST_TIMEOUT_MS: u64 = 5_000;

pub(super) struct Input<'a> {
    /// `RangeResponse.totalLength`: `None` when the server never reports the total size.
    pub length: Option<u64>,
    file: Option<std::fs::File>,
    remote: Option<Remote<'a>>,
}

struct Remote<'a> {
    url: &'a str,
    client: Client,
    runtime: tokio::runtime::Handle,
    deadline: Instant,
    remaining: usize,
    requests: usize,
    cache: Vec<(u64, Vec<u8>)>,
}

impl<'a> Input<'a> {
    pub fn open(
        url: &'a str,
        headers: &[(String, String)],
        runtime: &tokio::runtime::Handle,
    ) -> Option<Self> {
        if !url.to_ascii_lowercase().starts_with("http://")
            && !url.to_ascii_lowercase().starts_with("https://")
        {
            let file = std::fs::File::open(url).ok()?;
            let info = file.metadata().ok()?;
            return info.is_file().then_some(Self {
                length: Some(info.len()),
                file: Some(file),
                remote: None,
            });
        }
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            let name = HeaderName::from_bytes(name.trim().as_bytes()).ok()?;
            if !matches!(
                name.as_str(),
                "host" | "range" | "content-length" | "transfer-encoding" | "connection" | "accept-encoding"
            ) {
                map.insert(name, HeaderValue::from_str(value.trim()).ok()?);
            }
        }
        let client = Client::builder()
            .default_headers(map)
            // The stream's own `Referer`, not the redirecting URL (TST-38).
            .referer(false)
            // `containerIndexHttpClient`: `followRedirects(true)`; OkHttp follows up to 20 hops.
            .redirect(reqwest::redirect::Policy::limited(20))
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .build()
            .ok()?;
        let mut remote = Remote {
            url,
            client,
            runtime: runtime.clone(),
            deadline: Instant::now() + Duration::from_millis(TOTAL_TIMEOUT_MS),
            remaining: MAX_TOTAL_DOWNLOAD_BYTES,
            requests: MAX_RANGE_REQUESTS,
            cache: Vec::new(),
        };
        // `initial.totalLength`: only the first probe reports the total, as upstream.
        let length = remote.fetch(0, INITIAL_PROBE_BYTES, None)?;
        Some(Self {
            length,
            file: None,
            remote: Some(remote),
        })
    }

    /// Reads exactly `size` bytes at `offset`, or `None` when the file ends first.
    pub fn read(&mut self, offset: u64, size: usize) -> Option<Vec<u8>> {
        let end = offset.checked_add(size as u64)?;
        if let Some(length) = self.length
            && end > length
        {
            return None;
        }
        self.read_from(offset, size, true)
    }

    /// Reads up to `size` bytes at `offset`; fewer only when the file ends first
    /// (`readRangeResponse` keeps a shorter body when the server sends fewer bytes).
    pub fn read_up_to(&mut self, offset: u64, size: usize) -> Option<Vec<u8>> {
        if let Some(length) = self.length {
            let remaining = length.checked_sub(offset)?;
            if remaining == 0 {
                return None;
            }
            return self.read_from(offset, size.min(remaining as usize), true);
        }
        self.read_from(offset, size, false)
    }

    fn read_from(&mut self, offset: u64, size: usize, exact: bool) -> Option<Vec<u8>> {
        let Input { length, file, remote } = self;
        if let Some(file) = file {
            file.seek(SeekFrom::Start(offset)).ok()?;
            let mut bytes = vec![0; size];
            file.read_exact(&mut bytes).ok()?;
            return Some(bytes);
        }
        let remote = remote.as_mut()?;
        // Only the initial probe's total is used (`initial.totalLength`), as upstream; a later
        // `Content-Range` total is not adopted.
        let known = *length;
        let mut result = Vec::with_capacity(size.min(256 * 1024));
        let mut cursor = offset;
        while result.len() < size {
            if let Some((start, data)) = remote
                .cache
                .iter()
                .find(|(start, data)| *start <= cursor && cursor - *start < data.len() as u64)
            {
                let begin = (cursor - start) as usize;
                let count = (data.len() - begin).min(size - result.len());
                result.extend_from_slice(&data[begin..begin + count]);
                cursor += count as u64;
                continue;
            }
            let remaining = match known {
                Some(total) => total.checked_sub(cursor)?,
                None => u64::MAX,
            };
            if remaining == 0 {
                break;
            }
            let want = ((size - result.len()) as u64).max(16 * 1024).min(remaining);
            if remote.fetch(cursor, want as usize, known).is_none() {
                break;
            }
        }
        if exact && result.len() != size {
            return None;
        }
        (!result.is_empty()).then_some(result)
    }
}

/// `parseContentRange`: `(start, end, total)`; the total may be `*`.
fn parse_content_range(value: &str) -> Option<(Option<u64>, Option<u64>, Option<u64>)> {
    let trimmed = value.trim();
    let rest = trimmed.strip_prefix("bytes ")?.trim();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let start = start.trim().parse::<u64>().ok();
    let end = end.trim().parse::<u64>().ok();
    if let (Some(start), Some(end)) = (start, end)
        && end < start
    {
        return None;
    }
    let total = total.trim();
    let total = if total == "*" {
        None
    } else {
        Some(total.parse::<u64>().ok()?)
    };
    Some((start, end, total))
}

impl Remote<'_> {
    /// Upstream `fetchRange` + `readRangeResponse`: redirects are followed (by the client),
    /// a `200 OK` is accepted at offset 0 (`requirePartialContent = false`), a `206` must start
    /// at the requested offset and its `Content-Range` total (when not `*`) gives the file
    /// length; a body may be shorter than requested (the caller loops for the rest), and the
    /// body is never read past the requested length. The total may stay unknown.
    /// Reads the body into the cache; returns the response's `Content-Range` total (the first
    /// probe uses it for `Input.length`). The body is moved into the cache, not copied.
    fn fetch(&mut self, start: u64, size: usize, known: Option<u64>) -> Option<Option<u64>> {
        self.requests = self.requests.checked_sub(1)?;
        if size > self.remaining {
            return None;
        }
        let last = start.checked_add(size as u64)?.checked_sub(1)?;
        let budget = self.deadline.checked_duration_since(Instant::now())?;
        let timeout = budget.min(Duration::from_millis(REQUEST_TIMEOUT_MS));
        let request = self
            .client
            .get(self.url)
            .header("Accept-Encoding", "identity")
            .header("Range", format!("bytes={start}-{last}"))
            .timeout(timeout);
        let (total, data) = self.runtime.block_on(async {
            let mut response = request.send().await.ok()?;
            let status = response.status();
            if !status.is_success() {
                return None;
            }
            if start > 0 && status.as_u16() != 206 {
                return None;
            }
            let content_range = response
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|value| value.to_str().ok());
            let total = if status.as_u16() == 206 {
                let (range_start, _range_end, range_total) = content_range.and_then(parse_content_range)?;
                if range_start != Some(start) {
                    return None;
                }
                range_total
            } else {
                // `200 OK`: the whole file starts at offset 0; `Content-Length` is the total
                // when the server sends one.
                response
                    .headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.trim().parse::<u64>().ok())
            };
            if let Some(total) = total
                && (known.is_some_and(|expected| expected != total) || total <= start)
            {
                return None;
            }
            let max_read = match total {
                Some(total) => (total - start).min(size as u64) as usize,
                None => size,
            };
            let mut data = Vec::with_capacity(max_read.min(256 * 1024));
            while data.len() < max_read {
                match response.chunk().await.ok()? {
                    Some(chunk) => {
                        if chunk.is_empty() {
                            continue;
                        }
                        let take = chunk.len().min(max_read - data.len());
                        data.extend_from_slice(&chunk[..take]);
                    }
                    None => break,
                }
            }
            (!data.is_empty()).then_some((total, data))
        })?;
        self.remaining -= data.len();
        self.cache.push((start, data));
        Some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use std::net::TcpListener;

    #[test]
    fn remote_range_uses_injected_runtime_handle_without_ambient_runtime() {
        let body: Vec<u8> = (0..2048u32).map(|value| value as u8).collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server_body = body.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 2048];
            let mut received = Vec::new();
            loop {
                let count = stream.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
                if received.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                server_body.len() - 1,
                server_body.len(),
                server_body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.write_all(&server_body).unwrap();
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        let url = format!("http://{address}/reference.mkv");
        let worker = std::thread::spawn(move || {
            let mut input = Input::open(&url, &[], &handle).expect("remote input");
            let data = input.read_up_to(100, 16).expect("cached range");
            (input.length, data)
        });
        let (length, data) = worker.join().unwrap();
        server.join().unwrap();
        assert_eq!(length, Some(body.len() as u64));
        assert_eq!(data, body[100..116]);
    }
}

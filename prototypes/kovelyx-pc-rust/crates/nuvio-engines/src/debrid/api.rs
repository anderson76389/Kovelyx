//! Port of `DebridApiClients.kt`, `DebridApiModels.kt` and `DebridUrlEncoding.kt` (the Torbox,
//! Real-Debrid and Premiumize clients used by sign-in, validation, cache checks and resolving).
//! The cloud library endpoints stay in `clients.rs` until the cloud library is audited.

use nuvio_net::{DEFAULT_RAW_RESPONSE_MAX_BYTES, HttpClient, NetError, RawResponse};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---- DebridUrlEncoding ----------------------------------------------------------------------

fn percent_encode(value: &str, space_as_plus: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(byte as char);
        } else if space_as_plus && byte == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0F) as usize] as char);
        }
    }
    out
}

/// `encodePathSegment`.
pub fn encode_path_segment(value: &str) -> String {
    percent_encode(value, false)
}

/// `encodeFormValue`.
pub fn encode_form_value(value: &str) -> String {
    percent_encode(value, true)
}

/// `queryString`: pairs with a value, `key=value` joined by `&`.
pub fn query_string(pairs: &[(&str, Option<&str>)]) -> String {
    pairs
        .iter()
        .filter_map(|(key, value)| {
            value.map(|value| format!("{}={}", encode_path_segment(key), encode_path_segment(value)))
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn form_body(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(key, value)| format!("{}={}", encode_form_value(key), encode_form_value(value)))
        .collect::<Vec<_>>()
        .join("&")
}

// ---- DebridApiResponse ----------------------------------------------------------------------

/// `DebridApiResponse`.
#[derive(Debug, Clone)]
pub struct DebridApiResponse<T> {
    pub status: u16,
    pub body: Option<T>,
    pub raw_body: String,
}

impl<T> DebridApiResponse<T> {
    pub fn is_successful(&self) -> bool {
        (200..=299).contains(&self.status)
    }
}

/// `RawHttpResponse.decodeBody`: `null` for a blank body or one that does not decode.
fn decode_body<T: DeserializeOwned>(body: &str) -> Option<T> {
    if body.trim().is_empty() {
        return None;
    }
    serde_json::from_str(body).ok()
}

fn into_response<T: DeserializeOwned>(raw: RawResponse) -> DebridApiResponse<T> {
    DebridApiResponse {
        status: raw.status,
        body: decode_body(&raw.body),
        raw_body: raw.body,
    }
}

fn auth_headers(api_key: &str) -> Vec<(String, String)> {
    vec![("Authorization".into(), format!("Bearer {api_key}"))]
}

fn headers_with(mut headers: Vec<(String, String)>, content_type: Option<&str>) -> Vec<(String, String)> {
    if let Some(content_type) = content_type {
        headers.push(("Content-Type".into(), content_type.into()));
    }
    headers.push(("Accept".into(), "application/json".into()));
    headers
}

async fn send<T: DeserializeOwned>(
    http: &HttpClient,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: &str,
) -> Result<DebridApiResponse<T>, NetError> {
    let raw = http
        .request_raw(method, url, &headers, body, DEFAULT_RAW_RESPONSE_MAX_BYTES)
        .await?;
    Ok(into_response(raw))
}

// ---- DTOs (`DebridApiModels.kt`) ------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct TorboxEnvelopeDto<T> {
    #[serde(default)]
    pub success: Option<bool>,
    #[serde(default = "none")]
    pub data: Option<T>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

fn none<T>() -> Option<T> {
    None
}

#[derive(Debug, Clone, Deserialize)]
pub struct TorboxCreateTorrentDataDto {
    #[serde(default)]
    pub torrent_id: Option<i64>,
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub auth_id: Option<String>,
}

impl TorboxCreateTorrentDataDto {
    pub fn resolved_torrent_id(&self) -> Option<i64> {
        self.torrent_id.or(self.id)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct TorboxTorrentDataDto {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub files: Option<Vec<TorboxTorrentFileDto>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct TorboxTorrentFileDto {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub short_name: Option<String>,
    #[serde(default)]
    pub absolute_path: Option<String>,
    #[serde(default, rename = "mimetype")]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
}

impl TorboxTorrentFileDto {
    pub fn display_name(&self) -> String {
        [&self.name, &self.short_name, &self.absolute_path]
            .into_iter()
            .flatten()
            .find(|value| !value.trim().is_empty())
            .cloned()
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize)]
struct TorboxCheckCachedRequestDto<'a> {
    hashes: &'a [String],
}

#[derive(Debug, Clone, Deserialize)]
pub struct TorboxDeviceAuthorizationDto {
    #[serde(default)]
    pub device_code: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub verification_url: Option<String>,
    #[serde(default)]
    pub friendly_verification_url: Option<String>,
    #[serde(default)]
    pub interval: Option<i32>,
    #[serde(default)]
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct TorboxDeviceTokenRequestDto<'a> {
    device_code: &'a str,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TorboxDeviceTokenDto {
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub token_type: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TorboxCachedItemDto {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
    #[serde(default)]
    pub hash: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RealDebridAddTorrentDto {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub uri: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RealDebridTorrentInfoDto {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub bytes: Option<i64>,
    #[serde(default)]
    pub files: Option<Vec<RealDebridTorrentFileDto>>,
    #[serde(default)]
    pub links: Option<Vec<String>>,
}

impl RealDebridTorrentInfoDto {
    /// `firstDownloadLink`.
    pub fn first_download_link(&self) -> Option<String> {
        if !self
            .status
            .as_deref()
            .is_some_and(|status| status.eq_ignore_ascii_case("downloaded"))
        {
            return None;
        }
        self.links
            .as_deref()
            .unwrap_or_default()
            .iter()
            .find(|link| !link.trim().is_empty())
            .cloned()
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RealDebridTorrentFileDto {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub bytes: Option<i64>,
    #[serde(default)]
    pub selected: Option<i32>,
}

impl RealDebridTorrentFileDto {
    pub fn display_name(&self) -> String {
        let path = self.path.clone().unwrap_or_default();
        let last = path.rsplit('/').next().unwrap_or_default().to_string();
        if last.trim().is_empty() { path } else { last }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RealDebridUnrestrictLinkDto {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub filesize: Option<i64>,
    #[serde(default)]
    pub download: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PremiumizeDeviceAuthorizationDto {
    #[serde(default)]
    pub device_code: Option<String>,
    #[serde(default)]
    pub user_code: Option<String>,
    #[serde(default)]
    pub verification_uri: Option<String>,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    #[serde(default)]
    pub expires_in: Option<i32>,
    #[serde(default)]
    pub interval: Option<i32>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PremiumizeDeviceTokenDto {
    #[serde(default)]
    pub access_token: Option<String>,
    #[serde(default)]
    pub token_type: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PremiumizeAccountInfoDto {
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PremiumizeDirectDownloadDto {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub content: Option<Vec<PremiumizeDirectDownloadFileDto>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PremiumizeDirectDownloadFileDto {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
    #[serde(default)]
    pub link: Option<String>,
}

impl PremiumizeDirectDownloadFileDto {
    /// `displayName`: the part after the last `/` and then the last `\`.
    pub fn display_name(&self) -> String {
        let path = self.path.clone().unwrap_or_default();
        let after_slash = path.rsplit('/').next().unwrap_or_default();
        let last = after_slash.rsplit('\\').next().unwrap_or_default().to_string();
        if last.trim().is_empty() { path } else { last }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PremiumizeCacheCheckDto {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub response: Option<Vec<bool>>,
    #[serde(default)]
    pub filename: Option<Vec<Option<String>>>,
    #[serde(default)]
    pub filesize: Option<Vec<Option<Value>>>,
}

// ---- Clients --------------------------------------------------------------------------------

/// The provider base URLs (overridable in tests).
#[derive(Debug, Clone)]
pub struct DebridApiBases {
    pub torbox: String,
    pub real_debrid: String,
    pub premiumize: String,
}

impl Default for DebridApiBases {
    fn default() -> Self {
        Self {
            torbox: "https://api.torbox.app".into(),
            real_debrid: "https://api.real-debrid.com/rest/1.0".into(),
            premiumize: "https://www.premiumize.me".into(),
        }
    }
}

/// `TorboxApiClient`.
pub struct TorboxApiClient<'a> {
    pub http: &'a HttpClient,
    pub base: &'a str,
}

impl TorboxApiClient<'_> {
    pub async fn start_device_authorization(
        &self,
        app_name: &str,
    ) -> Result<DebridApiResponse<TorboxEnvelopeDto<TorboxDeviceAuthorizationDto>>, NetError> {
        let url = format!(
            "{}/v1/api/user/auth/device/start?{}",
            self.base,
            query_string(&[("app", Some(app_name))])
        );
        send(self.http, "GET", &url, headers_with(Vec::new(), None), "").await
    }

    pub async fn redeem_device_authorization(
        &self,
        device_code: &str,
    ) -> Result<DebridApiResponse<TorboxEnvelopeDto<TorboxDeviceTokenDto>>, NetError> {
        let url = format!("{}/v1/api/user/auth/device/token", self.base);
        let body = serde_json::to_string(&TorboxDeviceTokenRequestDto { device_code }).unwrap_or_default();
        send(
            self.http,
            "POST",
            &url,
            headers_with(Vec::new(), Some("application/json")),
            &body,
        )
        .await
    }

    /// `validateApiKey`: `GET /v1/api/user/me` answers 2xx.
    pub async fn validate_api_key(&self, api_key: &str) -> Result<bool, NetError> {
        let url = format!("{}/v1/api/user/me", self.base);
        let raw = self
            .http
            .request_raw(
                "GET",
                &url,
                &auth_headers(api_key.trim()),
                "",
                DEFAULT_RAW_RESPONSE_MAX_BYTES,
            )
            .await?;
        Ok((200..=299).contains(&raw.status))
    }

    pub async fn check_cached(
        &self,
        api_key: &str,
        hashes: &[String],
    ) -> Result<
        DebridApiResponse<TorboxEnvelopeDto<std::collections::BTreeMap<String, TorboxCachedItemDto>>>,
        NetError,
    > {
        let mut normalized: Vec<String> = Vec::new();
        for hash in hashes.iter().map(|hash| hash.trim().to_lowercase()) {
            if !hash.is_empty() && !normalized.contains(&hash) {
                normalized.push(hash);
            }
        }
        if normalized.is_empty() {
            return Ok(DebridApiResponse {
                status: 200,
                body: Some(TorboxEnvelopeDto {
                    success: Some(true),
                    data: Some(Default::default()),
                    error: None,
                    detail: None,
                }),
                raw_body: String::new(),
            });
        }
        let body =
            serde_json::to_string(&TorboxCheckCachedRequestDto { hashes: &normalized }).unwrap_or_default();
        let url = format!("{}/v1/api/torrents/checkcached?format=object", self.base);
        send(
            self.http,
            "POST",
            &url,
            headers_with(auth_headers(api_key), Some("application/json")),
            &body,
        )
        .await
    }

    pub async fn create_torrent(
        &self,
        api_key: &str,
        magnet: &str,
    ) -> Result<DebridApiResponse<TorboxEnvelopeDto<TorboxCreateTorrentDataDto>>, NetError> {
        let boundary = format!("NuvioDebrid{}", java_string_hash(magnet) as u32);
        let body = multipart_form_body(
            &boundary,
            &[
                ("magnet", magnet),
                ("add_only_if_cached", "true"),
                ("allow_zip", "false"),
            ],
        );
        let url = format!("{}/v1/api/torrents/createtorrent", self.base);
        let content_type = format!("multipart/form-data; boundary={boundary}");
        send(
            self.http,
            "POST",
            &url,
            headers_with(auth_headers(api_key), Some(&content_type)),
            &body,
        )
        .await
    }

    pub async fn get_torrent(
        &self,
        api_key: &str,
        id: i64,
    ) -> Result<DebridApiResponse<TorboxEnvelopeDto<TorboxTorrentDataDto>>, NetError> {
        let id = id.to_string();
        let url = format!(
            "{}/v1/api/torrents/mylist?{}",
            self.base,
            query_string(&[("id", Some(&id)), ("bypass_cache", Some("true"))])
        );
        send(
            self.http,
            "GET",
            &url,
            headers_with(auth_headers(api_key), None),
            "",
        )
        .await
    }

    pub async fn request_download_link(
        &self,
        api_key: &str,
        torrent_id: i64,
        file_id: Option<i64>,
    ) -> Result<DebridApiResponse<TorboxEnvelopeDto<String>>, NetError> {
        let torrent_id = torrent_id.to_string();
        let file_id = file_id.map(|id| id.to_string());
        let url = format!(
            "{}/v1/api/torrents/requestdl?{}",
            self.base,
            query_string(&[
                ("token", Some(api_key)),
                ("torrent_id", Some(&torrent_id)),
                ("file_id", file_id.as_deref()),
                ("zip_link", Some("false")),
                ("redirect", Some("false")),
                ("append_name", Some("false")),
            ])
        );
        send(
            self.http,
            "GET",
            &url,
            headers_with(auth_headers(api_key), None),
            "",
        )
        .await
    }
}

/// `RealDebridApiClient`.
pub struct RealDebridApiClient<'a> {
    pub http: &'a HttpClient,
    pub base: &'a str,
}

impl RealDebridApiClient<'_> {
    pub async fn validate_api_key(&self, api_key: &str) -> Result<bool, NetError> {
        let url = format!("{}/user", self.base);
        let raw = self
            .http
            .request_raw(
                "GET",
                &url,
                &auth_headers(api_key.trim()),
                "",
                DEFAULT_RAW_RESPONSE_MAX_BYTES,
            )
            .await?;
        Ok((200..=299).contains(&raw.status))
    }

    async fn form<T: DeserializeOwned>(
        &self,
        url: &str,
        api_key: &str,
        fields: &[(&str, &str)],
    ) -> Result<DebridApiResponse<T>, NetError> {
        send(
            self.http,
            "POST",
            url,
            headers_with(auth_headers(api_key), Some("application/x-www-form-urlencoded")),
            &form_body(fields),
        )
        .await
    }

    pub async fn add_magnet(
        &self,
        api_key: &str,
        magnet: &str,
    ) -> Result<DebridApiResponse<RealDebridAddTorrentDto>, NetError> {
        self.form(
            &format!("{}/torrents/addMagnet", self.base),
            api_key,
            &[("magnet", magnet)],
        )
        .await
    }

    pub async fn get_torrent_info(
        &self,
        api_key: &str,
        id: &str,
    ) -> Result<DebridApiResponse<RealDebridTorrentInfoDto>, NetError> {
        let url = format!("{}/torrents/info/{}", self.base, encode_path_segment(id));
        send(
            self.http,
            "GET",
            &url,
            headers_with(auth_headers(api_key), None),
            "",
        )
        .await
    }

    pub async fn select_files(
        &self,
        api_key: &str,
        id: &str,
        files: &str,
    ) -> Result<DebridApiResponse<Value>, NetError> {
        let url = format!("{}/torrents/selectFiles/{}", self.base, encode_path_segment(id));
        let mut response: DebridApiResponse<Value> = self.form(&url, api_key, &[("files", files)]).await?;
        // `DebridApiResponse<Unit>`: the body is never decoded.
        response.body = None;
        Ok(response)
    }

    pub async fn unrestrict_link(
        &self,
        api_key: &str,
        link: &str,
    ) -> Result<DebridApiResponse<RealDebridUnrestrictLinkDto>, NetError> {
        self.form(
            &format!("{}/unrestrict/link", self.base),
            api_key,
            &[("link", link)],
        )
        .await
    }

    pub async fn delete_torrent(
        &self,
        api_key: &str,
        id: &str,
    ) -> Result<DebridApiResponse<Value>, NetError> {
        let url = format!("{}/torrents/delete/{}", self.base, encode_path_segment(id));
        let mut response: DebridApiResponse<Value> = send(
            self.http,
            "DELETE",
            &url,
            headers_with(auth_headers(api_key), None),
            "",
        )
        .await?;
        response.body = None;
        Ok(response)
    }
}

/// `PremiumizeApiClient`.
pub struct PremiumizeApiClient<'a> {
    pub http: &'a HttpClient,
    pub base: &'a str,
}

impl PremiumizeApiClient<'_> {
    /// `validateApiKey`: account info answers 2xx with `status = success`.
    pub async fn validate_api_key(&self, api_key: &str) -> Result<bool, NetError> {
        let response = self.account_info(api_key.trim()).await?;
        Ok(response.is_successful()
            && response
                .body
                .and_then(|body| body.status)
                .is_some_and(|status| status.eq_ignore_ascii_case("success")))
    }

    async fn form_without_auth<T: DeserializeOwned>(
        &self,
        url: &str,
        fields: &[(&str, &str)],
    ) -> Result<DebridApiResponse<T>, NetError> {
        send(
            self.http,
            "POST",
            url,
            headers_with(Vec::new(), Some("application/x-www-form-urlencoded")),
            &form_body(fields),
        )
        .await
    }

    async fn form<T: DeserializeOwned>(
        &self,
        url: &str,
        api_key: &str,
        fields: &[(&str, &str)],
    ) -> Result<DebridApiResponse<T>, NetError> {
        send(
            self.http,
            "POST",
            url,
            headers_with(auth_headers(api_key), Some("application/x-www-form-urlencoded")),
            &form_body(fields),
        )
        .await
    }

    pub async fn start_device_authorization(
        &self,
        client_id: &str,
    ) -> Result<DebridApiResponse<PremiumizeDeviceAuthorizationDto>, NetError> {
        self.form_without_auth(
            &format!("{}/token", self.base),
            &[("response_type", "device_code"), ("client_id", client_id)],
        )
        .await
    }

    pub async fn redeem_device_authorization(
        &self,
        client_id: &str,
        device_code: &str,
    ) -> Result<DebridApiResponse<PremiumizeDeviceTokenDto>, NetError> {
        self.form_without_auth(
            &format!("{}/token", self.base),
            &[
                ("grant_type", "device_code"),
                ("code", device_code),
                ("client_id", client_id),
            ],
        )
        .await
    }

    pub async fn account_info(
        &self,
        api_key: &str,
    ) -> Result<DebridApiResponse<PremiumizeAccountInfoDto>, NetError> {
        let url = format!("{}/api/account/info", self.base);
        send(
            self.http,
            "GET",
            &url,
            headers_with(auth_headers(api_key), None),
            "",
        )
        .await
    }

    pub async fn direct_download(
        &self,
        api_key: &str,
        source: &str,
    ) -> Result<DebridApiResponse<PremiumizeDirectDownloadDto>, NetError> {
        self.form(
            &format!("{}/api/transfer/directdl", self.base),
            api_key,
            &[("src", source)],
        )
        .await
    }

    pub async fn check_cache(
        &self,
        api_key: &str,
        items: &[String],
    ) -> Result<DebridApiResponse<PremiumizeCacheCheckDto>, NetError> {
        let normalized: Vec<&str> = items
            .iter()
            .map(|item| item.trim())
            .filter(|item| !item.is_empty())
            .collect();
        if normalized.is_empty() {
            return Ok(DebridApiResponse {
                status: 200,
                body: Some(PremiumizeCacheCheckDto {
                    status: Some("success".into()),
                    response: Some(Vec::new()),
                    ..PremiumizeCacheCheckDto::default()
                }),
                raw_body: String::new(),
            });
        }
        let fields: Vec<(&str, &str)> = normalized.into_iter().map(|item| ("items[]", item)).collect();
        self.form(&format!("{}/api/cache/check", self.base), api_key, &fields)
            .await
    }
}

/// `String.hashCode()` of the JVM (UTF-16 code units), for the multipart boundary.
fn java_string_hash(value: &str) -> i32 {
    value
        .encode_utf16()
        .fold(0i32, |hash, unit| hash.wrapping_mul(31).wrapping_add(unit as i32))
}

/// `multipartFormBody`.
fn multipart_form_body(boundary: &str, fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (name, value) in fields {
        out.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    out.push_str(&format!("--{boundary}--\r\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_matches_upstream() {
        assert_eq!(encode_path_segment("a b/c~"), "a%20b%2Fc~");
        assert_eq!(encode_form_value("a b&é"), "a+b%26%C3%A9");
        assert_eq!(
            query_string(&[("app", Some("Nuvio")), ("x", None), ("k", Some("v w"))]),
            "app=Nuvio&k=v%20w"
        );
    }

    #[test]
    fn java_hash_matches_jvm() {
        assert_eq!(java_string_hash("hello"), 99_162_322);
        assert_eq!(java_string_hash(""), 0);
    }

    #[test]
    fn multipart_body_layout() {
        assert_eq!(
            multipart_form_body("B", &[("a", "1")]),
            "--B\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\n1\r\n--B--\r\n"
        );
    }

    #[test]
    fn real_debrid_first_link_needs_downloaded_status() {
        let info: RealDebridTorrentInfoDto =
            serde_json::from_str(r#"{"status":"downloaded","links":[" ","https://x"]}"#).unwrap();
        assert_eq!(info.first_download_link().as_deref(), Some("https://x"));
        let info: RealDebridTorrentInfoDto =
            serde_json::from_str(r#"{"status":"queued","links":["https://x"]}"#).unwrap();
        assert!(info.first_download_link().is_none());
    }
}

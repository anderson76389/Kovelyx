//! Port of the sign-in and validation side of `DebridProviderApis.kt` (`DebridProviderApi`,
//! `DebridDeviceAuthorization`, `DebridDeviceAuthorizationTokenResult`,
//! `premiumizeDeviceAuthorizationFromResponse`, `torboxDeviceAuthorizationTokenResult`,
//! `premiumizeDeviceAuthorizationTokenResult`) and `DebridCredentialValidator`.

use nuvio_net::{HttpClient, NetError};
use serde::{Deserialize, Serialize};

use super::api::{
    DebridApiBases, DebridApiResponse, PremiumizeApiClient, PremiumizeDeviceAuthorizationDto,
    PremiumizeDeviceTokenDto, RealDebridApiClient, TorboxApiClient, TorboxDeviceTokenDto, TorboxEnvelopeDto,
};
use super::models::{PREMIUMIZE_ID, REALDEBRID_ID, TORBOX_ID};
use super::settings::provider_by_id;

/// `PremiumizeConfig.CLIENT_ID`: a build-time value (`PREMIUMIZE_CLIENT_ID`), empty when unset.
pub const PREMIUMIZE_CLIENT_ID: &str = match option_env!("PREMIUMIZE_CLIENT_ID") {
    Some(value) => value,
    None => "",
};

/// The message `premiumizeClientIdOrThrow` fails with; the settings screen shows the missing
/// configuration text when a start error contains `PREMIUMIZE_CLIENT_ID`.
pub const PREMIUMIZE_MISSING_CLIENT_ID: &str = "Premiumize sign-in is missing PREMIUMIZE_CLIENT_ID.";

/// `DebridDeviceAuthorization` (persisted as the pending sign-in, `encodeDefaults = true`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DebridDeviceAuthorization {
    pub provider_id: String,
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub friendly_verification_url: String,
    pub interval_seconds: i32,
    pub expires_at: Option<String>,
}

/// `DebridDeviceAuthorizationTokenResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebridDeviceAuthorizationTokenResult {
    Authorized(String),
    Pending,
    Expired,
    Unsupported,
    Failed(Option<String>),
}

/// Why a device sign-in could not start (`startDeviceAuthorization` threw).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebridDeviceStartError {
    Message(String),
}

impl std::fmt::Display for DebridDeviceStartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(message) => f.write_str(message),
        }
    }
}

impl From<NetError> for DebridDeviceStartError {
    fn from(error: NetError) -> Self {
        Self::Message(error.to_string())
    }
}

fn non_blank(value: Option<&String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty()).cloned()
}

/// `TorboxDebridProviderApi.startDeviceAuthorization`.
fn torbox_device_authorization(
    response: DebridApiResponse<TorboxEnvelopeDto<super::api::TorboxDeviceAuthorizationDto>>,
) -> Option<DebridDeviceAuthorization> {
    let ok = response.is_successful();
    let envelope = response
        .body
        .filter(|envelope| ok && envelope.success != Some(false))?;
    let data = envelope.data?;
    let device_code = non_blank(data.device_code.as_ref())?;
    let user_code = non_blank(data.code.as_ref())?;
    let verification_url = non_blank(data.verification_url.as_ref())?;
    Some(DebridDeviceAuthorization {
        provider_id: TORBOX_ID.into(),
        device_code,
        user_code,
        friendly_verification_url: non_blank(data.friendly_verification_url.as_ref())
            .unwrap_or_else(|| verification_url.clone()),
        verification_url,
        interval_seconds: data.interval.map(|interval| interval.max(1)).unwrap_or(5),
        expires_at: non_blank(data.expires_at.as_ref()),
    })
}

/// `premiumizeDeviceAuthorizationFromResponse`.
pub fn premiumize_device_authorization_from_response(
    response: DebridApiResponse<PremiumizeDeviceAuthorizationDto>,
    provider_id: &str,
) -> Option<DebridDeviceAuthorization> {
    let ok = response.is_successful();
    let data = response.body.filter(|_| ok)?;
    let device_code = non_blank(data.device_code.as_ref())?;
    let user_code = non_blank(data.user_code.as_ref())?;
    let verification_url = non_blank(data.verification_uri.as_ref())?;
    Some(DebridDeviceAuthorization {
        provider_id: provider_id.into(),
        device_code,
        user_code,
        friendly_verification_url: non_blank(data.verification_uri_complete.as_ref())
            .unwrap_or_else(|| verification_url.clone()),
        verification_url,
        interval_seconds: data.interval.map(|interval| interval.max(1)).unwrap_or(5),
        expires_at: data
            .expires_in
            .filter(|seconds| *seconds > 0)
            .map(|seconds| format!("{seconds}s")),
    })
}

/// `torboxDeviceAuthorizationTokenResult`.
pub fn torbox_device_authorization_token_result(
    response: DebridApiResponse<TorboxEnvelopeDto<TorboxDeviceTokenDto>>,
) -> DebridDeviceAuthorizationTokenResult {
    let ok = response.is_successful();
    let envelope = response.body.as_ref();
    if let Some(token) = envelope
        .filter(|envelope| ok && envelope.success != Some(false))
        .and_then(|envelope| envelope.data.as_ref())
        .and_then(|data| non_blank(data.access_token.as_ref()))
    {
        return DebridDeviceAuthorizationTokenResult::Authorized(token);
    }
    let message = [
        envelope.and_then(|envelope| envelope.error.clone()),
        envelope.and_then(|envelope| envelope.detail.clone()),
        Some(response.raw_body.clone()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase();
    if [
        "pending",
        "not authorized",
        "not been used",
        "not used yet",
        "scan the code",
    ]
    .iter()
    .any(|needle| message.contains(needle))
    {
        DebridDeviceAuthorizationTokenResult::Pending
    } else if message.contains("expired") {
        DebridDeviceAuthorizationTokenResult::Expired
    } else if matches!(response.status, 404 | 409 | 425) {
        DebridDeviceAuthorizationTokenResult::Pending
    } else if response.status == 410 {
        DebridDeviceAuthorizationTokenResult::Expired
    } else {
        DebridDeviceAuthorizationTokenResult::Failed(
            envelope.and_then(|envelope| envelope.detail.clone().or_else(|| envelope.error.clone())),
        )
    }
}

/// `premiumizeDeviceAuthorizationTokenResult`.
pub fn premiumize_device_authorization_token_result(
    response: DebridApiResponse<PremiumizeDeviceTokenDto>,
) -> DebridDeviceAuthorizationTokenResult {
    let body = response.body.as_ref();
    if response.is_successful()
        && let Some(token) = body.and_then(|body| non_blank(body.access_token.as_ref()))
    {
        return DebridDeviceAuthorizationTokenResult::Authorized(token);
    }
    let error = body.and_then(|body| body.error.clone());
    match error.as_deref().map(str::to_lowercase).as_deref() {
        Some("authorization_pending" | "slow_down") => DebridDeviceAuthorizationTokenResult::Pending,
        Some("invalid_grant" | "expired_token") => DebridDeviceAuthorizationTokenResult::Expired,
        Some("access_denied") => {
            DebridDeviceAuthorizationTokenResult::Failed(body.and_then(|body| body.error_description.clone()))
        }
        _ => {
            if response.status == 400 && error.as_deref().is_none_or(|error| error.trim().is_empty()) {
                DebridDeviceAuthorizationTokenResult::Pending
            } else {
                DebridDeviceAuthorizationTokenResult::Failed(
                    body.and_then(|body| body.error_description.clone().or_else(|| body.error.clone()))
                        .or_else(|| Some(response.raw_body.clone())),
                )
            }
        }
    }
}

/// `DebridProviderApis`: the provider calls behind sign-in and validation.
pub struct DebridProviderApis {
    http: HttpClient,
    bases: DebridApiBases,
    premiumize_client_id: String,
}

impl DebridProviderApis {
    pub fn new(http: HttpClient, bases: DebridApiBases) -> Self {
        Self {
            http,
            bases,
            premiumize_client_id: PREMIUMIZE_CLIENT_ID.to_string(),
        }
    }

    pub fn with_premiumize_client_id(mut self, client_id: &str) -> Self {
        self.premiumize_client_id = client_id.to_string();
        self
    }

    pub fn http(&self) -> &HttpClient {
        &self.http
    }

    pub fn bases(&self) -> &DebridApiBases {
        &self.bases
    }

    fn torbox(&self) -> TorboxApiClient<'_> {
        TorboxApiClient {
            http: &self.http,
            base: &self.bases.torbox,
        }
    }

    fn premiumize(&self) -> PremiumizeApiClient<'_> {
        PremiumizeApiClient {
            http: &self.http,
            base: &self.bases.premiumize,
        }
    }

    fn real_debrid(&self) -> RealDebridApiClient<'_> {
        RealDebridApiClient {
            http: &self.http,
            base: &self.bases.real_debrid,
        }
    }

    fn premiumize_client_id_or_err(&self) -> Result<String, DebridDeviceStartError> {
        let id = self.premiumize_client_id.trim();
        if id.is_empty() {
            Err(DebridDeviceStartError::Message(
                PREMIUMIZE_MISSING_CLIENT_ID.into(),
            ))
        } else {
            Ok(id.to_string())
        }
    }

    /// `DebridCredentialValidator.validateProvider`.
    pub async fn validate_provider(&self, provider_id: &str, api_key: &str) -> bool {
        let normalized = api_key.trim();
        if normalized.is_empty() {
            return false;
        }
        let Some(provider) = provider_by_id(provider_id) else {
            return false;
        };
        let result = match provider.id {
            TORBOX_ID => self.torbox().validate_api_key(normalized).await,
            PREMIUMIZE_ID => self.premiumize().validate_api_key(normalized).await,
            REALDEBRID_ID => self.real_debrid().validate_api_key(normalized).await,
            _ => return false,
        };
        result.unwrap_or(false)
    }

    /// `startDeviceAuthorization(appName)`: `Ok(None)` when the provider has no device sign-in
    /// or its answer was unusable, `Err` when the call threw.
    pub async fn start_device_authorization(
        &self,
        provider_id: &str,
        app_name: &str,
    ) -> Result<Option<DebridDeviceAuthorization>, DebridDeviceStartError> {
        match provider_by_id(provider_id).map(|provider| provider.id) {
            Some(TORBOX_ID) => Ok(torbox_device_authorization(
                self.torbox().start_device_authorization(app_name).await?,
            )),
            Some(PREMIUMIZE_ID) => {
                let client_id = self.premiumize_client_id_or_err()?;
                let response = self.premiumize().start_device_authorization(&client_id).await?;
                Ok(premiumize_device_authorization_from_response(
                    response,
                    PREMIUMIZE_ID,
                ))
            }
            _ => Ok(None),
        }
    }

    /// `redeemDeviceAuthorization(deviceCode)`; `Err` when the call threw.
    pub async fn redeem_device_authorization(
        &self,
        provider_id: &str,
        device_code: &str,
    ) -> Result<DebridDeviceAuthorizationTokenResult, DebridDeviceStartError> {
        match provider_by_id(provider_id).map(|provider| provider.id) {
            Some(TORBOX_ID) => {
                let normalized = device_code.trim();
                if normalized.is_empty() {
                    return Ok(DebridDeviceAuthorizationTokenResult::Failed(None));
                }
                Ok(torbox_device_authorization_token_result(
                    self.torbox().redeem_device_authorization(normalized).await?,
                ))
            }
            Some(PREMIUMIZE_ID) => {
                let client_id = self.premiumize_client_id_or_err()?;
                let normalized = device_code.trim();
                if normalized.is_empty() {
                    return Ok(DebridDeviceAuthorizationTokenResult::Failed(None));
                }
                Ok(premiumize_device_authorization_token_result(
                    self.premiumize()
                        .redeem_device_authorization(&client_id, normalized)
                        .await?,
                ))
            }
            _ => Ok(DebridDeviceAuthorizationTokenResult::Unsupported),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response<T: serde::de::DeserializeOwned>(status: u16, raw: &str) -> DebridApiResponse<T> {
        DebridApiResponse {
            status,
            body: serde_json::from_str(raw).ok(),
            raw_body: raw.into(),
        }
    }

    #[test]
    fn torbox_token_results() {
        assert_eq!(
            torbox_device_authorization_token_result(response(
                200,
                r#"{"success":true,"data":{"access_token":"t"}}"#
            )),
            DebridDeviceAuthorizationTokenResult::Authorized("t".into())
        );
        assert_eq!(
            torbox_device_authorization_token_result(response(
                400,
                r#"{"success":false,"error":"The device code has not been used yet"}"#
            )),
            DebridDeviceAuthorizationTokenResult::Pending
        );
        assert_eq!(
            torbox_device_authorization_token_result(response(
                400,
                r#"{"success":false,"detail":"Code expired"}"#
            )),
            DebridDeviceAuthorizationTokenResult::Expired
        );
        assert_eq!(
            torbox_device_authorization_token_result(response(425, "")),
            DebridDeviceAuthorizationTokenResult::Pending
        );
        assert_eq!(
            torbox_device_authorization_token_result(response(
                500,
                r#"{"success":false,"error":"E","detail":"D"}"#
            )),
            DebridDeviceAuthorizationTokenResult::Failed(Some("D".into()))
        );
    }

    #[test]
    fn premiumize_token_results() {
        assert_eq!(
            premiumize_device_authorization_token_result(response(200, r#"{"access_token":"k"}"#)),
            DebridDeviceAuthorizationTokenResult::Authorized("k".into())
        );
        assert_eq!(
            premiumize_device_authorization_token_result(response(400, r#"{"error":"slow_down"}"#)),
            DebridDeviceAuthorizationTokenResult::Pending
        );
        assert_eq!(
            premiumize_device_authorization_token_result(response(400, r#"{"error":"expired_token"}"#)),
            DebridDeviceAuthorizationTokenResult::Expired
        );
        assert_eq!(
            premiumize_device_authorization_token_result(response(400, "{}")),
            DebridDeviceAuthorizationTokenResult::Pending
        );
        assert_eq!(
            premiumize_device_authorization_token_result(response(
                400,
                r#"{"error":"access_denied","error_description":"no"}"#
            )),
            DebridDeviceAuthorizationTokenResult::Failed(Some("no".into()))
        );
    }

    #[test]
    fn premiumize_authorization_from_response() {
        let session = premiumize_device_authorization_from_response(
            response(
                200,
                r#"{"device_code":"d","user_code":"U","verification_uri":"https://v","expires_in":600,"interval":0}"#,
            ),
            PREMIUMIZE_ID,
        )
        .unwrap();
        assert_eq!(session.friendly_verification_url, "https://v");
        assert_eq!(session.interval_seconds, 1);
        assert_eq!(session.expires_at.as_deref(), Some("600s"));
        assert_eq!(
            serde_json::to_string(&session).unwrap(),
            r#"{"providerId":"premiumize","deviceCode":"d","userCode":"U","verificationUrl":"https://v","friendlyVerificationUrl":"https://v","intervalSeconds":1,"expiresAt":"600s"}"#
        );
    }
}

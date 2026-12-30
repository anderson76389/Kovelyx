//! Silo sign-in for `SiloSignInFlow.kt`: the flow's steps run in the UI, while the server's
//! device code, the token pair and profile tokens stay in this shell.

use std::sync::Mutex;

use nuvio_engines::servers::silo_account::{
    SiloAccountClient, SiloCode, SiloCodeEnd, SiloCodeStatus, SiloError, SiloProfile, SiloServer,
    SiloSignInProblem, SiloTokens,
};
use nuvio_engines::servers::{SILO_ID, ServerConnection, ServerConnectionView, ServerFailure};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::auth::ActiveApi;
use crate::servers::{api_http, commit_connection, device_id};

/// `PendingSiloCode.KEY`.
const KEY_PENDING_CODE: &str = "silo.pending_sign_in";

#[derive(Default)]
pub struct SiloSignInSession {
    inner: Mutex<SessionState>,
}

#[derive(Default)]
struct SessionState {
    server: Option<SiloServer>,
    code: Option<SiloCode>,
    tokens: Option<SiloTokens>,
    profiles: Vec<SiloProfile>,
}

fn session(shell: &SiloSignInSession) -> std::sync::MutexGuard<'_, SessionState> {
    shell
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn client(app: &AppHandle, api: &ActiveApi) -> SiloAccountClient {
    let version = app.package_info().version.to_string();
    SiloAccountClient::new(api_http(), device_id(api), &version)
}

/// A failed step: the failure and, when Silo gave one, the reason (`withError`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloFailure {
    pub failure: ServerFailure,
    pub problem: Option<SiloSignInProblem>,
}

impl From<SiloError> for SiloFailure {
    fn from(error: SiloError) -> Self {
        Self {
            problem: error.sign_in_problem(),
            failure: error.failure,
        }
    }
}

impl From<ServerFailure> for SiloFailure {
    fn from(failure: ServerFailure) -> Self {
        Self {
            failure,
            problem: None,
        }
    }
}

/// What the UI sees of a code; the device code stays here.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloCodeView {
    pub user_code: String,
    pub shown_code: String,
    pub link: String,
    pub link_with_code: String,
    pub expires_at_ms: i64,
    pub poll_every_ms: i64,
}

impl From<&SiloCode> for SiloCodeView {
    fn from(code: &SiloCode) -> Self {
        Self {
            user_code: code.user_code.clone(),
            shown_code: code.shown_code(),
            link: code.link.clone(),
            link_with_code: code.link_with_code.clone(),
            expires_at_ms: code.expires_at_ms,
            poll_every_ms: code.poll_every_ms,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingCode {
    address: String,
    code: SiloCode,
}

fn save_pending(api: &ActiveApi, address: &str, code: &SiloCode) {
    let pending = PendingCode {
        address: address.to_string(),
        code: code.clone(),
    };
    if let Ok(raw) = serde_json::to_string(&pending) {
        let _ = api.set_setting(KEY_PENDING_CODE, &raw);
    }
}

fn clear_pending(api: &ActiveApi) {
    let _ = api.set_setting(KEY_PENDING_CODE, "");
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloPending {
    pub address: String,
    pub expires_at_ms: i64,
}

/// `PendingSiloCode.load`: a code still waiting for approval when the app was closed.
#[tauri::command]
pub async fn servers_silo_pending(api: ActiveApi) -> Option<SiloPending> {
    let pending: PendingCode = api
        .get_setting(KEY_PENDING_CODE)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())?;
    Some(SiloPending {
        address: pending.address,
        expires_at_ms: pending.code.expires_at_ms,
    })
}

/// `PendingSiloCode.clear`.
#[tauri::command]
pub fn servers_silo_clear_pending(api: ActiveApi) {
    clear_pending(&api);
}

/// `findServer`; a fresh sign-in starts here.
#[tauri::command]
pub async fn servers_silo_find(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
    address: String,
) -> Result<SiloServer, SiloFailure> {
    let server = client(&app, &api).find_server(&address).await?;
    let mut state = session(&shell);
    *state = SessionState::default();
    state.server = Some(server.clone());
    Ok(server)
}

/// The saved code once its server was found again (`start`, second half).
#[tauri::command]
pub fn servers_silo_resume_pending(
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
) -> Option<SiloCodeView> {
    let pending: PendingCode = api
        .get_setting(KEY_PENDING_CODE)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())?;
    let view = SiloCodeView::from(&pending.code);
    session(&shell).code = Some(pending.code);
    Some(view)
}

/// `startCode` (+ `PendingSiloCode.save`). A code still waiting is withdrawn first.
#[tauri::command]
pub async fn servers_silo_start_code(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
) -> Result<SiloCodeView, SiloFailure> {
    let (server, previous) = {
        let mut state = session(&shell);
        (
            state.server.clone().ok_or(ServerFailure::Failed)?,
            state.code.take(),
        )
    };
    let client = client(&app, &api);
    if let Some(previous) = previous {
        client.cancel_code(&server, &previous).await;
    }
    let code = client.start_code(&server).await?;
    save_pending(&api, &server.address, &code);
    let view = SiloCodeView::from(&code);
    session(&shell).code = Some(code);
    Ok(view)
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SiloPoll {
    #[serde(rename_all = "camelCase")]
    Waiting {
        opened: bool,
        expires_at_ms: i64,
        poll_after_ms: i64,
    },
    Approved,
    Ended {
        reason: SiloCodeEnd,
    },
}

/// `pollCode`. An approved code keeps its tokens here.
#[tauri::command]
pub async fn servers_silo_poll_code(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
) -> Result<SiloPoll, SiloFailure> {
    let (server, code) = {
        let state = session(&shell);
        (
            state.server.clone().ok_or(ServerFailure::Failed)?,
            state.code.clone().ok_or(ServerFailure::Failed)?,
        )
    };
    Ok(match client(&app, &api).poll_code(&server, &code).await? {
        SiloCodeStatus::Waiting {
            opened,
            expires_at_ms,
            poll_after_ms,
        } => SiloPoll::Waiting {
            opened,
            expires_at_ms,
            poll_after_ms,
        },
        SiloCodeStatus::Approved(tokens) => {
            clear_pending(&api);
            let mut state = session(&shell);
            state.code = None;
            state.tokens = Some(tokens);
            SiloPoll::Approved
        }
        SiloCodeStatus::Ended(reason) => {
            clear_pending(&api);
            session(&shell).code = None;
            SiloPoll::Ended { reason }
        }
    })
}

/// `cancelCode` for the code in hand (`withdrawCode`, or a code that ran out unseen).
#[tauri::command]
pub async fn servers_silo_cancel_code(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
) -> Result<(), ()> {
    let (server, code) = {
        let mut state = session(&shell);
        (state.server.clone(), state.code.take())
    };
    clear_pending(&api);
    if let (Some(server), Some(code)) = (server, code) {
        client(&app, &api).cancel_code(&server, &code).await;
    }
    Ok(())
}

/// `passwordSignIn`.
#[tauri::command]
pub async fn servers_silo_password(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
    username: String,
    password: String,
) -> Result<(), SiloFailure> {
    let server = session(&shell).server.clone().ok_or(ServerFailure::Failed)?;
    let tokens = client(&app, &api)
        .password_sign_in(&server, &username, &password)
        .await?;
    session(&shell).tokens = Some(tokens);
    Ok(())
}

/// `signedIn`: `checkUsable` and the profiles. A failure ends the sign-in on the server.
#[tauri::command]
pub async fn servers_silo_profiles(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
) -> Result<Vec<SiloProfile>, SiloFailure> {
    let (server, tokens) = {
        let state = session(&shell);
        (
            state.server.clone().ok_or(ServerFailure::Failed)?,
            state.tokens.clone().ok_or(ServerFailure::Failed)?,
        )
    };
    let client = client(&app, &api);
    let result = async {
        client.check_usable(&server, &tokens).await?;
        client.profiles(&server, &tokens).await
    }
    .await;
    match result {
        Ok(profiles) if !profiles.is_empty() => {
            session(&shell).profiles = profiles.clone();
            Ok(profiles)
        }
        Ok(_) => {
            abandon(&client, &shell).await;
            Err(ServerFailure::Failed.into())
        }
        Err(error) => {
            abandon(&client, &shell).await;
            Err(error.into())
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiloFinishInput {
    pub profile_id: String,
    pub pin: Option<String>,
}

#[derive(Debug)]
pub enum SiloFinishError {
    Cancelled,
    Failure(SiloFailure),
}

impl serde::Serialize for SiloFinishError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        match self {
            Self::Cancelled => serializer.serialize_str(crate::servers::CANCELLED_CODE),
            Self::Failure(failure) => failure.serialize(serializer),
        }
    }
}

impl From<SiloFailure> for SiloFinishError {
    fn from(failure: SiloFailure) -> Self {
        Self::Failure(failure)
    }
}

impl From<ServerFailure> for SiloFinishError {
    fn from(failure: ServerFailure) -> Self {
        Self::Failure(failure.into())
    }
}

impl From<SiloError> for SiloFinishError {
    fn from(error: SiloError) -> Self {
        Self::Failure(error.into())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SiloFinish {
    WrongPin,
    Connected { connection: ServerConnectionView },
}

/// `submitPin` (when a PIN is given) then `finish`:
/// `ServerRepository.connect(provider) { provider.signIn(...) }`.
#[tauri::command]
pub async fn servers_silo_finish(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
    input: SiloFinishInput,
) -> Result<SiloFinish, SiloFinishError> {
    let (started_generation, profile_id) = crate::servers::server_scope(&api);
    let (server, tokens, profile, profile_count) = {
        let state = session(&shell);
        let profile = state
            .profiles
            .iter()
            .find(|p| p.id == input.profile_id)
            .cloned()
            .ok_or(ServerFailure::Failed)?;
        (
            state.server.clone().ok_or(ServerFailure::Failed)?,
            state.tokens.clone().ok_or(ServerFailure::Failed)?,
            profile,
            state.profiles.len(),
        )
    };
    let client = client(&app, &api);
    let profile_token = match input.pin.as_deref() {
        Some(pin) => match client.verify_pin(&server, &tokens, &profile, pin.trim()).await? {
            Some(token) => Some(token),
            None => return Ok(SiloFinish::WrongPin),
        },
        None => None,
    };
    let sign_in = client.sign_in(&server, &tokens, &profile, profile_token, profile_count);

    let token = sign_in.token;
    let mut connection = ServerConnection {
        id: String::new(),
        provider_id: SILO_ID.to_string(),
        name: sign_in.server_name,
        address: sign_in.address,
        remote_server_id: sign_in.server_id,
        remote_user_id: sign_in.user_id,
        user_name: sign_in.user_name,
        credential_ref: String::new(),
        libraries: Vec::new(),
        enabled: true,
        use_catalog_metadata: false,
        import_watch_state: false,
    };
    let libraries = match client.libraries(&connection.address, &token).await {
        Ok(libraries) => libraries,
        Err(error) => {
            abandon(&client, &shell).await;
            return Err(error.into());
        }
    };
    if crate::servers::server_scope_changed(&api, started_generation, profile_id) {
        return Err(SiloFinishError::Cancelled);
    }
    connection.libraries = libraries;
    let connection =
        commit_connection(&api, connection, &token).map_err(|_| SiloFailure::from(ServerFailure::Failed))?;
    *session(&shell) = SessionState::default();
    Ok(SiloFinish::Connected {
        connection: ServerConnectionView::from(&connection),
    })
}

/// `abandon`: ends a sign-in that was never saved.
async fn abandon(client: &SiloAccountClient, shell: &SiloSignInSession) {
    let (server, tokens) = {
        let mut state = session(shell);
        (state.server.clone(), state.tokens.take())
    };
    if let (Some(server), Some(tokens)) = (server, tokens) {
        client.abandon(&server, &tokens).await;
    }
}

/// `close` (withdraw = true: the user left) or `stop` (the sheet went away; a waiting code stays
/// saved). Both end an unsaved sign-in on the server.
#[tauri::command]
pub async fn servers_silo_close(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, SiloSignInSession>,
    withdraw: bool,
) -> Result<(), ()> {
    let client = client(&app, &api);
    if withdraw {
        let (server, code) = {
            let mut state = session(&shell);
            (state.server.clone(), state.code.take())
        };
        if let (Some(server), Some(code)) = (server, code) {
            clear_pending(&api);
            client.cancel_code(&server, &code).await;
        }
    }
    abandon(&client, &shell).await;
    *session(&shell) = SessionState::default();
    Ok(())
}

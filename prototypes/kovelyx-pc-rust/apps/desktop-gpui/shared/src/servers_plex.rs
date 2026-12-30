//! Plex sign-in for `PlexSignInFlow.kt`: the flow's steps run in the UI, while every token (the
//! plex.tv account, Plex Home users and per-server tokens) stays in this shell.

use std::sync::Mutex;

use nuvio_engines::servers::plex_account::{
    PlexAccount, PlexAccountClient, PlexClient, PlexHomeUser, PlexPin, PlexPinStatus, PlexReach, PlexServer,
};
use nuvio_engines::servers::{PLEX_ID, ServerConnection, ServerConnectionView, ServerFailure, ServerSession};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::auth::ActiveApi;
use crate::servers::{commit_connection, device_id, provider_for_connection};

/// `PendingPlexPin.KEY`.
const KEY_PENDING_PIN: &str = "plex.pending_sign_in";

#[derive(Default)]
pub struct PlexSignInSession {
    inner: Mutex<SessionState>,
}

#[derive(Default)]
struct SessionState {
    owner: Option<PlexAccount>,
    servers: Vec<PlexServer>,
    users: Vec<PlexHomeUser>,
}

fn session(shell: &PlexSignInSession) -> std::sync::MutexGuard<'_, SessionState> {
    shell
        .inner
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn account_client(app: &AppHandle, api: &ActiveApi) -> PlexAccountClient {
    let http = crate::servers::api_http();
    let version = app.package_info().version.to_string();
    PlexAccountClient::new(PlexClient::new(http, device_id(api), &version))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexPinView {
    pub pin: PlexPin,
    pub auth_page: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexServerView {
    pub machine_id: String,
    pub name: String,
    pub owned: bool,
    pub reach: PlexReach,
}

impl From<&PlexServer> for PlexServerView {
    fn from(server: &PlexServer) -> Self {
        Self {
            machine_id: server.machine_id.clone(),
            name: server.name.clone(),
            owned: server.owned,
            reach: server.reach,
        }
    }
}

/// `PendingPlexPin.load`: a browser sign-in that was still waiting when the app was closed.
#[tauri::command]
pub async fn servers_plex_pending(app: AppHandle, api: ActiveApi) -> Option<PlexPinView> {
    let pin: PlexPin = api
        .get_setting(KEY_PENDING_PIN)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())?;
    let pin = PlexPin { strong: true, ..pin };
    let auth_page = Some(account_client(&app, &api).auth_page(&pin));
    Some(PlexPinView { pin, auth_page })
}

/// `PendingPlexPin.clear`.
#[tauri::command]
pub async fn servers_plex_clear_pending(api: ActiveApi) {
    let _ = api.set_setting(KEY_PENDING_PIN, "");
}

/// `startPin` (+ `PendingPlexPin.save` for a browser code).
#[tauri::command]
pub async fn servers_plex_start_pin(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, PlexSignInSession>,
    strong: bool,
) -> Result<PlexPinView, ServerFailure> {
    *session(&shell) = SessionState::default();
    let client = account_client(&app, &api);
    let pin = client.start_pin(strong).await?;
    if strong && let Ok(raw) = serde_json::to_string(&pin) {
        let _ = api.set_setting(KEY_PENDING_PIN, &raw);
    }
    let auth_page = strong.then(|| client.auth_page(&pin));
    Ok(PlexPinView { pin, auth_page })
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PlexPinCheck {
    Waiting,
    Expired,
    Linked,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexLinked {
    pub account_name: String,
    pub servers: Vec<PlexServerView>,
}

/// `checkPin`. A linked code keeps the account token here; the UI only learns that it linked.
#[tauri::command]
pub async fn servers_plex_check_pin(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, PlexSignInSession>,
    pin: PlexPin,
) -> Result<PlexPinCheck, ServerFailure> {
    let client = account_client(&app, &api);
    Ok(match client.check_pin(&pin).await? {
        PlexPinStatus::Waiting => PlexPinCheck::Waiting,
        PlexPinStatus::Expired => PlexPinCheck::Expired,
        PlexPinStatus::Linked(token) => {
            let _ = api.set_setting(KEY_PENDING_PIN, "");
            session(&shell).owner = Some(PlexAccount {
                token,
                id: String::new(),
                uuid: String::new(),
                name: String::new(),
            });
            PlexPinCheck::Linked
        }
    })
}

/// `linked`, first half: the account and its servers, before they are reached.
#[tauri::command]
pub async fn servers_plex_account(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, PlexSignInSession>,
) -> Result<PlexLinked, ServerFailure> {
    let token = session(&shell)
        .owner
        .as_ref()
        .map(|owner| owner.token.clone())
        .ok_or(ServerFailure::Failed)?;
    let client = account_client(&app, &api);
    let owner = client.account(&token).await?;
    let servers = client.servers(&token).await?;
    let linked = PlexLinked {
        account_name: owner.name.clone(),
        servers: servers.iter().map(PlexServerView::from).collect(),
    };
    let mut state = session(&shell);
    state.owner = Some(owner);
    state.servers = servers;
    Ok(linked)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexReached {
    pub servers: Vec<PlexServerView>,
    pub users: Vec<PlexHomeUser>,
}

/// `linked`, second half: Home users and every server reached, ordered by reach, owned first,
/// then name.
#[tauri::command]
pub async fn servers_plex_reach(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, PlexSignInSession>,
) -> Result<PlexReached, ServerFailure> {
    let (owner, servers) = {
        let state = session(&shell);
        (
            state.owner.clone().ok_or(ServerFailure::Failed)?,
            state.servers.clone(),
        )
    };
    let client = account_client(&app, &api);
    let (users, reached) = tokio::join!(
        client.home_users(&owner),
        futures::future::join_all(servers.iter().map(|server| client.reach(server)))
    );
    let users = users?;
    let mut ordered = reached;
    ordered.sort_by(|a, b| {
        (a.reach, !a.owned, a.name.to_lowercase()).cmp(&(b.reach, !b.owned, b.name.to_lowercase()))
    });
    let result = PlexReached {
        servers: ordered.iter().map(PlexServerView::from).collect(),
        users: users.clone(),
    };
    let mut state = session(&shell);
    state.servers = ordered;
    state.users = users;
    Ok(result)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlexFinishInput {
    pub machine_id: String,
    pub user_uuid: Option<String>,
    pub pin: Option<String>,
}

#[derive(Debug)]
pub enum PlexFinishError {
    Cancelled,
    Failure(ServerFailure),
}

impl serde::Serialize for PlexFinishError {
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

impl From<ServerFailure> for PlexFinishError {
    fn from(failure: ServerFailure) -> Self {
        Self::Failure(failure)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum PlexFinish {
    WrongPin,
    Connected { connection: ServerConnectionView },
}

/// `finish`: switch to the Home user (PIN checked by plex.tv), then
/// `ServerRepository.connect(provider) { provider.signIn(serverForUser, switched) }`.
#[tauri::command]
pub async fn servers_plex_finish(
    app: AppHandle,
    api: ActiveApi,
    shell: tauri::State<'_, PlexSignInSession>,
    input: PlexFinishInput,
) -> Result<PlexFinish, PlexFinishError> {
    let (started_generation, profile_id) = crate::servers::server_scope(&api);
    let (owner, server, user) = {
        let state = session(&shell);
        let owner = state.owner.clone().ok_or(ServerFailure::Failed)?;
        let server = state
            .servers
            .iter()
            .find(|s| s.machine_id == input.machine_id)
            .cloned()
            .ok_or(ServerFailure::Failed)?;
        let user = input
            .user_uuid
            .as_ref()
            .and_then(|uuid| state.users.iter().find(|u| &u.uuid == uuid).cloned());
        (owner, server, user)
    };
    let client = account_client(&app, &api);
    let switched = match &user {
        None => owner.clone(),
        Some(user) => match client.switch_user(&owner, user, input.pin.as_deref()).await? {
            Some(account) => account,
            None => return Ok(PlexFinish::WrongPin),
        },
    };
    let server_for_user = client.server_for(&switched, &owner, &server).await?;
    let address = server_for_user
        .address
        .clone()
        .ok_or(ServerFailure::Unreachable)?;

    let token = server_for_user.access_token.clone();
    let mut connection = ServerConnection {
        id: String::new(),
        provider_id: PLEX_ID.to_string(),
        name: server_for_user.name.clone(),
        address,
        remote_server_id: server_for_user.machine_id.clone(),
        remote_user_id: switched.id.clone(),
        user_name: switched.name.clone(),
        credential_ref: String::new(),
        libraries: Vec::new(),
        enabled: true,
        use_catalog_metadata: false,
        import_watch_state: false,
    };
    let provider = provider_for_connection(&api, &connection).ok_or(ServerFailure::Unsupported)?;
    let fresh = provider
        .libraries(&ServerSession {
            connection: connection.clone(),
            token: token.clone(),
        })
        .await
        .map_err(|error| error.failure())?;
    if crate::servers::server_scope_changed(&api, started_generation, profile_id) {
        return Err(PlexFinishError::Cancelled);
    }
    connection.libraries = fresh;
    let connection = commit_connection(&api, connection, &token).map_err(|_| ServerFailure::Failed)?;
    *session(&shell) = SessionState::default();
    Ok(PlexFinish::Connected {
        connection: ServerConnectionView::from(&connection),
    })
}

/// `PlexSignInFlow.close`.
#[tauri::command]
pub fn servers_plex_close(shell: tauri::State<'_, PlexSignInSession>) {
    *session(&shell) = SessionState::default();
}

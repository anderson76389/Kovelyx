//! `ServerStreams.kt`: media-server stream sources, candidates and playback preparation.

use std::sync::Arc;

use crate::api::ApiState;
use crate::auth::ActiveApi;
use crate::servers::{call, connection, load_connections, provider_display_name, source_label};
use crate::servers_matcher::ServerMatcher;
use nuvio_core::streams::{StreamBehaviorHints, StreamItem, StreamServerItemRef, StreamServerTarget};
use nuvio_engines::debrid::DebridSettings;
use nuvio_engines::debrid::presentation::render_templates;
use nuvio_engines::servers::models::{
    ServerCandidate, ServerConnection, ServerError, ServerFailure, ServerItemRef, ServerMediaKind,
};
use nuvio_engines::servers::result_values::server_result_values;

pub(crate) struct ServerSource {
    pub addon_id: String,
    pub addon_name: String,
    pub preferred: bool,
}

fn content_kind(kind: &str) -> Option<ServerMediaKind> {
    ServerMediaKind::from_content_type(Some(kind))
}

pub(crate) fn server_sources(
    api: &Arc<ApiState>,
    kind: &str,
    video_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
) -> Vec<ServerSource> {
    if let Some(reference) = ServerItemRef::parse(Some(video_id)) {
        let Some(connection) = connection(api, &reference.connection_id) else {
            return Vec::new();
        };
        return vec![ServerSource {
            addon_id: format!("server:{}", connection.id),
            addon_name: source_label(api, &connection),
            preferred: true,
        }];
    }
    let matcher = ServerMatcher::shared();
    let Some(request) = matcher.request(api, kind, video_id, season, episode) else {
        return Vec::new();
    };
    load_connections(api)
        .into_iter()
        .filter(|connection| connection.enabled)
        .filter(|connection| matcher.supports(api, connection, request.kind))
        .map(|connection| ServerSource {
            addon_name: source_label(api, &connection),
            addon_id: format!("server:{}", connection.id),
            preferred: connection.use_catalog_metadata,
        })
        .collect()
}

/// With `templates`, the stream formatter's, they name and describe the result; either keeps the
/// usual text when its template renders nothing.
fn candidate_stream(
    service: &str,
    reference: &ServerItemRef,
    connection: &ServerConnection,
    label: &str,
    templates: Option<&DebridSettings>,
    candidate: ServerCandidate,
) -> StreamItem {
    let (name, description) = templates.map_or_else(Default::default, |settings| {
        render_templates(
            settings,
            &server_result_values(&candidate, service, &connection.name, label),
        )
    });
    StreamItem {
        name: Some(
            Some(name)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| candidate.title.clone()),
        ),
        title: Some(candidate.title),
        description: Some(description)
            .filter(|description| !description.trim().is_empty())
            .or(candidate.description),
        source_name: Some(label.to_string()),
        addon_name: label.to_string(),
        addon_id: format!("server:{}", reference.connection_id),
        behavior_hints: StreamBehaviorHints {
            filename: candidate.filename,
            video_size: candidate.size_bytes,
            ..StreamBehaviorHints::default()
        },
        server_target: Some(StreamServerTarget {
            item: StreamServerItemRef {
                connection_id: candidate.target.item.connection_id.clone(),
                item_id: candidate.target.item.item_id.clone(),
            },
            media_source_id: candidate.target.media_source_id,
        }),
        ..StreamItem::default()
    }
}

pub(crate) async fn candidates(
    api: &Arc<ApiState>,
    reference: &ServerItemRef,
) -> Result<Vec<StreamItem>, ServerError> {
    let connection =
        connection(api, &reference.connection_id).ok_or(ServerError::Failure(ServerFailure::NotFound))?;
    if !connection.enabled {
        return Err(ServerError::Failure(ServerFailure::Unreachable));
    }
    let label = source_label(api, &connection);
    let templates = Some(crate::debrid::load_settings(api)).filter(|settings| settings.format_server_results);
    let service = provider_display_name(api, &connection);
    let item_id = reference.item_id.clone();
    let candidates = call(api, &reference.connection_id, |provider, session| {
        let item_id = item_id.clone();
        async move { provider.candidates(&session, &item_id).await }
    })
    .await?;
    Ok(candidates
        .into_iter()
        .map(|candidate| {
            candidate_stream(
                &service,
                reference,
                &connection,
                &label,
                templates.as_ref(),
                candidate,
            )
        })
        .collect())
}

pub(crate) async fn streams_for_addon(
    api: &Arc<ApiState>,
    kind: &str,
    video_id: &str,
    addon_id: &str,
    season: Option<i32>,
    episode: Option<i32>,
    force_refresh: bool,
) -> Result<Vec<StreamItem>, ServerError> {
    let Some(connection_id) = addon_id.strip_prefix("server:") else {
        return Ok(Vec::new());
    };
    let Some(connection) = connection(api, connection_id) else {
        return Err(ServerError::Failure(ServerFailure::NotFound));
    };
    if !connection.enabled {
        return Err(ServerError::Failure(ServerFailure::Unreachable));
    }
    if let Some(reference) = ServerItemRef::parse(Some(video_id)) {
        if reference.connection_id != connection_id {
            return Ok(Vec::new());
        }
        return candidates(api, &reference).await;
    }
    let Some(kind) = content_kind(kind) else {
        return Ok(Vec::new());
    };
    let matcher = ServerMatcher::shared();
    let Some(request) = matcher.request(api, kind.content_type(), video_id, season, episode) else {
        return Ok(Vec::new());
    };
    if !matcher.supports(api, &connection, request.kind) {
        return Ok(Vec::new());
    }
    let references = match matcher
        .match_title(api, &connection, request, force_refresh)
        .await
    {
        Ok(references) => references,
        Err(ServerError::Cancelled) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut streams = Vec::new();
    for reference in references {
        streams.extend(candidates(api, &reference).await?);
    }
    Ok(streams)
}

pub(crate) async fn prepare_stream(
    api: &Arc<ApiState>,
    stream: StreamItem,
) -> Result<StreamItem, ServerError> {
    crate::servers_playback::prepare(api, stream).await
}

#[tauri::command]
pub async fn servers_prepare_download(api: ActiveApi, stream: StreamItem) -> Result<StreamItem, String> {
    let shared = api.shared();
    match crate::servers_playback::prepare_download(&shared, stream).await {
        Ok(stream) => Ok(stream),
        Err(ServerError::Cancelled) => Err(crate::servers::CANCELLED_CODE.to_string()),
        Err(error) => Err(crate::servers::failure_code(error.failure()).to_string()),
    }
}

#[tauri::command]
pub async fn servers_prepare_stream(api: ActiveApi, stream: StreamItem) -> Result<StreamItem, String> {
    let shared = api.shared();
    match prepare_stream(&shared, stream).await {
        Ok(stream) => Ok(stream),
        Err(ServerError::Cancelled) => Err(crate::servers::CANCELLED_CODE.to_string()),
        Err(error) => Err(crate::servers::failure_code(error.failure()).to_string()),
    }
}

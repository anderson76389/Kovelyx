//! `MdbListApiClient.kt` at `upstream/Dev` @ `3bc13a527`: authorized requests that refresh a
//! rejected token once, and the `/user` identity read.

use super::auth::{MdbListAuthRepository, MdbListAuthScope, MdbListAuthStore, MdbListUser};
use super::http::{
    MdbListAuthError, MdbListError, MdbListHttpClient, MdbListHttpEngine, MdbListHttpMethod,
    MdbListHttpRequest, MdbListHttpResponse,
};
use indexmap::IndexMap;
use std::sync::Arc;

/// `MdbListApiClient`.
pub struct MdbListApiClient<E> {
    http: Arc<MdbListHttpClient<E>>,
    auth: Arc<MdbListAuthRepository<E>>,
    store: Arc<MdbListAuthStore>,
}

impl<E: MdbListHttpEngine> MdbListApiClient<E> {
    pub fn new(
        http: Arc<MdbListHttpClient<E>>,
        auth: Arc<MdbListAuthRepository<E>>,
        store: Arc<MdbListAuthStore>,
    ) -> Self {
        Self { http, auth, store }
    }

    pub fn store(&self) -> &Arc<MdbListAuthStore> {
        &self.store
    }

    pub async fn get(
        &self,
        path: &str,
        query: IndexMap<String, String>,
        scope: MdbListAuthScope,
        accepted_statuses: &[u16],
    ) -> Result<MdbListHttpResponse, MdbListError> {
        self.execute(
            MdbListHttpMethod::Get,
            path,
            query,
            String::new(),
            scope,
            accepted_statuses,
        )
        .await
    }

    pub async fn post(
        &self,
        path: &str,
        body: String,
        scope: MdbListAuthScope,
        query: IndexMap<String, String>,
    ) -> Result<MdbListHttpResponse, MdbListError> {
        self.execute(MdbListHttpMethod::Post, path, query, body, scope, &[])
            .await
    }

    pub async fn put(
        &self,
        path: &str,
        body: String,
        scope: MdbListAuthScope,
    ) -> Result<MdbListHttpResponse, MdbListError> {
        self.execute(MdbListHttpMethod::Put, path, IndexMap::new(), body, scope, &[])
            .await
    }

    pub async fn delete(
        &self,
        path: &str,
        scope: MdbListAuthScope,
    ) -> Result<MdbListHttpResponse, MdbListError> {
        self.execute(
            MdbListHttpMethod::Delete,
            path,
            IndexMap::new(),
            String::new(),
            scope,
            &[],
        )
        .await
    }

    pub async fn refresh_user(&self, scope: MdbListAuthScope) -> Result<MdbListUser, MdbListError> {
        let previous_limit_key = self.limit_key(scope);
        let response = self.get("/user", IndexMap::new(), scope, &[]).await?;
        let user: MdbListUser = serde_json::from_str(&response.body)
            .map_err(|_| MdbListError::Auth(MdbListAuthError::InvalidResponse))?;
        let Some(id) = user.id.filter(|id| *id > 0) else {
            return Err(MdbListError::Auth(MdbListAuthError::InvalidResponse));
        };
        if !self.store.save_user(user.clone(), scope)? {
            self.store.check_scope(scope)?;
        }
        self.http
            .associate_account_limit(&previous_limit_key, &format!("user:{id}"))
            .await;
        self.store.check_scope(scope)?;
        Ok(user)
    }

    async fn execute(
        &self,
        method: MdbListHttpMethod,
        path: &str,
        query: IndexMap<String, String>,
        body: String,
        scope: MdbListAuthScope,
        accepted_statuses: &[u16],
    ) -> Result<MdbListHttpResponse, MdbListError> {
        let mut authorization = self.auth.authorization(scope, None).await?;
        for attempt in 0..2 {
            let mut request = MdbListHttpRequest::new(method, path);
            request.query = query.clone();
            request.body = body.clone();
            request.access_token = Some(authorization.tokens.access_token.clone());
            request.limit_key = self.limit_key(scope);
            let store = Arc::clone(&self.store);
            let response = self
                .http
                .execute(&request, &move || store.check_scope(scope))
                .await?;
            if response.status == 401 {
                if attempt == 1 {
                    self.store.clear_auth(
                        Some(scope),
                        Some(MdbListAuthError::AuthorizationRevoked),
                        Some(&authorization.tokens.access_token),
                    )?;
                    return Err(MdbListError::Auth(MdbListAuthError::AuthorizationRevoked));
                }
                authorization = self
                    .auth
                    .authorization(scope, Some(&authorization.tokens.access_token))
                    .await?;
            } else {
                if !(200..=299).contains(&response.status) && !accepted_statuses.contains(&response.status) {
                    return Err(MdbListError::api(Some(response.status), response.error_code()));
                }
                return Ok(response);
            }
        }
        Err(MdbListError::Auth(MdbListAuthError::AuthorizationRevoked))
    }

    fn limit_key(&self, scope: MdbListAuthScope) -> String {
        match self.store.state().user.and_then(|user| user.id) {
            Some(id) => format!("user:{id}"),
            None => format!("profile:{}:{}", scope.profile_id, scope.generation),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::auth::test_support::*;
    use super::*;

    #[tokio::test]
    async fn list_update_and_delete_never_retry_ambiguous_failures() {
        for method in [MdbListHttpMethod::Put, MdbListHttpMethod::Delete] {
            for status in [204, 500] {
                let harness = Harness::new();
                harness.connected();
                harness.reply(status, "");
                let scope = harness.store.scope();
                let result = if method == MdbListHttpMethod::Put {
                    harness.api.put("/lists/42", "list-body".into(), scope).await
                } else {
                    harness.api.delete("/lists/42", scope).await
                };
                if status == 204 {
                    assert_eq!(result.unwrap().status, 204);
                } else {
                    assert_eq!(result.unwrap_err().status(), Some(status));
                }
                let requests = harness.requests();
                assert_eq!(requests.len(), 1);
                assert_eq!(requests[0].method, method);
                assert!(!requests[0].retry_safe);
            }
        }
    }

    #[tokio::test]
    async fn initial_user_response_quota_follows_the_newly_identified_account() {
        let harness = Harness::new();
        harness.connected();
        let reset = ((harness.clock.get() + 60_000) / 1_000).to_string();
        harness.reply_with(
            200,
            r#"{"user_id":42,"username":"viewer"}"#,
            &[("X-RateLimit-Remaining", "0"), ("X-RateLimit-Reset", &reset)],
        );

        harness.api.refresh_user(harness.store.scope()).await.unwrap();
        assert!(
            harness
                .api
                .get("/sync/playback", IndexMap::new(), harness.store.scope(), &[])
                .await
                .is_err()
        );

        assert_eq!(harness.requests().len(), 1);
    }

    #[tokio::test]
    async fn valid_token_reads_user_once_and_stores_identity() {
        let harness = Harness::new();
        harness.connected();
        harness.reply(
            200,
            r#"{"user_id":42,"username":"viewer","is_supporter":true,"unknown":"field"}"#,
        );

        let user = harness.api.refresh_user(harness.store.scope()).await.unwrap();

        assert_eq!(user.id, Some(42));
        assert_eq!(
            harness.store.state().user.unwrap().username.as_deref(),
            Some("viewer")
        );
        assert!(user.is_supporter);
        let requests = harness.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].access_token.as_deref(), Some("access-one"));
        assert!(requests[0].query.is_empty());
    }

    #[tokio::test]
    async fn rejected_access_token_refreshes_then_replays_original_request_exactly_once() {
        let harness = Harness::new();
        harness.connected();
        harness.reply(401, "{}");
        harness.reply(200, TOKEN_RESPONSE);
        harness.reply(200, r#"{"added":{"movies":1}}"#);

        harness
            .api
            .post(
                "/sync/watched",
                "movie-body".into(),
                harness.store.scope(),
                IndexMap::new(),
            )
            .await
            .unwrap();

        let requests = harness.requests();
        assert_eq!(
            requests
                .iter()
                .map(|request| request.path.as_str())
                .collect::<Vec<_>>(),
            vec!["/sync/watched", "/oauth/token/", "/sync/watched"]
        );
        assert_eq!(requests[2].access_token.as_deref(), Some("access-two"));
        assert_eq!(requests[2].body, "movie-body");
    }

    #[tokio::test]
    async fn second_unauthorized_response_ends_connection_instead_of_refreshing_forever() {
        let harness = Harness::new();
        harness.connected();
        harness.reply(401, "{}");
        harness.reply(200, TOKEN_RESPONSE);
        harness.reply(401, "{}");

        let error = harness
            .api
            .get("/sync/playback", IndexMap::new(), harness.store.scope(), &[])
            .await
            .unwrap_err();

        assert!(matches!(error, MdbListError::Auth(_)));
        assert_eq!(harness.requests().len(), 3);
        assert!(!harness.store.state().is_authenticated);
    }

    #[tokio::test]
    async fn unrelated_http_failures_do_not_clear_connection() {
        for status in [400, 403, 404, 409] {
            let harness = Harness::new();
            harness.connected();
            harness.reply(status, "{}");

            let error = harness
                .api
                .get("/sync/playback", IndexMap::new(), harness.store.scope(), &[])
                .await
                .unwrap_err();

            assert_eq!(error.status(), Some(status));
            assert!(harness.store.state().is_authenticated);
            assert_eq!(harness.requests().len(), 1);
        }
    }

    #[tokio::test]
    async fn stale_profile_response_cannot_update_or_clear_another_account() {
        for status in [200, 401] {
            let harness = Harness::new();
            harness.connected();
            harness.reply(status, r#"{"user_id":42,"username":"old-user"}"#);
            let store = Arc::clone(&harness.store);
            let now = harness.clock.get();
            *harness.engine.0.intercept.lock().unwrap() = Some(Box::new(move |_| {
                store.select_profile(2);
                store
                    .authorize(
                        super::super::auth::MdbListTokens {
                            access_token: "profile-two-access".into(),
                            refresh_token: "profile-two-refresh".into(),
                            expires_at_epoch_ms: now + 120_000,
                        },
                        store.scope(),
                    )
                    .map(|_| ())
            }));

            let error = harness.api.refresh_user(harness.store.scope()).await.unwrap_err();

            assert_eq!(error, MdbListError::Cancelled);
            assert_eq!(
                harness.store.authorization().unwrap().tokens.access_token,
                "profile-two-access"
            );
            assert_eq!(harness.store.state().user, None);
            assert_eq!(harness.requests().len(), 1);
        }
    }

    #[tokio::test]
    async fn malformed_user_response_never_overwrites_cached_identity() {
        let harness = Harness::new();
        harness.connected();
        harness
            .store
            .save_user(
                MdbListUser {
                    id: Some(42),
                    username: Some("existing".into()),
                    ..MdbListUser::default()
                },
                harness.store.scope(),
            )
            .unwrap();
        harness.reply(200, "{}");

        assert!(harness.api.refresh_user(harness.store.scope()).await.is_err());

        assert_eq!(
            harness.store.state().user.unwrap().username.as_deref(),
            Some("existing")
        );
    }
}

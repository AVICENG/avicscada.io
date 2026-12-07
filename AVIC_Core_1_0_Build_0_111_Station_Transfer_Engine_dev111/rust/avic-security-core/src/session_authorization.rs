//! Trusted bridge from a persisted Workbench session to scoped RBAC.
//!
//! This module is the only intended adapter between opaque HTTP session
//! credentials and the crate-private authenticated principal. HTTP handlers
//! must never construct an RBAC principal or trust role/scope claims supplied
//! by a browser. The caller still owns cookie, Origin and CSRF transport policy.

use crate::{
    rbac::{authorize, AuthorizationDecision, AuthorizationScope, AuthenticatedPrincipal, PermissionId},
    store::{SecurityStoreError, UserSessionStore},
    TokenHash,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionAuthorizationError {
    Unauthenticated,
    Unavailable,
}

/// A server-derived session result. It contains no bearer token and exposes
/// only the persisted CSRF digest needed by trusted HTTP middleware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionAuthorization {
    pub user_id: String,
    pub session_id: String,
    pub user_auth_epoch: u64,
    pub csrf_token_hash: TokenHash,
    pub decision: AuthorizationDecision,
}

impl SessionAuthorization {
    /// Validate a supplied CSRF token against this session's stored digest.
    /// HTTP middleware must additionally enforce same-origin/Origin policy.
    pub fn verify_csrf(&self, candidate: &str) -> bool {
        crate::verify_csrf_token(&self.csrf_token_hash, candidate)
    }

    pub fn is_allowed(&self) -> bool {
        self.decision == AuthorizationDecision::Allow
    }
}

/// Resolve a browser session against the durable user/session store and
/// evaluate one exact scoped permission against one consistent RBAC snapshot.
///
/// Session touch and auth_epoch checks are performed by the durable store.
/// Disabled users, revoked/expired sessions, unknown tokens and epoch changes
/// fail closed. There is deliberately no implicit scope inheritance.
pub fn authorize_session_scope(
    store: &UserSessionStore,
    session_token: &str,
    permission: &PermissionId,
    scope: &AuthorizationScope,
    now_unix: u64,
) -> Result<SessionAuthorization, SessionAuthorizationError> {
    let session = store
        .touch_session(session_token, now_unix)
        .map_err(map_store_error)?;
    let user = store.user_by_id(&session.user_id).map_err(map_store_error)?;

    if !user.enabled || user.auth_epoch != session.user_auth_epoch {
        return Err(SessionAuthorizationError::Unauthenticated);
    }

    let principal = AuthenticatedPrincipal::from_authenticated_user(
        user.user_id.clone(),
        user.auth_epoch,
    )
    .map_err(|_| SessionAuthorizationError::Unauthenticated)?;

    let snapshot = store
        .rbac_snapshot()
        .map_err(|_| SessionAuthorizationError::Unavailable)?;
    let decision = authorize(
        &principal,
        permission,
        scope,
        &snapshot.roles,
        &snapshot.grants,
    );

    Ok(SessionAuthorization {
        user_id: user.user_id,
        session_id: session.session_id,
        user_auth_epoch: session.user_auth_epoch,
        csrf_token_hash: session.csrf_token_hash,
        decision,
    })
}

fn map_store_error(error: SecurityStoreError) -> SessionAuthorizationError {
    match error {
        SecurityStoreError::SessionNotFound
        | SecurityStoreError::InvalidToken
        | SecurityStoreError::InvalidSession
        | SecurityStoreError::UserNotFound => SessionAuthorizationError::Unauthenticated,
        _ => SessionAuthorizationError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hash_password,
        login::{LoginPolicy, LoginService},
        store::UserRecord,
    };
    use tempfile::tempdir;

    fn setup() -> (tempfile::TempDir, UserSessionStore, String, String) {
        let directory = tempdir().unwrap();
        let store = UserSessionStore::open(directory.path()).unwrap();
        store
            .create_user(
                UserRecord::new(
                    "engineer-01",
                    "engineer",
                    hash_password("correct horse battery staple").unwrap(),
                    100,
                )
                .unwrap(),
            )
            .unwrap();
        let service = LoginService::new(
            store.clone(),
            hash_password("dummy verifier password material").unwrap(),
            LoginPolicy {
                max_failed_attempts: 5,
                lockout_seconds: 60,
                idle_timeout_seconds: 300,
                absolute_lifetime_seconds: 3600,
            },
        )
        .unwrap();
        let login = service
            .login("engineer", "correct horse battery staple", 200)
            .unwrap();
        (
            directory,
            store,
            login.session_token.expose().to_owned(),
            login.csrf_token.expose().to_owned(),
        )
    }

    #[test]
    fn valid_session_resolves_to_server_side_deny_without_matching_grant() {
        let (_directory, store, token, csrf) = setup();
        let permission = PermissionId::new("engineering", "tree", "read", 1).unwrap();
        let scope = AuthorizationScope::project("project-a").unwrap();

        let resolved =
            authorize_session_scope(&store, &token, &permission, &scope, 201).unwrap();

        assert_eq!(resolved.user_id, "engineer-01");
        assert_eq!(
            resolved.decision,
            AuthorizationDecision::Deny(crate::rbac::DenyReason::NoMatchingGrant)
        );
        assert!(!resolved.is_allowed());
        assert!(resolved.verify_csrf(&csrf));
        assert!(!resolved.verify_csrf(&token));
    }

    #[test]
    fn invalid_or_revoked_session_never_produces_a_principal() {
        let (_directory, store, token, _csrf) = setup();
        let permission = PermissionId::new("engineering", "tree", "read", 1).unwrap();
        let scope = AuthorizationScope::project("project-a").unwrap();

        assert_eq!(
            authorize_session_scope(&store, "not-a-session", &permission, &scope, 201),
            Err(SessionAuthorizationError::Unauthenticated)
        );
        store.revoke_session(&token, 202).unwrap();
        assert_eq!(
            authorize_session_scope(&store, &token, &permission, &scope, 203),
            Err(SessionAuthorizationError::Unauthenticated)
        );
    }

    #[test]
    fn auth_epoch_change_invalidates_the_old_session() {
        let (_directory, store, token, _csrf) = setup();
        let mut user = store.user_by_id("engineer-01").unwrap();
        user.auth_epoch += 1;
        user.revision += 1;
        user.updated_at_unix = 202;
        store.replace_user(user, 1).unwrap();

        let permission = PermissionId::new("engineering", "tree", "read", 1).unwrap();
        let scope = AuthorizationScope::project("project-a").unwrap();
        assert_eq!(
            authorize_session_scope(&store, &token, &permission, &scope, 203),
            Err(SessionAuthorizationError::Unauthenticated)
        );
    }
}

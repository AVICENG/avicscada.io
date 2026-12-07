//! Fail-closed browser session boundary for the Rust Workbench API.
//! No session issuer or credential database is provided by this initial slice.

use axum::{
    body::Body,
    extract::State,
    http::{header, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::{collections::BTreeSet, sync::Arc};
use subtle::ConstantTimeEq;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPrincipal {
    pub user_id: String,
    pub permissions: BTreeSet<String>,
    pub installation_ids: BTreeSet<String>,
    pub project_ids: BTreeSet<String>,
    pub station_ids: BTreeSet<String>,
    pub mfa_verified: bool,
    /// SHA-256 digest of the browser CSRF token; raw CSRF material is never returned by storage.
    pub csrf_hash: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("invalid or expired session")]
    Invalid,
    #[error("malformed session cookie")]
    MalformedCookie,
}

pub trait SessionVerifier: Send + Sync + 'static {
    fn verify_session(&self, opaque_token: &str) -> Result<SessionPrincipal, SessionError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthorizationScope<'a> {
    Installation(&'a str),
    Project(&'a str),
    Station(&'a str),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AuthorizationError {
    #[error("required permission is missing")]
    PermissionDenied,
    #[error("resource scope is not granted")]
    ScopeDenied,
}

/// Server-side RBAC primitive. Roles are expanded into permission IDs by the
/// trusted identity store; scope grants remain independent from role templates.
pub fn require_permission(
    principal: &SessionPrincipal,
    permission_id: &str,
    scope: AuthorizationScope<'_>,
) -> Result<(), AuthorizationError> {
    if permission_id.trim().is_empty()
        || (!principal.permissions.contains(permission_id) && !principal.permissions.contains("*"))
    {
        return Err(AuthorizationError::PermissionDenied);
    }
    let allowed = match scope {
        AuthorizationScope::Installation(id) => principal.installation_ids.contains("*") || principal.installation_ids.contains(id),
        AuthorizationScope::Project(id) => principal.project_ids.contains("*") || principal.project_ids.contains(id),
        AuthorizationScope::Station(id) => principal.station_ids.contains("*") || principal.station_ids.contains(id),
    };
    if !allowed { return Err(AuthorizationError::ScopeDenied); }
    Ok(())
}

pub struct DenyAllSessions;
impl SessionVerifier for DenyAllSessions {
    fn verify_session(&self, _opaque_token: &str) -> Result<SessionPrincipal, SessionError> {
        Err(SessionError::Invalid)
    }
}

fn cookie_token(request: &Request<Body>) -> Result<String, SessionError> {
    let mut found: Option<String> = None;
    for value in request.headers().get_all(header::COOKIE).iter() {
        let text = value.to_str().map_err(|_| SessionError::MalformedCookie)?;
        for pair in text.split(';') {
            let Some((name, value)) = pair.trim().split_once('=') else { continue };
            if name == "avic_session" {
                if found.is_some() { return Err(SessionError::MalformedCookie); }
                let token = value.trim();
                if !(32..=512).contains(&token.len())
                    || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                { return Err(SessionError::MalformedCookie); }
                found = Some(token.to_owned());
            }
        }
    }
    found.ok_or(SessionError::MalformedCookie)
}

fn same_origin(request: &Request<Body>) -> bool {
    let Some(origin) = request.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return false };
    let Some(host) = request.headers().get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    origin == format!("http://{host}")
}

pub(crate) fn sha256_hex(value: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn constant_time_equal(left: &str, right: &str) -> bool {
    left.len() == right.len() && bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

pub async fn require_session(
    State(verifier): State<Arc<dyn SessionVerifier>>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let token = match cookie_token(&request) {
        Ok(value) => value,
        Err(_) => return (StatusCode::UNAUTHORIZED, "session_required").into_response(),
    };
    let principal = match verifier.verify_session(&token) {
        Ok(value) if !value.user_id.trim().is_empty() && value.csrf_hash.len() == 64 => value,
        _ => return (StatusCode::UNAUTHORIZED, "session_invalid").into_response(),
    };
    let read_only = request.method() == axum::http::Method::GET
        || request.method() == axum::http::Method::HEAD
        || request.method() == axum::http::Method::OPTIONS;
    let permission = if read_only { "api:read" } else { "api:write" };
    if !principal.permissions.contains(permission) {
        return (StatusCode::FORBIDDEN, "permission_denied").into_response();
    }
    if !read_only {
        if !same_origin(&request) {
            return (StatusCode::FORBIDDEN, "same_origin_required").into_response();
        }
        let supplied = request.headers().get("x-avic-csrf").and_then(|v| v.to_str().ok());
        if !supplied.is_some_and(|value| constant_time_equal(&sha256_hex(value), &principal.csrf_hash)) {
            return (StatusCode::FORBIDDEN, "csrf_validation_failed").into_response();
        }
    }
    let mut request = request;
    request.extensions_mut().insert(principal);
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Method;

    fn principal() -> SessionPrincipal {
        SessionPrincipal {
            user_id: "u1".into(),
            permissions: ["point.read".to_owned()].into_iter().collect(),
            installation_ids: ["inst-1".to_owned()].into_iter().collect(),
            project_ids: ["proj-1".to_owned()].into_iter().collect(),
            station_ids: ["station-1".to_owned()].into_iter().collect(),
            mfa_verified: false,
            csrf_hash: sha256_hex(&"C".repeat(48)),
        }
    }

    #[test]
    fn rbac_requires_both_permission_and_matching_station_scope() {
        let user = principal();
        assert_eq!(
            require_permission(&user, "point.read", AuthorizationScope::Station("station-1")),
            Ok(())
        );
        assert_eq!(
            require_permission(&user, "point.write", AuthorizationScope::Station("station-1")),
            Err(AuthorizationError::PermissionDenied)
        );
        assert_eq!(
            require_permission(&user, "point.read", AuthorizationScope::Station("station-2")),
            Err(AuthorizationError::ScopeDenied)
        );
    }

    #[test]
    fn rbac_wildcards_are_explicit_and_do_not_infer_scope() {
        let mut user = principal();
        user.permissions.insert("*".into());
        assert_eq!(
            require_permission(&user, "driver.configure", AuthorizationScope::Station("station-1")),
            Ok(())
        );
        assert_eq!(
            require_permission(&user, "driver.configure", AuthorizationScope::Station("station-2")),
            Err(AuthorizationError::ScopeDenied)
        );
        user.station_ids.insert("*".into());
        assert_eq!(
            require_permission(&user, "driver.configure", AuthorizationScope::Station("station-2")),
            Ok(())
        );
    }

    #[test]
    fn rejects_missing_and_duplicate_session_cookies() {
        let missing = Request::builder().body(Body::empty()).unwrap();
        assert!(cookie_token(&missing).is_err());
        let duplicate = Request::builder()
            .header(header::COOKIE, "avic_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA; avic_session=BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB")
            .body(Body::empty()).unwrap();
        assert!(cookie_token(&duplicate).is_err());
    }

    #[test]
    fn rejects_non_url_safe_or_short_session_tokens() {
        let short = Request::builder().header(header::COOKIE, "avic_session=short").body(Body::empty()).unwrap();
        assert!(cookie_token(&short).is_err());
        let invalid = Request::builder().header(header::COOKIE, "avic_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA!").body(Body::empty()).unwrap();
        assert!(cookie_token(&invalid).is_err());
    }

    #[test]
    fn csrf_comparison_requires_equal_length_and_value() {
        assert!(constant_time_equal("A".repeat(48).as_str(), "A".repeat(48).as_str()));
        assert!(!constant_time_equal("A".repeat(48).as_str(), "B".repeat(48).as_str()));
        assert!(!constant_time_equal("A", "AA"));
    }

    #[test]
    fn mutation_origin_is_exact_host_match() {
        let good = Request::builder().method(Method::POST)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .body(Body::empty()).unwrap();
        assert!(same_origin(&good));
        let bad = Request::builder().method(Method::POST)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::ORIGIN, "http://evil.example")
            .body(Body::empty()).unwrap();
        assert!(!same_origin(&bad));
    }
}

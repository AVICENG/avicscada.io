//! AVIC Rust HTTP Host — first migration slice.
//!
//! This crate serves the HTML/CSS/JavaScript Workbench assets and a small,
//! explicit Rust API boundary. It does not proxy to Python or claim that the
//! engineering domain API migration is complete. The listener is restricted
//! to loopback until authenticated access and TLS deployment are implemented.

use axum::{
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::IntoResponse,
    routing::{any, get},
    Json, Router,
};
use serde::Serialize;
use avic_security_store::SecurityStore;
use std::sync::Arc;
use axum::middleware;
mod security;
mod workbench_manifest;
pub use security::{require_permission, AuthorizationError, AuthorizationScope, DenyAllSessions, SessionError, SessionPrincipal, SessionVerifier};
use std::{
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};
use tower_http::{
    fs::ServeDir,
    set_header::SetResponseHeaderLayer,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostConfig {
    pub bind: SocketAddr,
    pub static_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum HostConfigError {
    #[error("invalid AVIC_WORKBENCH_BIND socket address")]
    InvalidBind,
    #[error("AVIC HTTP Host may bind only to a loopback address before authenticated access is enabled")]
    NonLoopbackBind,
    #[error("Workbench static directory does not exist: {0}")]
    StaticDirectoryMissing(PathBuf),
}

impl HostConfig {
    pub fn new(bind: SocketAddr, static_dir: impl Into<PathBuf>) -> Result<Self, HostConfigError> {
        if !bind.ip().is_loopback() {
            return Err(HostConfigError::NonLoopbackBind);
        }
        let static_dir = static_dir.into();
        if !static_dir.is_dir() {
            return Err(HostConfigError::StaticDirectoryMissing(static_dir));
        }
        Ok(Self { bind, static_dir })
    }

    pub fn from_env() -> Result<Self, HostConfigError> {
        let bind = match std::env::var("AVIC_WORKBENCH_BIND") {
            Ok(value) => value.parse().map_err(|_| HostConfigError::InvalidBind)?,
            Err(_) => SocketAddr::from(([127, 0, 0, 1], 8080)),
        };
        let static_dir = match std::env::var_os("AVIC_WORKBENCH_STATIC_DIR") {
            Some(value) => PathBuf::from(value),
            None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../avic_core/ui/static"),
        };
        Self::new(bind, static_dir)
    }
}

#[derive(Serialize)]
struct HealthResponse {
    service: &'static str,
    status: &'static str,
    api_version: &'static str,
    python_fallback: bool,
    engineering_api: &'static str,
}

async fn health() -> impl IntoResponse {
    Json(HealthResponse {
        service: "avic-http-host",
        status: "alive",
        api_version: "v1",
        python_fallback: false,
        engineering_api: "not-yet-migrated",
    })
}

async fn api_not_implemented() -> impl IntoResponse {
    (StatusCode::NOT_IMPLEMENTED, "engineering_api_not_migrated")
}

pub struct PersistentSessionVerifier {
    store: Arc<SecurityStore>,
}

impl PersistentSessionVerifier {
    pub fn new(store: Arc<SecurityStore>) -> Self { Self { store } }
}

impl SessionVerifier for PersistentSessionVerifier {
    fn verify_session(&self, opaque_token: &str) -> Result<SessionPrincipal, SessionError> {
        let session = self.store.verify_session(opaque_token).map_err(|_| SessionError::Invalid)?;
        Ok(SessionPrincipal {
            user_id: session.user_id,
            permissions: session.permissions,
            installation_ids: session.installation_ids,
            project_ids: session.project_ids,
            station_ids: session.station_ids,
            mfa_verified: session.mfa_verified,
            csrf_hash: session.csrf_hash,
        })
    }
}

pub fn build_router_with_security_store(static_dir: impl Into<PathBuf>, store: Arc<SecurityStore>) -> Router {
    build_router_with_session_verifier(static_dir, Arc::new(PersistentSessionVerifier::new(store)))
}

pub fn build_router(static_dir: impl Into<PathBuf>) -> Router {
    build_router_with_session_verifier(static_dir, Arc::new(DenyAllSessions))
}

pub fn build_router_with_session_verifier(
    static_dir: impl Into<PathBuf>,
    verifier: Arc<dyn SessionVerifier>,
) -> Router {
    let static_service = ServeDir::new(static_dir).append_index_html_on_directories(true);
    let protected_api = Router::new()
        .merge(workbench_manifest::router())
        .route("/*path", any(api_not_implemented))
        .route_layer(middleware::from_fn_with_state(verifier, security::require_session));
    Router::new()
        .route("/api/v1/health", get(health))
        .nest("/api/v1", protected_api)
        .fallback_service(static_service)
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("referrer-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ))
}

pub async fn serve(config: HostConfig) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(config.bind).await?;
    eprintln!(
        "AVIC Rust HTTP Host listening on http://{} (loopback only)",
        config.bind
    );
    axum::serve(listener, build_router(config.static_dir))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}

pub fn validate_bind_address(address: IpAddr) -> bool {
    address.is_loopback()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    struct TestSessions;
    impl SessionVerifier for TestSessions {
        fn verify_session(&self, token: &str) -> Result<SessionPrincipal, security::SessionError> {
            if token != "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA" {
                return Err(security::SessionError::Invalid);
            }
            Ok(SessionPrincipal {
                user_id: "test-user".into(),
                permissions: ["api:read".to_owned(), "api:write".to_owned()].into_iter().collect(),
                installation_ids: ["*".to_owned()].into_iter().collect(),
                project_ids: ["*".to_owned()].into_iter().collect(),
                station_ids: ["*".to_owned()].into_iter().collect(),
                mfa_verified: false,
                csrf_hash: security::sha256_hex("CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC"),
            })
        }
    }

    fn verified_test_router(dir: &std::path::Path) -> Router {
        build_router_with_session_verifier(dir, Arc::new(TestSessions))
    }

    #[tokio::test]
    async fn protected_api_denies_missing_session() {
        let dir = tempfile::tempdir().unwrap();
        let response = verified_test_router(dir.path()).oneshot(
            Request::builder().uri("/api/v1/projects").body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn protected_api_requires_same_origin_for_mutations() {
        let dir = tempfile::tempdir().unwrap();
        let response = verified_test_router(dir.path()).oneshot(
            Request::builder().method("POST").uri("/api/v1/projects")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://evil.example")
                .header(header::COOKIE, "avic_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
                .header("x-avic-csrf", "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC")
                .body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn protected_api_requires_valid_session_bound_csrf() {
        let dir = tempfile::tempdir().unwrap();
        let response = verified_test_router(dir.path()).oneshot(
            Request::builder().method("POST").uri("/api/v1/projects")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, "avic_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
                .header("x-avic-csrf", "XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX")
                .body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn valid_session_and_csrf_pass_security_gate_but_domain_api_remains_closed() {
        let dir = tempfile::tempdir().unwrap();
        let response = verified_test_router(dir.path()).oneshot(
            Request::builder().method("POST").uri("/api/v1/projects")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, "avic_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
                .header("x-avic-csrf", "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC")
                .body(Body::empty()).unwrap()
        ).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    }

    #[tokio::test]
    async fn workbench_manifest_requires_a_valid_session() {
        let dir = tempfile::tempdir().unwrap();
        let response = verified_test_router(dir.path())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/workbench/manifest")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn workbench_manifest_is_served_by_rust_after_session_validation() {
        let dir = tempfile::tempdir().unwrap();
        let response = verified_test_router(dir.path())
            .oneshot(
                Request::builder()
                    .uri("/api/v1/workbench/manifest")
                    .header(
                        header::COOKIE,
                        "avic_session=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 16 * 1024).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["workbench_client"], "html5");
        assert_eq!(value["python_fallback"], false);
        assert_eq!(value["api_base"], "/api/v1");
    }

    #[test]
    fn refuses_non_loopback_bind() {
        let dir = tempfile::tempdir().unwrap();
        let bind = SocketAddr::from(([0, 0, 0, 0], 8080));
        assert!(matches!(
            HostConfig::new(bind, dir.path()),
            Err(HostConfigError::NonLoopbackBind)
        ));
    }

    #[test]
    fn accepts_ipv4_and_ipv6_loopback_only() {
        assert!(validate_bind_address(IpAddr::from([127, 0, 0, 1])));
        assert!(validate_bind_address(IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1])));
        assert!(!validate_bind_address(IpAddr::from([192, 168, 1, 10])));
    }

    #[tokio::test]
    async fn health_endpoint_is_read_only_and_discloses_migration_state() {
        let dir = tempfile::tempdir().unwrap();
        let app = build_router(dir.path());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["service"], "avic-http-host");
        assert_eq!(value["status"], "alive");
        assert_eq!(value["python_fallback"], false);
        assert_eq!(value["engineering_api"], "not-yet-migrated");
    }

    #[tokio::test]
    async fn serves_existing_html_assets_from_same_origin_router() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            "<!doctype html><title>AVIC test shell</title>",
        )
        .unwrap();
        let app = build_router(dir.path());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        assert!(String::from_utf8(body.to_vec())
            .unwrap()
            .contains("AVIC test shell"));
    }
}

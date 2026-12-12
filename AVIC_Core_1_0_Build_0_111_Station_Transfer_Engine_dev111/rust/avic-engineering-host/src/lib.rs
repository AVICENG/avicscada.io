//! Fail-closed composition root for the AVIC Engineering Workbench API.
//!
//! This host opens only the canonical Transactional Engineering Store, verifies
//! its committed snapshot before exposing routes, and requires a trusted
//! authenticator to inject EngineeringPrincipal. The listener is loopback-only;
//! remote access must be provided by a separately configured TLS reverse proxy.
//!
//! This crate does not claim to start Station Runtime or Supervisor workers.
//! Those owners remain separate lifecycle services and must be registered only
//! after their authenticated deployment/activation sequence has completed.

use avic_engineering_api::{
    router_with_transactional_store_and_runtime_registry, EngineeringPrincipal,
    RuntimeStationRegistry,
};
use avic_engineering_core::{
    transactional_engineering_store::{
        EngineeringSnapshotStoreError, TransactionalEngineeringStore,
    },
    BlockTypeRegistry,
};
use avic_security_core::{
    audit::{AuditChain, AuditError, AuditEvent},
    identity_store::{IdentityStore, IdentityStoreError},
    secret_store::{SecretKey, SecretKeyProvider, SecretStoreError},
};
use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use std::{
    error::Error,
    fmt,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpListener;

/// Inputs required to construct the local Engineering Workbench host.
#[derive(Clone, Debug)]
pub struct EngineeringHostConfig {
    /// Directory containing the Transactional Engineering Store.
    pub store_root: PathBuf,
    /// Must be a loopback address. Use a TLS reverse proxy for remote clients.
    pub bind_addr: SocketAddr,
}

/// Authentication is deliberately supplied by the deployment integration.
/// Implementations must validate signature, expiry, audience, revocation and
/// user/project grants; client-provided identity headers must never be trusted.
pub trait EngineeringAuthenticator: Send + Sync + 'static {
    fn authenticate(
        &self,
        headers: &HeaderMap,
    ) -> Result<EngineeringPrincipal, AuthenticationFailure>;
}

/// Validates opaque bearer sessions against the durable Rust IdentityStore.
/// It deliberately returns an identity with no API grants: until scoped role
/// checks are wired into each protected route, authentication alone must not
/// silently become project-wide or station-wide authorization.
#[derive(Clone)]
pub struct IdentityStoreBearerAuthenticator {
    identities: IdentityStore,
    idle_ttl_secs: u64,
}

impl IdentityStoreBearerAuthenticator {
    pub fn new(identities: IdentityStore, idle_ttl_secs: u64) -> Result<Self, AuthenticationFailure> {
        if idle_ttl_secs == 0 {
            return Err(AuthenticationFailure::Unavailable);
        }
        Ok(Self { identities, idle_ttl_secs })
    }
}

impl EngineeringAuthenticator for IdentityStoreBearerAuthenticator {
    fn authenticate(
        &self,
        headers: &HeaderMap,
    ) -> Result<EngineeringPrincipal, AuthenticationFailure> {
        let value = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or(AuthenticationFailure::Unauthorized)?;
        let token = value
            .strip_prefix("Bearer ")
            .filter(|token| token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or(AuthenticationFailure::Unauthorized)?;
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .as_secs();
        let user_id = self.identities
            .validate_session(token, now_unix, self.idle_ttl_secs)
            .map_err(|error| match error {
                IdentityStoreError::Io(_) | IdentityStoreError::Corrupt(_) |
                IdentityStoreError::Json(_) | IdentityStoreError::UnsupportedSchema(_) |
                IdentityStoreError::RevisionExhausted => AuthenticationFailure::Unavailable,
                _ => AuthenticationFailure::Unauthorized,
            })?
            .ok_or(AuthenticationFailure::Unauthorized)?;
        Ok(EngineeringPrincipal::new(user_id, [], []))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthenticationFailure {
    Unauthorized,
    Unavailable,
}

#[derive(Debug)]
pub enum EngineeringHostError {
    NonLoopbackBindAddress(IpAddr),
    Store(EngineeringSnapshotStoreError),
    NoCommittedSnapshot,
    Listener(std::io::Error),
    TlsConfiguration(std::io::Error),
    HttpsRequired,
    Serve(std::io::Error),
    Audit(AuditError),
}

impl fmt::Display for EngineeringHostError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonLoopbackBindAddress(address) => {
                write!(
                    formatter,
                    "Engineering Host bind address must be loopback: {address}"
                )
            }
            Self::Store(error) => write!(
                formatter,
                "Transactional Store initialization failed: {error:?}"
            ),
            Self::NoCommittedSnapshot => formatter.write_str(
                "Engineering Host refuses to start without a committed configuration snapshot",
            ),
            Self::Listener(error) => write!(formatter, "Engineering Host listener failed: {error}"),
            Self::TlsConfiguration(error) => write!(formatter, "Engineering Host TLS configuration failed: {error}"),
            Self::HttpsRequired => formatter.write_str("This Engineering Host is configured for HTTPS only"),
            Self::Serve(error) => write!(formatter, "Engineering Host server failed: {error}"),
            Self::Audit(error) => write!(
                formatter,
                "Engineering Host audit initialization failed: {error}"
            ),
        }
    }
}

impl Error for EngineeringHostError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostTransportPolicy {
    LoopbackDevelopment,
    HttpsOnly,
}

/// Owns the verified configuration store and the lifecycle-managed Runtime
/// registry used by the read-only Workbench API.
pub struct EngineeringHost {
    store: TransactionalEngineeringStore,
    registry: BlockTypeRegistry,
    runtimes: RuntimeStationRegistry,
    authenticator: Arc<dyn EngineeringAuthenticator>,
    audit: Arc<AuditChain>,
    bind_addr: SocketAddr,
    transport_policy: HostTransportPolicy,
}

impl EngineeringHost {
    /// Open and verify the canonical store before any HTTP listener is created.
    /// Empty, missing or corrupt configuration fails startup closed.
    pub fn open(
        config: EngineeringHostConfig,
        registry: BlockTypeRegistry,
        authenticator: Arc<dyn EngineeringAuthenticator>,
    ) -> Result<Self, EngineeringHostError> {
        if !config.bind_addr.ip().is_loopback() {
            return Err(EngineeringHostError::NonLoopbackBindAddress(
                config.bind_addr.ip(),
            ));
        }
        Self::open_with_policy(
            config,
            registry,
            authenticator,
            HostTransportPolicy::LoopbackDevelopment,
        )
    }

    /// Open a Host whose network listener is HTTPS-only. Unlike `open`,
    /// this permits a non-loopback bind address because `serve` is blocked
    /// for this transport policy; callers must use `serve_https`.
    pub fn open_https(
        config: EngineeringHostConfig,
        registry: BlockTypeRegistry,
        authenticator: Arc<dyn EngineeringAuthenticator>,
    ) -> Result<Self, EngineeringHostError> {
        Self::open_with_policy(config, registry, authenticator, HostTransportPolicy::HttpsOnly)
    }

    fn open_with_policy(
        config: EngineeringHostConfig,
        registry: BlockTypeRegistry,
        authenticator: Arc<dyn EngineeringAuthenticator>,
        transport_policy: HostTransportPolicy,
    ) -> Result<Self, EngineeringHostError> {
        let audit_path = config
            .store_root
            .join("audit")
            .join("engineering-host.jsonl");
        let audit = Arc::new(AuditChain::open(audit_path).map_err(EngineeringHostError::Audit)?);
        audit.verify().map_err(EngineeringHostError::Audit)?;

        let store = TransactionalEngineeringStore::open(config.store_root)
            .map_err(EngineeringHostError::Store)?;
        store.verify().map_err(EngineeringHostError::Store)?;
        let snapshot = store
            .load_current(&registry)
            .map_err(EngineeringHostError::Store)?;
        if snapshot.is_none() {
            return Err(EngineeringHostError::NoCommittedSnapshot);
        }

        Ok(Self {
            store,
            registry,
            runtimes: RuntimeStationRegistry::new(),
            authenticator,
            audit,
            bind_addr: config.bind_addr,
            transport_policy,
        })
    }

    /// Cloneable registry handle for lifecycle owners. A Runtime node must be
    /// registered only after its generation and deployment identity are verified.
    /// Construct the durable sink used by the single Host Owner mailbox pump.
    /// The Runtime owner must attach it through HostControlProvisioningDeps before
    /// enabling BACnet Discovery; otherwise Discovery remains fail-closed.
    pub fn discovery_observation_sink(
        &self,
    ) -> Arc<dyn avic_system_runtime::host_control::DiscoveryObservationSink> {
        Arc::new(
            avic_system_runtime::host_control::TransactionalDiscoveryObservationSink::new(
                Arc::new(self.store.clone()),
                Arc::new(self.registry.clone()),
            ),
        )
    }

    pub fn runtime_registry(&self) -> RuntimeStationRegistry {
        self.runtimes.clone()
    }

    /// Build the authenticated, read-only Engineering API router.
    pub fn router(&self) -> Router {
        router_with_transactional_store_and_runtime_registry(
            self.store.clone(),
            self.registry.clone(),
            self.runtimes.clone(),
        )
        .route("/", get(workbench_index))
        .route("/tree.css", get(workbench_stylesheet))
        .route("/tree.js", get(workbench_script))
        .layer(middleware::from_fn_with_state(
            HostMiddlewareState {
                authenticator: self.authenticator.clone(),
                audit: self.audit.clone(),
            },
            inject_authenticated_principal,
        ))
    }

    /// Serve plaintext HTTP only for the explicitly loopback-only development mode.
    /// HTTPS-only hosts cannot fall back to this method.
    pub async fn serve(&self) -> Result<(), EngineeringHostError> {
        ensure_plaintext_allowed(self.transport_policy)?;
        let listener = TcpListener::bind(self.bind_addr)
            .await
            .map_err(EngineeringHostError::Listener)?;
        axum::serve(listener, self.router())
            .with_graceful_shutdown(shutdown_signal())
            .await
            .map_err(EngineeringHostError::Serve)
    }

    /// Serve the Workbench and API over native TLS using a PEM certificate
    /// chain and matching private key. TLS configuration errors fail startup.
    /// The Rustls default protocol set permits TLS 1.2 and TLS 1.3 only.
    pub async fn serve_https(
        &self,
        certificate_chain: impl AsRef<Path>,
        private_key: impl AsRef<Path>,
    ) -> Result<(), EngineeringHostError> {
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(
            certificate_chain,
            private_key,
        )
        .await
        .map_err(EngineeringHostError::TlsConfiguration)?;

        let handle = axum_server::Handle::new();
        let shutdown_handle = handle.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            shutdown_handle.graceful_shutdown(Some(Duration::from_secs(30)));
        });

        let app = self.router().layer(middleware::from_fn(add_https_security_headers));
        axum_server::tls_rustls::bind_rustls(self.bind_addr, tls)
            .handle(handle)
            .serve(app.into_make_service())
            .await
            .map_err(EngineeringHostError::Serve)
    }
}

fn ensure_plaintext_allowed(policy: HostTransportPolicy) -> Result<(), EngineeringHostError> {
    if policy == HostTransportPolicy::HttpsOnly {
        Err(EngineeringHostError::HttpsRequired)
    } else {
        Ok(())
    }
}

async fn add_https_security_headers(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        HeaderName::from_static("strict-transport-security"),
        HeaderValue::from_static("max-age=31536000"),
    );
    response
}

const WORKBENCH_HTML: &str = include_str!("../../../../web/engineering-tree/index.html");
const WORKBENCH_CSS: &str = include_str!("../../../../web/engineering-tree/tree.css");
const WORKBENCH_JS: &str = include_str!("../../../../web/engineering-tree/tree.js");

async fn workbench_index() -> Response {
    workbench_asset(WORKBENCH_HTML, "text/html; charset=utf-8")
}

async fn workbench_stylesheet() -> Response {
    workbench_asset(WORKBENCH_CSS, "text/css; charset=utf-8")
}

async fn workbench_script() -> Response {
    workbench_asset(WORKBENCH_JS, "text/javascript; charset=utf-8")
}

fn workbench_asset(content: &'static str, content_type: &'static str) -> Response {
    let mut response = Response::new(Body::from(content));
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static(content_type),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static("default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'"),
    );
    response
}

#[derive(Clone)]
struct HostMiddlewareState {
    authenticator: Arc<dyn EngineeringAuthenticator>,
    audit: Arc<AuditChain>,
}

async fn inject_authenticated_principal(
    State(state): State<HostMiddlewareState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    match state.authenticator.authenticate(request.headers()) {
        Ok(principal) if !principal.subject.trim().is_empty() => {
            if append_host_audit(
                &state.audit,
                &principal.subject,
                "engineering.http.authentication",
                &method,
                &path,
                "success",
            )
            .is_err()
            {
                return secured_error(StatusCode::SERVICE_UNAVAILABLE);
            }
            request.extensions_mut().insert(principal.clone());
            let response = next.run(request).await;
            if append_host_audit(
                &state.audit,
                &principal.subject,
                "engineering.http.request_completed",
                &method,
                &path,
                &response.status().as_u16().to_string(),
            )
            .is_err()
            {
                return secured_error(StatusCode::SERVICE_UNAVAILABLE);
            }
            response
        }
        Ok(_) | Err(AuthenticationFailure::Unauthorized) => {
            if append_host_audit(
                &state.audit,
                "anonymous",
                "engineering.http.authentication",
                &method,
                &path,
                "denied",
            )
            .is_err()
            {
                return secured_error(StatusCode::SERVICE_UNAVAILABLE);
            }
            secured_error(StatusCode::UNAUTHORIZED)
        }
        Err(AuthenticationFailure::Unavailable) => {
            if append_host_audit(
                &state.audit,
                "anonymous",
                "engineering.http.authentication",
                &method,
                &path,
                "unavailable",
            )
            .is_err()
            {
                return secured_error(StatusCode::SERVICE_UNAVAILABLE);
            }
            secured_error(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

fn append_host_audit(
    audit: &AuditChain,
    actor_id: &str,
    action: &str,
    method: &str,
    path: &str,
    outcome: &str,
) -> Result<(), AuditError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static EVENT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = EVENT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    audit.append(AuditEvent {
        event_id: format!(
            "host-{:08x}-{timestamp:032x}-{sequence:016x}",
            std::process::id()
        ),
        occurred_at: timestamp.to_string(),
        actor_id: actor_id.to_owned(),
        action: action.to_owned(),
        resource_type: "engineering_api".to_owned(),
        resource_id: path.to_owned(),
        outcome: outcome.to_owned(),
        details: serde_json::json!({ "method": method, "path": path }),
    })?;
    Ok(())
}

fn secured_error(status: StatusCode) -> Response {
    let mut response = status.into_response();
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    response
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };

    #[cfg(unix)]
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    #[cfg(not(unix))]
    ctrl_c.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Extension};
    use std::sync::atomic::{AtomicBool, Ordering};
    use tower::ServiceExt;

    struct HostTestKeys;

    impl SecretKeyProvider for HostTestKeys {
        fn active_key(&self) -> Result<SecretKey, SecretStoreError> {
            SecretKey::new("host-test-key", [0xA5; 32])
        }

        fn key_by_id(&self, key_id: &str) -> Result<SecretKey, SecretStoreError> {
            if key_id != "host-test-key" {
                return Err(SecretStoreError::KeyUnavailable);
            }
            self.active_key()
        }
    }

    fn encrypted_test_identity_store(path: PathBuf) -> IdentityStore {
        IdentityStore::open_encrypted(path, Arc::new(HostTestKeys), "host-test-installation").unwrap()
    }

    struct RejectAll;

    impl EngineeringAuthenticator for RejectAll {
        fn authenticate(
            &self,
            _headers: &HeaderMap,
        ) -> Result<EngineeringPrincipal, AuthenticationFailure> {
            Err(AuthenticationFailure::Unauthorized)
        }
    }

    #[test]
    fn identity_store_authenticator_accepts_only_valid_bearer_sessions_and_grants_no_access() {
        let directory = tempfile::tempdir().unwrap();
        let identities = encrypted_test_identity_store(directory.path().join("identity/identity.db"));
        identities.create_user(
            "user-1", "engineer.one", "Engineer One",
            "IndustrialAVIC2026", "2026-12-12T00:00:00Z",
        ).unwrap();
        let now_unix = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let issued = identities.create_session("user-1", now_unix, 300, 3_600).unwrap();
        let authenticator = IdentityStoreBearerAuthenticator::new(identities, 300).unwrap();

        let headers = HeaderMap::from_iter([(
            axum::http::header::AUTHORIZATION,
            HeaderValue::try_from(format!("Bearer {}", issued.token)).unwrap(),
        )]);
        let principal = authenticator.authenticate(&headers).unwrap();
        assert_eq!(principal.subject, "user-1");
        assert!(principal.scopes.is_empty());
        assert!(principal.project_ids.is_empty());

        let invalid = HeaderMap::from_iter([(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_static("Bearer invalid"),
        )]);
        assert!(matches!(
            authenticator.authenticate(&invalid),
            Err(AuthenticationFailure::Unauthorized)
        ));
    }

    #[test]
    fn identity_store_authenticator_rejects_missing_authorization_header() {
        let directory = tempfile::tempdir().unwrap();
        let identities = IdentityStore::open(directory.path().join("identity/identity.json")).unwrap();
        let authenticator = IdentityStoreBearerAuthenticator::new(identities, 300).unwrap();
        assert!(matches!(
            authenticator.authenticate(&HeaderMap::new()),
            Err(AuthenticationFailure::Unauthorized)
        ));
    }

    #[test]
    fn host_rejects_non_loopback_listener_before_opening_store() {
        let directory = tempfile::tempdir().unwrap();
        let result = EngineeringHost::open(
            EngineeringHostConfig {
                store_root: directory.path().to_path_buf(),
                bind_addr: "0.0.0.0:8080".parse().unwrap(),
            },
            BlockTypeRegistry::default(),
            Arc::new(RejectAll),
        );
        assert!(matches!(
            result,
            Err(EngineeringHostError::NonLoopbackBindAddress(_))
        ));
    }

    #[test]
    fn host_refuses_to_start_without_committed_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let result = EngineeringHost::open(
            EngineeringHostConfig {
                store_root: directory.path().to_path_buf(),
                bind_addr: "127.0.0.1:0".parse().unwrap(),
            },
            BlockTypeRegistry::default(),
            Arc::new(RejectAll),
        );
        assert!(matches!(
            result,
            Err(EngineeringHostError::NoCommittedSnapshot)
        ));
    }

    struct AllowTreeRead;

    impl EngineeringAuthenticator for AllowTreeRead {
        fn authenticate(
            &self,
            _headers: &HeaderMap,
        ) -> Result<EngineeringPrincipal, AuthenticationFailure> {
            Ok(EngineeringPrincipal::new(
                "trusted-engineer",
                ["engineering.tree.read".to_owned()],
                ["project-a".to_owned()],
            ))
        }
    }

    async fn principal_route(Extension(principal): Extension<EngineeringPrincipal>) -> StatusCode {
        if principal.subject == "trusted-engineer" {
            StatusCode::OK
        } else {
            StatusCode::FORBIDDEN
        }
    }

    #[tokio::test]
    async fn authenticator_injects_trusted_principal_before_routes() {
        let directory = tempfile::tempdir().unwrap();
        let audit = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        let app =
            Router::new()
                .route("/", get(principal_route))
                .layer(middleware::from_fn_with_state(
                    HostMiddlewareState {
                        authenticator: Arc::new(AllowTreeRead),
                        audit: audit.clone(),
                    },
                    inject_authenticated_principal,
                ));
        let response = app.oneshot(Request::new(Body::empty())).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let verified = audit.verify().unwrap();
        assert_eq!(verified.records, 2);
    }

    #[tokio::test]
    async fn audit_corruption_blocks_request_before_route_execution() {
        let directory = tempfile::tempdir().unwrap();
        let audit_path = directory.path().join("audit.jsonl");
        let audit = Arc::new(AuditChain::open(&audit_path).unwrap());
        std::fs::write(&audit_path, b"not-json\n").unwrap();

        let reached = Arc::new(AtomicBool::new(false));
        let route_reached = reached.clone();
        let app = Router::new()
            .route(
                "/",
                get(move || {
                    let reached = route_reached.clone();
                    async move {
                        reached.store(true, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            )
            .layer(middleware::from_fn_with_state(
                HostMiddlewareState {
                    authenticator: Arc::new(AllowTreeRead),
                    audit,
                },
                inject_authenticated_principal,
            ));

        let response = app.oneshot(Request::new(Body::empty())).await.unwrap();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(!reached.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn workbench_assets_are_served_with_explicit_types_and_security_headers() {
        let directory = tempfile::tempdir().unwrap();
        let audit = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        let app = Router::new()
            .route("/", get(workbench_index))
            .route("/tree.css", get(workbench_stylesheet))
            .route("/tree.js", get(workbench_script))
            .layer(middleware::from_fn_with_state(
                HostMiddlewareState {
                    authenticator: Arc::new(AllowTreeRead),
                    audit: audit.clone(),
                },
                inject_authenticated_principal,
            ));

        let html = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(html.status(), StatusCode::OK);
        assert_eq!(
            html.headers()
                .get(axum::http::header::CONTENT_TYPE)
                .unwrap(),
            "text/html; charset=utf-8"
        );
        assert_eq!(html.headers().get("content-security-policy").unwrap(), "default-src 'self'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data:; object-src 'none'; base-uri 'self'; frame-ancestors 'none'");
        let html_body = axum::body::to_bytes(html.into_body(), 1_000_000)
            .await
            .unwrap();
        assert!(std::str::from_utf8(&html_body)
            .unwrap()
            .contains("AVIC Engineering Workbench"));

        let css = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/tree.css")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            css.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
            "text/css; charset=utf-8"
        );

        let js = app
            .oneshot(
                Request::builder()
                    .uri("/tree.js")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            js.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(audit.verify().unwrap().records, 6);
    }

    #[tokio::test]
    async fn unauthenticated_workbench_asset_request_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let audit = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        let app =
            Router::new()
                .route("/", get(workbench_index))
                .layer(middleware::from_fn_with_state(
                    HostMiddlewareState {
                        authenticator: Arc::new(RejectAll),
                        audit: audit.clone(),
                    },
                    inject_authenticated_principal,
                ));
        let response = app
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(audit.verify().unwrap().records, 1);
    }

    #[tokio::test]
    async fn unauthenticated_request_is_rejected_before_routes() {
        let directory = tempfile::tempdir().unwrap();
        let audit = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        let app = Router::new()
            .route("/", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn_with_state(
                HostMiddlewareState {
                    authenticator: Arc::new(RejectAll),
                    audit: audit.clone(),
                },
                inject_authenticated_principal,
            ));
        let response = app.oneshot(Request::new(Body::empty())).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            response.headers().get(axum::http::header::CACHE_CONTROL),
            Some(&HeaderValue::from_static("no-store"))
        );
        assert_eq!(audit.verify().unwrap().records, 1);
    }
 
    #[test]
    fn https_only_transport_policy_rejects_plaintext_http() {
        assert!(matches!(
            ensure_plaintext_allowed(HostTransportPolicy::HttpsOnly),
            Err(EngineeringHostError::HttpsRequired)
        ));
    }

    #[test]
    fn loopback_development_policy_allows_only_the_development_http_path() {
        assert!(ensure_plaintext_allowed(HostTransportPolicy::LoopbackDevelopment).is_ok());
    }

    #[tokio::test]
    async fn https_security_middleware_adds_hsts_header() {
        let app = Router::new()
            .route("/", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn(add_https_security_headers));
        let response = app
            .oneshot(Request::new(Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get("strict-transport-security").unwrap(),
            "max-age=31536000"
        );
    }

}

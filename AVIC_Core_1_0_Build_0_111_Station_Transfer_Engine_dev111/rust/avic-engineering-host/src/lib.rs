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
    router_with_transactional_store_and_supervisor_registry_and_station_files,
    EngineeringPrincipal, RuntimeStationRegistry, SupervisorWorkerRegistry,
};
use avic_engineering_core::{
    station_file_resource::StationFileResourceStore,
    transactional_engineering_store::{
        EngineeringSnapshotStoreError, TransactionalEngineeringStore,
    },
    BlockTypeRegistry,
};
use avic_security_core::{
    audit::{AuditChain, AuditError, AuditEvent},
    identity_store::{IdentityStore, IdentityStoreError},
};
#[cfg(windows)]
use avic_system_runtime::host_control_named_pipe::NamedPipeHostControlClient;
use avic_system_runtime::host_control_runtime::HostControlRequestClient;
#[cfg(target_os = "linux")]
use avic_system_runtime::host_control_uds::{UdsHostControlClient, UdsPeerCredentials};
use axum::{
    body::Body,
    extract::{Json, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Router,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    error::Error,
    fmt,
    net::{IpAddr, SocketAddr},
    path::PathBuf,
    sync::{Arc, Mutex},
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

    /// Attach the host-owned durable audit chain before authentication is exposed.
    /// Custom authenticators may ignore this when they do not own mutable roles.
    fn bind_audit_chain(&self, _audit: Arc<AuditChain>) {}

    /// Issue a durable bearer session after validating user credentials.
    /// Non-password authenticators remain closed to this login endpoint.
    fn login(
        &self,
        _username: &str,
        _password: &str,
    ) -> Result<IssuedBearerSession, AuthenticationFailure> {
        Err(AuthenticationFailure::Unauthorized)
    }

    /// Revoke the current bearer session; default implementations fail closed.
    fn logout(&self, _headers: &HeaderMap) -> Result<(), AuthenticationFailure> {
        Err(AuthenticationFailure::Unauthorized)
    }
}

#[derive(Serialize)]
pub struct IssuedBearerSession {
    pub access_token: String,
    pub token_type: &'static str,
    pub expires_at_unix: u64,
    pub absolute_expires_at_unix: u64,
    #[serde(skip)]
    actor_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginRequest {
    username: String,
    password: String,
}

/// Production bearer-session authenticator backed by the durable Security Core
/// IdentityStore. Tokens are accepted only from a single Authorization header;
/// cookies and client-supplied identity/role headers are deliberately ignored.
pub struct PersistentBearerAuthenticator {
    identity: IdentityStore,
    audit: Mutex<Option<Arc<AuditChain>>>,
    idle_ttl_secs: u64,
    // Five failures per 60-second account window; bounded to 4096 active keys.
    // The host is a single loopback process, so this throttle is process-local.
    login_failures: Mutex<HashMap<String, LoginFailureWindow>>,
}

struct LoginFailureWindow {
    window_started_unix: u64,
    failures: u8,
}

impl PersistentBearerAuthenticator {
    pub fn open(
        database_path: impl Into<PathBuf>,
        idle_ttl_secs: u64,
    ) -> Result<Self, IdentityStoreError> {
        if idle_ttl_secs == 0 {
            return Err(IdentityStoreError::InvalidField("session_idle_ttl"));
        }
        Ok(Self {
            identity: IdentityStore::open(database_path)?,
            audit: Mutex::new(None),
            idle_ttl_secs,
            login_failures: Mutex::new(HashMap::new()),
        })
    }

    pub fn identity_store(&self) -> IdentityStore {
        self.identity.clone()
    }
}

impl EngineeringAuthenticator for PersistentBearerAuthenticator {
    fn bind_audit_chain(&self, audit: Arc<AuditChain>) {
        if let Ok(mut slot) = self.audit.lock() {
            *slot = Some(audit);
        }
    }

    fn login(
        &self,
        username: &str,
        password: &str,
    ) -> Result<IssuedBearerSession, AuthenticationFailure> {
        if username.len() > 256 || password.len() > 1024 || username.trim().is_empty() {
            return Err(AuthenticationFailure::Unauthorized);
        }
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .as_secs();
        let rate_key = username.trim().to_lowercase();
        {
            let mut windows = self
                .login_failures
                .lock()
                .map_err(|_| AuthenticationFailure::Unavailable)?;
            windows.retain(|_, window| now_unix.saturating_sub(window.window_started_unix) < 60);
            if windows
                .get(&rate_key)
                .is_some_and(|window| window.failures >= 5)
                || (windows.len() >= 4096 && !windows.contains_key(&rate_key))
            {
                return Err(AuthenticationFailure::Unauthorized);
            }
        }
        let user_id = match self.identity.authenticate_password(username, password) {
            Ok(Some(user_id)) => {
                self.login_failures
                    .lock()
                    .map_err(|_| AuthenticationFailure::Unavailable)?
                    .remove(&rate_key);
                user_id
            }
            Ok(None)
            | Err(IdentityStoreError::UserNotFound)
            | Err(IdentityStoreError::UserDisabled) => {
                let mut windows = self
                    .login_failures
                    .lock()
                    .map_err(|_| AuthenticationFailure::Unavailable)?;
                let window = windows.entry(rate_key).or_insert(LoginFailureWindow {
                    window_started_unix: now_unix,
                    failures: 0,
                });
                if now_unix.saturating_sub(window.window_started_unix) >= 60 {
                    window.window_started_unix = now_unix;
                    window.failures = 0;
                }
                window.failures = window.failures.saturating_add(1);
                return Err(AuthenticationFailure::Unauthorized);
            }
            Err(_) => return Err(AuthenticationFailure::Unavailable),
        };
        let absolute_ttl_secs = self.idle_ttl_secs.max(8 * 60 * 60);
        let issued = self
            .identity
            .create_session(&user_id, now_unix, self.idle_ttl_secs, absolute_ttl_secs)
            .map_err(|_| AuthenticationFailure::Unavailable)?;
        Ok(IssuedBearerSession {
            access_token: issued.token,
            token_type: "Bearer",
            expires_at_unix: issued.idle_expires_at_unix,
            absolute_expires_at_unix: issued.absolute_expires_at_unix,
            actor_id: user_id,
        })
    }

    fn authenticate(
        &self,
        headers: &HeaderMap,
    ) -> Result<EngineeringPrincipal, AuthenticationFailure> {
        let mut values = headers.get_all(axum::http::header::AUTHORIZATION).iter();
        let value = values.next().ok_or(AuthenticationFailure::Unauthorized)?;
        if values.next().is_some() {
            return Err(AuthenticationFailure::Unauthorized);
        }
        let value = value
            .to_str()
            .map_err(|_| AuthenticationFailure::Unauthorized)?;
        let token = value
            .strip_prefix("Bearer ")
            .ok_or(AuthenticationFailure::Unauthorized)?;
        if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(AuthenticationFailure::Unauthorized);
        }
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .as_secs();
        let user_id = self
            .identity
            .validate_session(token, now_unix, self.idle_ttl_secs)
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .ok_or(AuthenticationFailure::Unauthorized)?;
        let audit = self
            .audit
            .lock()
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .clone();
        if let Some(audit) = audit {
            self.identity
                .flush_audit_outbox(&audit)
                .map_err(|_| AuthenticationFailure::Unavailable)?;
        } else if self
            .identity
            .pending_audit_outbox_len()
            .map_err(|_| AuthenticationFailure::Unavailable)?
            > 0
        {
            // Without the host-owned journal, pending role grants cannot become
            // effective. This preserves fail-closed behavior in standalone use.
            return Err(AuthenticationFailure::Unavailable);
        }
        let principal = self
            .identity
            .principal_for_user(&user_id)
            .map_err(|_| AuthenticationFailure::Unavailable)?;
        EngineeringPrincipal::from_authenticated_session(token.to_owned(), principal)
            .map_err(|_| AuthenticationFailure::Unavailable)
    }

    fn logout(&self, headers: &HeaderMap) -> Result<(), AuthenticationFailure> {
        let mut values = headers.get_all(axum::http::header::AUTHORIZATION).iter();
        let value = values.next().ok_or(AuthenticationFailure::Unauthorized)?;
        if values.next().is_some() {
            return Err(AuthenticationFailure::Unauthorized);
        }
        let value = value
            .to_str()
            .map_err(|_| AuthenticationFailure::Unauthorized)?;
        let token = value
            .strip_prefix("Bearer ")
            .ok_or(AuthenticationFailure::Unauthorized)?;
        if token.is_empty() || token.bytes().any(|byte| byte.is_ascii_whitespace()) {
            return Err(AuthenticationFailure::Unauthorized);
        }
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .as_secs();
        self.identity
            .revoke_session(token, now_unix)
            .map_err(|_| AuthenticationFailure::Unavailable)?
            .then_some(())
            .ok_or(AuthenticationFailure::Unauthorized)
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
    StationFileStore(avic_engineering_core::station_file_resource::StationFileResourceStoreError),
    NoCommittedSnapshot,
    Listener(std::io::Error),
    Serve(std::io::Error),
    Audit(AuditError),
    SupervisorTransport(std::io::Error),
    SupervisorRegistry(avic_engineering_api::SupervisorRegistryError),
    SupervisorProtocol,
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
            Self::StationFileStore(error) => write!(
                formatter,
                "Station File Resource Store initialization failed: {error:?}"
            ),
            Self::NoCommittedSnapshot => formatter.write_str(
                "Engineering Host refuses to start without a committed configuration snapshot",
            ),
            Self::Listener(error) => write!(formatter, "Engineering Host listener failed: {error}"),
            Self::Serve(error) => write!(formatter, "Engineering Host server failed: {error}"),
            Self::Audit(error) => write!(
                formatter,
                "Engineering Host audit initialization failed: {error}"
            ),
            Self::SupervisorTransport(error) => write!(
                formatter,
                "Supervisor Host Control transport configuration failed: {error}"
            ),
            Self::SupervisorRegistry(error) => write!(
                formatter,
                "Supervisor station registration failed: {error:?}"
            ),
            Self::SupervisorProtocol => formatter.write_str(
                "Supervisor Host Control endpoint did not return a valid v1 ping response",
            ),
        }
    }
}

impl Error for EngineeringHostError {}

fn verify_supervisor_client(
    client: &dyn HostControlRequestClient,
) -> Result<(), EngineeringHostError> {
    let request_id = format!("engineering-host-probe-{}", std::process::id());
    let body = serde_json::to_vec(&serde_json::json!({
        "contract": avic_system_runtime::host_control::HOST_CONTROL_CONTRACT,
        "version": avic_system_runtime::host_control::HOST_CONTROL_VERSION,
        "request_id": request_id.clone(),
        "operation": "ping",
        "payload": {}
    }))
    .map_err(|error| EngineeringHostError::SupervisorTransport(std::io::Error::other(error)))?;
    let response = client
        .request(body, Duration::from_secs(2))
        .map_err(EngineeringHostError::SupervisorTransport)?;
    let response: serde_json::Value = serde_json::from_slice(&response).map_err(|error| {
        EngineeringHostError::SupervisorTransport(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            error,
        ))
    })?;
    if response.get("contract").and_then(serde_json::Value::as_str)
        != Some(avic_system_runtime::host_control::HOST_CONTROL_CONTRACT)
        || response.get("version").and_then(serde_json::Value::as_u64)
            != Some(avic_system_runtime::host_control::HOST_CONTROL_VERSION)
        || response
            .get("request_id")
            .and_then(serde_json::Value::as_str)
            != Some(request_id.as_str())
        || response.get("ok").and_then(serde_json::Value::as_bool) != Some(true)
    {
        return Err(EngineeringHostError::SupervisorProtocol);
    }
    Ok(())
}

/// Owns the verified configuration store and the lifecycle-managed Runtime
/// registry used by the read-only Workbench API.
pub struct EngineeringHost {
    store: TransactionalEngineeringStore,
    station_file_resources: StationFileResourceStore,
    registry: BlockTypeRegistry,
    runtimes: RuntimeStationRegistry,
    supervisors: SupervisorWorkerRegistry,
    authenticator: Arc<dyn EngineeringAuthenticator>,
    audit: Arc<AuditChain>,
    bind_addr: SocketAddr,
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

        let audit_path = config
            .store_root
            .join("audit")
            .join("engineering-host.jsonl");
        let audit = Arc::new(AuditChain::open(audit_path).map_err(EngineeringHostError::Audit)?);
        audit.verify().map_err(EngineeringHostError::Audit)?;
        authenticator.bind_audit_chain(Arc::clone(&audit));

        let station_file_root = config.store_root.join("station-files");
        let station_file_resources = StationFileResourceStore::open(station_file_root)
            .map_err(EngineeringHostError::StationFileStore)?;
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
            station_file_resources,
            registry,
            runtimes: RuntimeStationRegistry::new(),
            supervisors: SupervisorWorkerRegistry::new(),
            authenticator,
            audit,
            bind_addr: config.bind_addr,
        })
    }

    /// Cloneable registry handle for lifecycle owners. A Runtime node must be
    /// registered only after its generation and deployment identity are verified.
    /// Canonical Station File Resource store shared with Runtime Host through
    /// the Engineering Store root; BACnet File objects are projections only.
    pub fn station_file_resource_store(&self) -> StationFileResourceStore {
        self.station_file_resources.clone()
    }

    pub fn runtime_registry(&self) -> RuntimeStationRegistry {
        self.runtimes.clone()
    }

    /// Cloneable registry handle for the Supervisor owner. Register a station
    /// only after its Supervisor Host Control client is authenticated and ready.
    /// This handle exposes read-only status to Engineering API; it never grants
    /// browser-side process control.
    pub fn supervisor_registry(&self) -> SupervisorWorkerRegistry {
        self.supervisors.clone()
    }

    /// Register the trusted Host Control client for one exact station scope.
    pub fn register_supervisor_station(
        &self,
        key: avic_engineering_api::SupervisorStationKey,
        installation_id: impl Into<String>,
        client: Arc<dyn HostControlRequestClient>,
    ) -> Result<(), EngineeringHostError> {
        verify_supervisor_client(client.as_ref())?;
        self.supervisors
            .register(key, installation_id, client)
            .map_err(EngineeringHostError::SupervisorRegistry)
    }

    /// Register the separate Linux Runtime Host process over its authenticated
    /// UDS endpoint. Call only from the trusted deployment/lifecycle owner after
    /// resolving the Station's immutable Installation/Project/Application IDs.
    #[cfg(target_os = "linux")]
    pub fn register_supervisor_uds_station(
        &self,
        key: avic_engineering_api::SupervisorStationKey,
        installation_id: impl Into<String>,
        socket_path: PathBuf,
        expected_host: UdsPeerCredentials,
    ) -> Result<(), EngineeringHostError> {
        let client = Arc::new(
            UdsHostControlClient::new(socket_path, expected_host)
                .map_err(EngineeringHostError::SupervisorTransport)?,
        );
        verify_supervisor_client(client.as_ref())?;
        self.supervisors
            .register(key, installation_id, client)
            .map_err(EngineeringHostError::SupervisorRegistry)
    }

    /// Register the separate Windows Runtime Host process over its local
    /// SID-verified Named Pipe. The pipe name follows Runtime Host's
    /// avic-runtime-host-{installation_id} convention.
    #[cfg(windows)]
    pub fn register_supervisor_named_pipe_station(
        &self,
        key: avic_engineering_api::SupervisorStationKey,
        installation_id: impl Into<String>,
        pipe_name: String,
        expected_host_sid: String,
    ) -> Result<(), EngineeringHostError> {
        let client = Arc::new(
            NamedPipeHostControlClient::new(pipe_name, expected_host_sid)
                .map_err(EngineeringHostError::SupervisorTransport)?,
        );
        verify_supervisor_client(client.as_ref())?;
        self.supervisors
            .register(key, installation_id, client)
            .map_err(EngineeringHostError::SupervisorRegistry)
    }

    /// Build the authenticated, read-only Engineering API router.
    pub fn router(&self) -> Router {
        let login_authenticator = self.authenticator.clone();
        let login_audit = self.audit.clone();
        router_with_transactional_store_and_supervisor_registry_and_station_files(
            self.store.clone(),
            self.registry.clone(),
            self.runtimes.clone(),
            self.supervisors.clone(),
            Some(self.station_file_resources.clone()),
        )
        .route(
            "/api/v1/auth/login",
            post(move |Json(payload): Json<LoginRequest>| {
                let authenticator = login_authenticator.clone();
                let audit = login_audit.clone();
                async move { login(payload, authenticator, audit).await }
            }),
        )
        .route(
            "/api/v1/auth/logout",
            post({
                let authenticator = self.authenticator.clone();
                let audit = self.audit.clone();
                move |headers: HeaderMap| {
                    let authenticator = authenticator.clone();
                    let audit = audit.clone();
                    async move { logout(headers, authenticator, audit).await }
                }
            }),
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

    /// Serve only on the configured loopback interface. Remote exposure is
    /// intentionally delegated to a separately managed TLS reverse proxy.
    pub async fn serve(&self) -> Result<(), EngineeringHostError> {
        let listener = TcpListener::bind(self.bind_addr)
            .await
            .map_err(EngineeringHostError::Listener)?;
        axum::serve(listener, self.router())
            .with_graceful_shutdown(shutdown_signal())
            .await
            .map_err(EngineeringHostError::Serve)
    }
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

async fn login(
    payload: LoginRequest,
    authenticator: Arc<dyn EngineeringAuthenticator>,
    audit: Arc<AuditChain>,
) -> Response {
    let outcome = authenticator.login(&payload.username, &payload.password);
    let (actor, audit_outcome) = match &outcome {
        Ok(session) => (session.actor_id.clone(), "success"),
        Err(AuthenticationFailure::Unauthorized) => ("anonymous".to_owned(), "denied"),
        Err(AuthenticationFailure::Unavailable) => ("anonymous".to_owned(), "unavailable"),
    };
    if append_host_audit(
        &audit,
        &actor,
        "engineering.http.login",
        "POST",
        "/api/v1/auth/login",
        audit_outcome,
    )
    .is_err()
    {
        if let Ok(session) = &outcome {
            if let Ok(token) = HeaderValue::from_str(&format!("Bearer {}", session.access_token)) {
                let mut headers = HeaderMap::new();
                headers.insert(axum::http::header::AUTHORIZATION, token);
                let _ = authenticator.logout(&headers);
            }
        }
        return secured_error(StatusCode::SERVICE_UNAVAILABLE);
    }

    match outcome {
        Ok(session) => {
            let mut response = Json(session).into_response();
            response.headers_mut().insert(
                axum::http::header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            );
            response.headers_mut().insert(
                axum::http::header::PRAGMA,
                HeaderValue::from_static("no-cache"),
            );
            response
        }
        Err(AuthenticationFailure::Unauthorized) => secured_error(StatusCode::UNAUTHORIZED),
        Err(AuthenticationFailure::Unavailable) => secured_error(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn logout(
    headers: HeaderMap,
    authenticator: Arc<dyn EngineeringAuthenticator>,
    audit: Arc<AuditChain>,
) -> Response {
    let principal = authenticator.authenticate(&headers);
    let actor = principal
        .as_ref()
        .map(|principal| principal.subject.as_str())
        .unwrap_or("anonymous");
    let outcome = match authenticator.logout(&headers) {
        Ok(()) => "success",
        Err(AuthenticationFailure::Unauthorized) => "denied",
        Err(AuthenticationFailure::Unavailable) => "unavailable",
    };
    if append_host_audit(
        &audit,
        actor,
        "engineering.http.logout",
        "POST",
        "/api/v1/auth/logout",
        outcome,
    )
    .is_err()
    {
        return secured_error(StatusCode::SERVICE_UNAVAILABLE);
    }
    match outcome {
        "success" => StatusCode::NO_CONTENT.into_response(),
        "denied" => secured_error(StatusCode::UNAUTHORIZED),
        _ => secured_error(StatusCode::SERVICE_UNAVAILABLE),
    }
}

async fn inject_authenticated_principal(
    State(state): State<HostMiddlewareState>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let method = request.method().to_string();
    let path = request.uri().path().to_owned();
    // Only credential issuance is public. Workbench HTML, CSS and JavaScript
    // are protected resources because they expose the authenticated Station API.
    let login_request = method == "POST" && path == "/api/v1/auth/login";
    if login_request {
        return next.run(request).await;
    }
    // Verify the complete chain on every protected request. Appending alone is
    // insufficient: a corrupted tail must never be extended or bypassed.
    if state.audit.verify().is_err() {
        return secured_error(StatusCode::SERVICE_UNAVAILABLE);
    }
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
    fn persistent_bearer_authenticator_uses_active_store_session_and_scoped_roles() {
        use avic_security_core::identity_store::{RoleAssignment, RoleAssignmentScope};

        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("identity.json");
        let authenticator = PersistentBearerAuthenticator::open(&database, 300).unwrap();
        let audit = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        authenticator.bind_audit_chain(audit);
        let identity = authenticator.identity_store();
        identity
            .bootstrap_first_system_administrator(
                "admin-1",
                "admin.one",
                "Admin One",
                "CorrectHorseBattery9",
                "install-A",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();
        identity
            .create_user(
                "engineer-1",
                "engineer.one",
                "Engineer One",
                "CorrectHorseBattery10",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();
        let administrator = identity.principal_for_user("admin-1").unwrap();
        identity
            .assign_role_authorized(
                &administrator,
                RoleAssignment {
                    assignment_id: "station-engineer".into(),
                    user_id: "engineer-1".into(),
                    role_id: "engineer".into(),
                    scope: RoleAssignmentScope::Station,
                    installation_id: Some("install-A".into()),
                    project_id: Some("project-A".into()),
                    station_id: Some("station-A".into()),
                    assigned_by: "admin-1".into(),
                    assigned_at: "2026-12-23T00:00:00Z".into(),
                },
            )
            .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let issued = identity
            .create_session("engineer-1", now, 300, 3_600)
            .unwrap();

        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", issued.token)).unwrap(),
        );
        let principal = authenticator.authenticate(&headers).unwrap();
        assert_eq!(principal.subject, "engineer-1");
        let debug = format!("{principal:?}");
        assert!(debug.contains("session_authenticated: true"));
        assert!(!debug.contains(&issued.token));
        // Persisted grants are not copied into legacy unscoped route gates.
        assert!(principal.scopes.is_empty());

        identity.revoke_session(&issued.token, now + 1).unwrap();
        assert_eq!(
            authenticator.authenticate(&headers),
            Err(AuthenticationFailure::Unauthorized)
        );
    }

    #[test]
    fn persistent_logout_revokes_the_presented_bearer_session() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("identity.json");
        let authenticator = PersistentBearerAuthenticator::open(&database, 300).unwrap();
        let identity = authenticator.identity_store();
        identity
            .create_user(
                "logout-user",
                "logout.user",
                "Logout User",
                "CorrectHorseBattery9",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let issued = identity
            .create_session("logout-user", now, 300, 3_600)
            .unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", issued.token)).unwrap(),
        );
        authenticator.authenticate(&headers).unwrap();
        authenticator.logout(&headers).unwrap();
        assert_eq!(
            authenticator.authenticate(&headers),
            Err(AuthenticationFailure::Unauthorized)
        );
    }

    #[test]
    fn password_login_issues_bearer_session_and_throttles_repeated_failures() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("identity.json");
        let authenticator = PersistentBearerAuthenticator::open(&database, 300).unwrap();
        authenticator
            .identity_store()
            .create_user(
                "login-user",
                "login.engineer",
                "Login Engineer",
                "CorrectHorseBattery9",
                "2026-12-23T00:00:00Z",
            )
            .unwrap();

        assert!(matches!(
            authenticator.login("login.engineer", "incorrect"),
            Err(AuthenticationFailure::Unauthorized)
        ));
        let session = authenticator
            .login("login.engineer", "CorrectHorseBattery9")
            .unwrap();
        assert_eq!(session.token_type, "Bearer");
        assert!(session.expires_at_unix <= session.absolute_expires_at_unix);
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", session.access_token)).unwrap(),
        );
        let principal = authenticator.authenticate(&headers).unwrap();
        assert_eq!(principal.subject, "login-user");

        let throttled = PersistentBearerAuthenticator::open(&database, 300).unwrap();
        for _ in 0..5 {
            assert!(matches!(
                throttled.login("login.engineer", "incorrect"),
                Err(AuthenticationFailure::Unauthorized)
            ));
        }
        assert!(matches!(
            throttled.login("login.engineer", "CorrectHorseBattery9"),
            Err(AuthenticationFailure::Unauthorized)
        ));
    }

    #[test]
    fn supervisor_registration_requires_a_valid_host_control_ping() {
        let runtime = avic_system_runtime::host_control_runtime::HostControlRuntime::start(|| {
            Ok(avic_system_runtime::WorkerSupervisor::new())
        })
        .unwrap();
        verify_supervisor_client(&runtime.client()).unwrap();
        runtime.shutdown().unwrap();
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
    async fn login_route_is_public_but_other_routes_remain_authenticated() {
        let directory = tempfile::tempdir().unwrap();
        let audit = Arc::new(AuditChain::open(directory.path().join("audit.jsonl")).unwrap());
        let app = Router::new()
            .route(
                "/api/v1/auth/login",
                axum::routing::post(|| async { StatusCode::OK }),
            )
            .route("/protected", get(|| async { StatusCode::OK }))
            .layer(middleware::from_fn_with_state(
                HostMiddlewareState {
                    authenticator: Arc::new(RejectAll),
                    audit: audit.clone(),
                },
                inject_authenticated_principal,
            ));

        let login = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/login")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);

        let protected = app
            .oneshot(
                Request::builder()
                    .uri("/protected")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(protected.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(audit.verify().unwrap().records, 1);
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
}

//! AVIC production HTTP host (first vertical slice).
//!
//! The listener is loopback-only and is intended to sit behind a TLS-terminating
//! reverse proxy. Session cookies are always Secure + HttpOnly + SameSite=Strict.
//! User creation is intentionally not exposed here; the Rust first-admin setup
//! CLI from issue #188 must provision the initial administrator.

use avic_engineering_api::{self, EngineeringPrincipal};
use avic_engineering_core::{
    durable_project_store::DurableProjectStore,
    engineering_tree_service::EngineeringTreeReadService, standard_logic_block_registry,
};
use avic_security_core::{
    hash_password,
    login::{LoginError, LoginPolicy, LoginService},
    rbac::{AuthorizationScope, PermissionId},
    session_authorization::authorize_session_scope,
    store::UserSessionStore,
};
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::{
    env,
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::Semaphore};
use tower_http::timeout::TimeoutLayer;

const SESSION_COOKIE: &str = "avic_workbench_session";
const TREE_READ_SCOPE: &str = "engineering.tree.read";
const RUNTIME_READ_SCOPE: &str = "engineering.runtime.read";
const DRIVER_READ_SCOPE: &str = "engineering.driver.read";

fn engineering_read_requirement(path: &str) -> (&'static str, &'static str) {
    if path.ends_with("/runtime/points") {
        ("runtime", RUNTIME_READ_SCOPE)
    } else if path.contains("/drivers/") {
        ("driver", DRIVER_READ_SCOPE)
    } else {
        ("tree", TREE_READ_SCOPE)
    }
}
const MAX_LOGIN_USERNAME_BYTES: usize = 256;
const MAX_LOGIN_PASSWORD_BYTES: usize = 1024;

#[derive(Clone)]
struct HostState {
    store: UserSessionStore,
    login: Arc<LoginService>,
    login_slots: Arc<Semaphore>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginRequest {
    username: String,
    password: String,
}

#[derive(Serialize)]
struct LoginResponse {
    authenticated: bool,
    user_id: String,
    csrf_token: String,
    expires_at_unix: u64,
}

#[derive(Serialize)]
struct SessionResponse {
    authenticated: bool,
    user_id: String,
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

fn error(status: StatusCode, code: &'static str) -> Response {
    (status, Json(ErrorBody { error: code })).into_response()
}

fn session_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    let mut found = None;
    for part in raw.split(';') {
        let Some((name, value)) = part.trim().split_once('=') else {
            continue;
        };
        if name == SESSION_COOKIE {
            if found.is_some() || value.is_empty() {
                return None;
            }
            found = Some(value.to_owned());
        }
    }
    found
}

fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https")
        || authority.is_empty()
        || authority.contains('@')
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
    {
        return false;
    }
    authority.eq_ignore_ascii_case(host)
        || (scheme == "https" && format!("{authority}:443").eq_ignore_ascii_case(host))
        || (scheme == "http" && format!("{authority}:80").eq_ignore_ascii_case(host))
}

fn set_cookie(token: &str, max_age: u64) -> String {
    format!(
        "{SESSION_COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={max_age}"
    )
}

fn clear_cookie() -> String {
    format!("{SESSION_COOKIE}=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0")
}

async fn login(
    State(state): State<HostState>,
    headers: HeaderMap,
    Json(input): Json<LoginRequest>,
) -> Response {
    if !same_origin(&headers) {
        return error(StatusCode::FORBIDDEN, "origin_rejected");
    }
    if input.username.trim().is_empty()
        || input.username.len() > MAX_LOGIN_USERNAME_BYTES
        || input.password.is_empty()
        || input.password.len() > MAX_LOGIN_PASSWORD_BYTES
    {
        return error(StatusCode::BAD_REQUEST, "invalid_request");
    }

    let permit = match state.login_slots.clone().try_acquire_owned() {
        Ok(value) => value,
        Err(_) => return error(StatusCode::SERVICE_UNAVAILABLE, "authentication_busy"),
    };
    let service = state.login.clone();
    let username = input.username;
    let password = input.password;
    let now = now_unix();
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        service.login(&username, &password, now)
    })
    .await;
    let session = match result {
        Ok(Ok(session)) => session,
        Ok(Err(LoginError::InvalidCredentials)) => {
            return error(StatusCode::UNAUTHORIZED, "invalid_credentials")
        }
        Ok(Err(LoginError::InvalidConfiguration | LoginError::Unavailable)) | Err(_) => {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication_unavailable",
            )
        }
    };

    let token = session.session_token.expose().to_owned();
    let csrf_token = session.csrf_token.expose().to_owned();
    let max_age = session.absolute_expires_at_unix.saturating_sub(now);
    let body = LoginResponse {
        authenticated: true,
        user_id: session.user_id,
        csrf_token,
        expires_at_unix: session.absolute_expires_at_unix,
    };
    let mut response = Json(body).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&set_cookie(&token, max_age))
            .unwrap_or_else(|_| HeaderValue::from_static("")),
    );
    response
}

fn session_probe(
    store: &UserSessionStore,
    token: &str,
    now: u64,
) -> Result<avic_security_core::session_authorization::SessionAuthorization, ()> {
    let permission = PermissionId::new("workbench", "session", "probe", 1).map_err(|_| ())?;
    authorize_session_scope(
        store,
        token,
        &permission,
        &AuthorizationScope::Installation,
        now,
    )
    .map_err(|_| ())
}

async fn current_session(State(state): State<HostState>, headers: HeaderMap) -> Response {
    let Some(token) = session_token(&headers) else {
        return error(StatusCode::UNAUTHORIZED, "authentication_required");
    };
    match session_probe(&state.store, &token, now_unix()) {
        Ok(session) => Json(SessionResponse {
            authenticated: true,
            user_id: session.user_id,
        })
        .into_response(),
        Err(()) => error(StatusCode::UNAUTHORIZED, "authentication_required"),
    }
}

async fn logout(State(state): State<HostState>, headers: HeaderMap) -> Response {
    if !same_origin(&headers) {
        return error(StatusCode::FORBIDDEN, "origin_rejected");
    }
    let Some(token) = session_token(&headers) else {
        let mut response = StatusCode::NO_CONTENT.into_response();
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_static(
                "avic_workbench_session=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0",
            ),
        );
        return response;
    };
    let Some(csrf) = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()) else {
        return error(StatusCode::FORBIDDEN, "csrf_rejected");
    };
    let authorization = match session_probe(&state.store, &token, now_unix()) {
        Ok(value) => value,
        Err(()) => {
            let mut response = StatusCode::NO_CONTENT.into_response();
            response.headers_mut().insert(
                header::SET_COOKIE,
                HeaderValue::from_static(
                    "avic_workbench_session=; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age=0",
                ),
            );
            return response;
        }
    };
    if !authorization.verify_csrf(csrf) {
        return error(StatusCode::FORBIDDEN, "csrf_rejected");
    }
    if state.store.revoke_session(&token, now_unix()).is_err() {
        return error(StatusCode::SERVICE_UNAVAILABLE, "session_store_unavailable");
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&clear_cookie()).unwrap(),
    );
    response
}

async fn authorize_tree_request(
    State(store): State<UserSessionStore>,
    mut request: Request<Body>,
    next: Next,
) -> Response {
    let segments: Vec<_> = request.uri().path().split('/').collect();
    let Some(project_id) = segments.get(4).filter(|value| !value.is_empty()) else {
        return error(StatusCode::NOT_FOUND, "not_found");
    };
    let Some(token) = session_token(request.headers()) else {
        return error(StatusCode::UNAUTHORIZED, "authentication_required");
    };
    let (resource, scope_name) = engineering_read_requirement(request.uri().path());
    let permission = match PermissionId::new("engineering", resource, "read", 1) {
        Ok(value) => value,
        Err(_) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "security_configuration_error",
            )
        }
    };
    let scope = match AuthorizationScope::project((*project_id).to_owned()) {
        Ok(value) => value,
        Err(_) => return error(StatusCode::FORBIDDEN, "forbidden"),
    };
    let authorization =
        match authorize_session_scope(&store, &token, &permission, &scope, now_unix()) {
            Ok(value) => value,
            Err(_) => return error(StatusCode::UNAUTHORIZED, "authentication_required"),
        };
    if !authorization.is_allowed() {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let principal = EngineeringPrincipal::new(
        authorization.user_id,
        [scope_name.to_owned()],
        [(*project_id).to_owned()],
    );
    request.extensions_mut().insert(principal);
    next.run(request).await
}

async fn health_live() -> Response {
    Json(serde_json::json!({"status":"live"})).into_response()
}

async fn health_ready(State(state): State<HostState>) -> Response {
    match state.store.rbac_snapshot() {
        Ok(_) => Json(serde_json::json!({"status":"ready"})).into_response(),
        Err(_) => error(
            StatusCode::SERVICE_UNAVAILABLE,
            "security_store_unavailable",
        ),
    }
}

async fn security_headers(request: Request<Body>, next: Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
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
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = env::var_os("AVIC_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./data/avic"));
    std::fs::create_dir_all(&data_dir)?;

    let security_store = UserSessionStore::open(data_dir.join("security"))
        .map_err(|_| std::io::Error::other("security store initialization failed"))?;
    let dummy_verifier = hash_password("AVIC_WORKBENCH_UNKNOWN_ACCOUNT_DUMMY_SECRET")
        .map_err(|_| std::io::Error::other("dummy password verifier initialization failed"))?;
    let login_service = LoginService::new(
        security_store.clone(),
        dummy_verifier,
        LoginPolicy {
            max_failed_attempts: 5,
            lockout_seconds: 300,
            idle_timeout_seconds: 900,
            absolute_lifetime_seconds: 28_800,
        },
    )
    .map_err(|_| std::io::Error::other("invalid Workbench login policy"))?;

    let project_store = DurableProjectStore::open(data_dir.join("projects"))
        .map_err(|_| std::io::Error::other("engineering project store initialization failed"))?;
    let registry = standard_logic_block_registry()
        .map_err(|_| std::io::Error::other("engineering block registry initialization failed"))?;
    let tree_service = EngineeringTreeReadService::new(project_store, registry);
    let tree_router = avic_engineering_api::router(tree_service).layer(
        middleware::from_fn_with_state(security_store.clone(), authorize_tree_request),
    );

    let state = HostState {
        store: security_store,
        login: Arc::new(login_service),
        login_slots: Arc::new(Semaphore::new(4)),
    };
    let app = Router::new()
        .route("/health/live", get(health_live))
        .route("/health/ready", get(health_ready))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/session", get(current_session))
        .route("/api/v1/auth/logout", post(logout))
        .merge(tree_router.with_state::<HostState>(()))
        .with_state(state.clone())
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(TimeoutLayer::new(Duration::from_secs(30)))
        .layer(middleware::from_fn(security_headers));

    let address: SocketAddr = env::var("AVIC_LISTEN_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8080".to_owned())
        .parse()?;
    if !address.ip().is_loopback() {
        return Err(
            "AVIC HTTP host currently requires a loopback listener behind a TLS reverse proxy"
                .into(),
        );
    }
    let listener = TcpListener::bind(address).await?;
    eprintln!("AVIC Rust HTTP host listening on {address}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engineering_read_routes_require_their_own_scopes() {
        assert_eq!(
            engineering_read_requirement("/api/v1/projects/site-a/tree/children"),
            ("tree", TREE_READ_SCOPE)
        );
        assert_eq!(
            engineering_read_requirement("/api/v1/projects/site-a/applications/app/stations/station/runtime/points"),
            ("runtime", RUNTIME_READ_SCOPE)
        );
        assert_eq!(
            engineering_read_requirement("/api/v1/projects/site-a/applications/app/stations/station/networks/network/drivers/driver"),
            ("driver", DRIVER_READ_SCOPE)
        );
    }

    #[test]
    fn rejects_missing_or_cross_origin_request_origins() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("avic.local"));
        assert!(!same_origin(&headers));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.local"),
        );
        assert!(!same_origin(&headers));
    }

    #[test]
    fn accepts_exact_same_origin_and_default_https_port() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("avic.local"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://avic.local"),
        );
        assert!(same_origin(&headers));
        headers.insert(header::HOST, HeaderValue::from_static("avic.local:443"));
        assert!(same_origin(&headers));
    }

    #[test]
    fn session_cookie_is_secure_http_only_and_strict() {
        let value = set_cookie("opaque-token", 60);
        assert!(value.contains("HttpOnly"));
        assert!(value.contains("Secure"));
        assert!(value.contains("SameSite=Strict"));
        assert!(value.contains("Max-Age=60"));
    }

    #[test]
    fn rejects_duplicate_or_empty_session_cookies() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("avic_workbench_session=one; avic_workbench_session=two"),
        );
        assert!(session_token(&headers).is_none());
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("avic_workbench_session="),
        );
        assert!(session_token(&headers).is_none());
    }
}
